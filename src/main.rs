#![cfg_attr(windows, windows_subsystem = "windows")]

mod bin_manager;
#[cfg(windows)]
mod browser_runtime;
mod commands;
mod thumbnail;

use gpui::{prelude::*, *};
use gpui_component::{
    Disableable, Root, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu, PopupMenuItem},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{runtime::Runtime, sync::mpsc};

const CONTAINERS: &[&str] = &[
    "mp4", "mkv", "webm", "mp3", "m4a", "flac", "wav", "aac", "opus",
];
const AUDIO_QUALITIES: &[&str] = &["0", "128K", "192K", "256K", "320K"];
const SUBTITLE_MODES: &[&str] = &["Off", "Embed", "SRT file"];
const BACKGROUND: u32 = 0x10121a;
const RAIL: u32 = 0x0b0d14;
const SURFACE: u32 = 0x171a25;
const BORDER: u32 = 0x2a2e40;
const TEXT: u32 = 0xf1f0f8;
const MUTED: u32 = 0xa6abc0;
const ACCENT: u32 = 0xcabeff;
const VIOLET: u32 = 0x7859ed;
const CYAN: u32 = 0x53cee5;
const MINT: u32 = 0x85e1c2;
const PEACH: u32 = 0xffbfbe;
const MASCOT: &str = "mascot.svg";
const PAW: &str = "paw.svg";
const DOWNLOAD_ICON: &str = "download.svg";
const TERMINAL_ICON: &str = "terminal.svg";
const SETTINGS_ICON: &str = "settings.svg";

struct MeowLoadAssets;

impl AssetSource for MeowLoadAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes: &[u8] = match path {
            MASCOT => include_bytes!("../assets/mascot.svg"),
            PAW => include_bytes!("../assets/paw.svg"),
            DOWNLOAD_ICON => include_bytes!("../assets/download.svg"),
            TERMINAL_ICON => include_bytes!("../assets/terminal.svg"),
            SETTINGS_ICON => include_bytes!("../assets/settings.svg"),
            _ => return Ok(None),
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok([MASCOT, PAW, DOWNLOAD_ICON, TERMINAL_ICON, SETTINGS_ICON]
            .into_iter()
            .filter(|name| name.starts_with(path))
            .map(SharedString::from)
            .collect())
    }
}

fn mascot_leap(frame: f32) -> f32 {
    if frame < 0.7 {
        let arc = frame / 0.7;
        14. * 4. * arc * (1. - arc)
    } else {
        let arc = (frame - 0.7) / 0.3;
        4. * 4. * arc * (1. - arc)
    }
}

fn loading_indicator() -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1()
        .children((0usize..3).map(|index| {
            div()
                .size(px(5.))
                .rounded_full()
                .bg(rgb(PEACH))
                .with_animation(
                    ("loading-dot", index),
                    Animation::new(Duration::from_millis(950)).repeat(),
                    move |dot, frame| {
                        let phase = (frame - index as f32 * 0.14).rem_euclid(1.);
                        let lift = (std::f32::consts::TAU * phase).sin().max(0.);
                        dot.relative()
                            .top(px(-3. * lift))
                            .opacity(0.35 + 0.65 * lift)
                    },
                )
        }))
}

fn format_bytes(bytes: f64) -> String {
    match bytes {
        bytes if bytes < 1024. => format!("{bytes:.0} B"),
        bytes if bytes < 1_048_576. => format!("{:.1} KiB", bytes / 1024.),
        bytes if bytes < 1_073_741_824. => format!("{:.1} MiB", bytes / 1_048_576.),
        bytes => format!("{:.1} GiB", bytes / 1_073_741_824.),
    }
}

fn transfer_stats(progress: &commands::DownloadProgressPayload) -> String {
    let mut stats = Vec::new();
    if let Some(percent) = progress.percentage {
        stats.push(format!("{percent:.1}%"));
    }
    if let Some(bytes) = progress.downloaded_bytes {
        let mut size = format_bytes(bytes);
        if let Some(total) = progress.total_bytes {
            let prefix = if progress.total_is_estimate { "~" } else { "" };
            size.push_str(&format!(" / {prefix}{}", format_bytes(total)));
        }
        stats.push(size);
    }
    if let Some(speed) = progress.speed {
        stats.push(format!("{}/s", format_bytes(speed)));
    }
    if let Some(eta) = progress.eta.filter(|eta| *eta > 0) {
        let time = if eta >= 3600 {
            format!("{}:{:02}:{:02}", eta / 3600, eta / 60 % 60, eta % 60)
        } else {
            format!("{}:{:02}", eta / 60, eta % 60)
        };
        stats.push(format!("ETA {time}"));
    }
    stats.join("   ·   ")
}

fn download_track(id: &str, percent: Option<f32>) -> impl IntoElement {
    let fraction = percent
        .filter(|percent| percent.is_finite())
        .map(|percent| (percent / 100.).clamp(0., 1.));
    let fill = div()
        .h_full()
        .rounded_full()
        .overflow_hidden()
        .bg(linear_gradient(
            90.,
            linear_color_stop(rgb(VIOLET), 0.),
            linear_color_stop(rgb(CYAN), 1.),
        ));
    div()
        .id((ElementId::from("download-track"), id.to_owned()))
        .h(px(6.))
        .w_full()
        .relative()
        .rounded_full()
        .overflow_hidden()
        .bg(rgb(RAIL))
        .child(if let Some(fraction) = fraction {
            fill.w(relative(fraction))
                .relative()
                .child(
                    div()
                        .absolute()
                        .h_full()
                        .w(relative(0.35))
                        .bg(linear_gradient(
                            90.,
                            linear_color_stop(rgba(0xffffff00), 0.),
                            linear_color_stop(rgba(0xffffff70), 0.55),
                        ))
                        .with_animation(
                            "download-sheen",
                            Animation::new(Duration::from_millis(1550)).repeat(),
                            |sheen, frame| sheen.left(relative(-0.35 + 1.35 * frame)),
                        ),
                )
                .into_any_element()
        } else {
            fill.absolute()
                .w(relative(0.25))
                .with_animation(
                    "download-pending",
                    Animation::new(Duration::from_millis(1250)).repeat(),
                    |segment, frame| segment.left(relative(-0.25 + 1.25 * frame)),
                )
                .into_any_element()
        })
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Download {
    id: String,
    title: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    thumbnail: String,
    output_dir: String,
    status: String,
    #[serde(default)]
    file_path: Option<PathBuf>,
    #[serde(default)]
    plan: Option<DownloadPlan>,
    #[serde(skip)]
    progress: Option<commands::DownloadProgressPayload>,
}

#[derive(Clone, Deserialize, Serialize)]
struct DownloadPlan {
    url: String,
    browser: bool,
    format: String,
    container: String,
    batch: bool,
}

fn is_media_url(value: &str) -> bool {
    reqwest::Url::parse(value)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
}

fn batch_links(text: &str) -> Result<Vec<String>, String> {
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let url = line.trim();
        if url.is_empty() {
            continue;
        }
        if !is_media_url(url) {
            return Err(format!(
                "Line {} needs a valid HTTP or HTTPS URL.",
                index + 1
            ));
        }
        if seen.insert(url) {
            links.push(url.to_owned());
        }
    }
    if links.is_empty() {
        Err("Paste at least one video URL.".into())
    } else {
        Ok(links)
    }
}

fn queued_download(
    title: String,
    thumbnail: String,
    output_dir: String,
    plan: DownloadPlan,
) -> Download {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
    Download {
        id: format!("{now:x}-{sequence:x}"),
        title,
        thumbnail,
        output_dir,
        date: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        status: "queued".into(),
        file_path: None,
        plan: Some(plan),
        progress: None,
    }
}

fn can_retry(item: &Download) -> bool {
    item.plan.is_some() && matches!(item.status.as_str(), "error" | "interrupted" | "cancelled")
}

fn is_active(item: &Download) -> bool {
    matches!(item.status.as_str(), "queued" | "downloading")
}

fn stream_label(index: usize, source: &commands::MediaSource, media: &Value) -> String {
    let address = reqwest::Url::parse(&source.url).ok();
    let host = address
        .as_ref()
        .and_then(reqwest::Url::host_str)
        .unwrap_or("Unknown host");
    let file: String = address
        .as_ref()
        .and_then(|url| url.path_segments()?.next_back())
        .filter(|name| !name.is_empty())
        .unwrap_or("stream")
        .chars()
        .take(28)
        .collect();
    let quality = media["formats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|format| format["height"].as_u64())
        .max()
        .map_or(String::new(), |height| format!(" · {height}p"));
    format!("{} · {host}/{file}{quality}", index + 1)
}

enum Event {
    Activity(bool, String),
    PreviewReady,
    SetupProgress(bin_manager::DownloadProgress),
    Setup(Result<bool, String>),
    Inspected(Result<Vec<commands::InspectedMedia>, String>),
    Resolved(String, String, String),
    BrowserStatus(String),
    Progress(commands::DownloadProgressPayload),
    Failed(String, String),
    Cancelled(String),
    #[cfg(windows)]
    DiskSpace(u64, Option<u64>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Downloads,
    Terminal,
    Settings,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    download_folder: String,
    warp_port: Option<std::num::NonZeroU16>,
    parallel_downloads: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            download_folder: String::new(),
            warp_port: None,
            parallel_downloads: 2,
        }
    }
}

impl Settings {
    fn load(directory: &std::path::Path) -> Self {
        std::fs::read(directory.join("settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    fn save(&self, directory: &std::path::Path) -> std::io::Result<()> {
        std::fs::create_dir_all(directory)?;
        let file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer_pretty(file.as_file(), self)?;
        file.persist(directory.join("settings.json"))?;
        Ok(())
    }
}

struct MeowLoad {
    page: Page,
    terminal_output: VecDeque<(u32, String)>,
    terminal_scroll: ScrollHandle,
    downloads_scroll: ScrollHandle,
    runtime: Runtime,
    events: mpsc::UnboundedSender<Event>,
    manager: Arc<commands::DownloadManager>,
    url: Entity<InputState>,
    batch_urls: Entity<InputState>,
    show_batch: bool,
    parallel_downloads: Entity<InputState>,
    warp_port: Entity<InputState>,
    default_folder: Entity<InputState>,
    folder: Entity<InputState>,
    settings: Settings,
    settings_notice: String,
    language: Entity<InputState>,
    status: String,
    ready: bool,
    busy: bool,
    mascot_leaps: usize,
    streams: Vec<commands::InspectedMedia>,
    selected_stream: usize,
    inspection_url: String,
    inspection_browser: bool,
    retry_id: Option<String>,
    queued_sources: HashMap<String, (commands::MediaSource, bool)>,
    heights: Vec<u64>,
    container: usize,
    quality: usize,
    subtitles: usize,
    search: Entity<InputState>,
    filter: usize,
    history: Vec<Download>,
    history_path: Option<PathBuf>,
    #[cfg(windows)]
    disk_check: u64,
    #[cfg(windows)]
    disk_space: Option<u64>,
    #[cfg(windows)]
    disk_folder: String,
}

impl MeowLoad {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (events, mut receiver) = mpsc::unbounded_channel();
        cx.spawn(async move |view, cx| {
            while let Some(event) = receiver.recv().await {
                if view
                    .update(cx, |view, cx| {
                        view.handle(event);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let history_path = bin_manager::data_dir()
            .ok()
            .map(|path| path.join("history.json"));
        let mut history: Vec<Download> = history_path
            .as_ref()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        for item in &mut history {
            if item.status == "downloading"
                || (item.status == "queued" && item.plan.as_ref().is_none_or(|plan| plan.browser))
            {
                item.status = "interrupted".into();
            }
        }

        let url = cx.new(|cx| InputState::new(window, cx).placeholder("Paste a media or M3U8 URL"));
        cx.subscribe(&url, |view, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && view.ready && !view.busy {
                view.inspect(cx, false);
                cx.notify();
            }
        })
        .detach();

        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search downloads"));
        cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())
            .detach();
        let settings = bin_manager::data_dir()
            .map(|dir| Settings::load(&dir))
            .unwrap_or_default();
        let folder = cx.new(|cx| InputState::new(window, cx).placeholder("Use default folder"));
        #[cfg(windows)]
        cx.subscribe(&folder, |view, folder, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Blur) {
                view.disk_folder = view
                    .download_folder(folder.read(cx).value().trim())
                    .to_owned();
                view.refresh_disk_space();
            }
        })
        .detach();
        let mut view = Self {
            page: Page::Downloads,
            terminal_output: VecDeque::new(),
            terminal_scroll: ScrollHandle::new(),
            downloads_scroll: ScrollHandle::new(),
            search,
            filter: 0,
            runtime: Runtime::new().expect("start media runtime"),
            events,
            manager: Arc::new(commands::DownloadManager::new()),
            url,
            batch_urls: cx.new(|cx| {
                InputState::new(window, cx)
                    .multi_line(true)
                    .rows(4)
                    .placeholder("Paste one video URL per line")
            }),
            show_batch: false,
            parallel_downloads: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(settings.parallel_downloads.clamp(1, 8).to_string())
            }),
            warp_port: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Optional, e.g. 40000")
                    .default_value(
                        settings
                            .warp_port
                            .map(|port| port.to_string())
                            .unwrap_or_default(),
                    )
            }),
            default_folder: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("System Downloads folder")
                    .default_value(settings.download_folder.clone())
            }),
            folder,
            #[cfg(windows)]
            disk_folder: settings.download_folder.clone(),
            settings,
            settings_notice: String::new(),
            language: cx.new(|cx| InputState::new(window, cx).placeholder("en")),
            status: String::new(),
            ready: false,
            busy: false,
            mascot_leaps: 0,
            streams: Vec::new(),
            selected_stream: 0,
            inspection_url: String::new(),
            inspection_browser: false,
            retry_id: None,
            queued_sources: HashMap::new(),
            heights: Vec::new(),
            container: 0,
            quality: 0,
            subtitles: 0,
            history,
            history_path,
            #[cfg(windows)]
            disk_check: 0,
            #[cfg(windows)]
            disk_space: None,
        };
        #[cfg(windows)]
        view.refresh_disk_space();
        view.setup();
        view
    }

    fn download_folder<'a>(&'a self, override_folder: &'a str) -> &'a str {
        if override_folder.is_empty() {
            &self.settings.download_folder
        } else {
            override_folder
        }
    }

    fn save_settings(&mut self, cx: &App) {
        let port = self.warp_port.read(cx).value();
        let warp_port = match port.trim() {
            "" => None,
            value => match value.parse() {
                Ok(port) => Some(port),
                Err(_) => {
                    self.settings_notice = "Enter a WARP proxy port from 1 to 65535.".into();
                    return;
                }
            },
        };
        let settings = Settings {
            download_folder: self.default_folder.read(cx).value().trim().to_owned(),
            warp_port,
            parallel_downloads: match self.parallel_downloads.read(cx).value().trim().parse() {
                Ok(value @ 1..=8) => value,
                _ => {
                    self.settings_notice =
                        "Enter a simultaneous download limit from 1 to 8.".into();
                    return;
                }
            },
        };
        let result = bin_manager::data_dir()
            .and_then(|dir| settings.save(&dir).map_err(|error| error.to_string()));
        match result {
            Ok(()) => {
                self.settings = settings;
                self.settings_notice = "Settings saved.".into();
                self.pump_queue();
                #[cfg(windows)]
                {
                    self.disk_folder = self
                        .download_folder(self.folder.read(cx).value().trim())
                        .to_owned();
                    self.refresh_disk_space();
                }
            }
            Err(error) => self.settings_notice = format!("Could not save settings. {error}"),
        }
    }

    #[cfg(windows)]
    fn refresh_disk_space(&mut self) {
        self.disk_check += 1;
        let request = self.disk_check;
        let folder = self.disk_folder.clone();
        let events = self.events.clone();
        self.runtime.spawn_blocking(move || {
            let _ = events.send(Event::DiskSpace(
                request,
                commands::available_disk_space(&folder),
            ));
        });
    }

    fn append_terminal(&mut self, color: u32, output: &str) {
        let time = chrono::Local::now().format("%H:%M:%S");
        for line in output.lines() {
            if self.terminal_output.len() == 500 {
                self.terminal_output.pop_front();
            }
            let line: String = line.chars().take(4096).collect();
            self.terminal_output
                .push_back((color, format!("{time}  {line}")));
        }
        self.terminal_scroll.scroll_to_bottom();
    }

    fn terminal_view(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Terminal"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(MUTED))
                                    .child("Activity log for yt-dlp and FFmpeg"),
                            ),
                    )
                    .child(
                        Button::new("clear-terminal")
                            .label("Clear output")
                            .disabled(self.terminal_output.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.terminal_output.clear();
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("terminal-output")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.terminal_scroll)
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(RAIL))
                    .p_3()
                    .font_family(if cfg!(windows) {
                        "Consolas"
                    } else {
                        "monospace"
                    })
                    .text_sm()
                    .when(self.terminal_output.is_empty(), |output| {
                        output.child(
                            div()
                                .text_color(rgb(MUTED))
                                .child("Waiting for app activity…"),
                        )
                    })
                    .children(self.terminal_output.iter().map(|(color, line)| {
                        div()
                            .min_h(px(18.))
                            .text_color(rgb(*color))
                            .child(line.clone())
                    })),
            )
    }

    fn import_history(&mut self, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import download history JSON".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = async {
                let paths = selection
                    .await
                    .map_err(|e| e.to_string())?
                    .map_err(|e| e.to_string())?;
                let Some(path) = paths.and_then(|paths| paths.into_iter().next()) else {
                    return Ok(None);
                };
                cx.background_executor()
                    .spawn(async move {
                        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                        serde_json::from_slice::<Vec<Download>>(&bytes)
                            .map(Some)
                            .map_err(|e| e.to_string())
                    })
                    .await
            }
            .await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(Some(items)) => {
                        let mut ids: std::collections::HashSet<_> =
                            view.history.iter().map(|item| item.id.clone()).collect();
                        let mut count = 0;
                        for mut item in items {
                            if !ids.insert(item.id.clone()) {
                                continue;
                            }
                            if is_active(&item) {
                                item.status = "interrupted".into();
                            }
                            view.history.push(item);
                            count += 1;
                        }
                        view.settings_notice = format!("Imported {count} downloads.");
                        if count > 0 {
                            view.persist();
                        }
                    }
                    Ok(None) => return,
                    Err(error) => {
                        view.settings_notice = format!("Could not import history. {error}")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_default_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selection = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose a default download folder".into()),
        });
        cx.spawn_in(window, async move |view, window| {
            let result = selection
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = view.update_in(window, |view, window, cx| {
                match result {
                    Ok(Some(paths)) => {
                        if let Some(path) = paths.into_iter().next() {
                            view.default_folder.update(cx, |input, cx| {
                                input.set_value(path.to_string_lossy().into_owned(), window, cx);
                            });
                            view.settings_notice.clear();
                        }
                    }
                    Ok(None) => return,
                    Err(error) => {
                        view.settings_notice = format!("Could not choose a folder. {error}")
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn settings_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let section = |title| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_5()
                .rounded_2xl()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
        };
        let hint = |text: &'static str| div().text_sm().text_color(rgb(MUTED)).child(text);
        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .child(div().w_full().max_w(px(820.)).mx_auto().p_6().flex().flex_col().gap_4()
                .child(div().text_xl().font_weight(FontWeight::BOLD).child("Settings"))
                .child(section("Default save folder")
                    .child(div().flex().items_center().gap_2()
                        .child(div().min_w(px(0.)).flex_1().child(Input::new(&self.default_folder)))
                        .child(Button::new("browse-default").label("Browse…")
                            .on_click(cx.listener(|view, _, window, cx| view.choose_default_folder(window, cx)))))
                    .child(hint("Leave blank to use the system Downloads folder. You can override this when starting a download.")))
                .child(section("Cloudflare WARP proxy port")
                    .child(div().w(px(220.)).child(Input::new(&self.warp_port)))
                    .child(hint("Enter the port from WARP’s Local proxy mode. Leave blank to use the system connection.")))
                .child(section("Simultaneous downloads")
                    .child(div().w(px(120.)).child(Input::new(&self.parallel_downloads)))
                    .child(hint("Set the number of downloads that can run at once, from 1 to 8.")))
                .child(div().flex().items_center().gap_3()
                    .child(Button::new("save-settings").label("Save settings").primary()
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.save_settings(cx);
                            cx.notify();
                        })))
                    .when(!self.settings_notice.is_empty(), |row| {
                        row.child(div().text_sm().text_color(rgb(MUTED)).child(self.settings_notice.clone()))
                    }))
                .child(section("Download history")
                    .child(hint("Import a MeowLoad history JSON file or clear inactive entries. Downloaded files stay on disk."))
                    .child(div().flex().flex_wrap().gap_2()
                        .child(Button::new("import").label("Import history")
                            .on_click(cx.listener(|view, _, _, cx| view.import_history(cx))))
                        .child(Button::new("clear").label("Clear history")
                            .disabled(self.history.iter().all(is_active))
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.history.retain(is_active);
                                view.persist();
                                view.settings_notice = "Inactive history entries cleared.".into();
                                cx.notify();
                            })))))
            )
    }

    fn setup(&mut self) {
        self.busy = true;
        self.status = "Checking yt-dlp and FFmpeg…".into();
        self.append_terminal(ACCENT, "Checking yt-dlp and FFmpeg…");
        let events = self.events.clone();
        self.runtime.spawn(async move {
            let progress = events.clone();
            let result = commands::check_and_prepare_binaries(move |update| {
                let _ = progress.send(Event::SetupProgress(update));
            })
            .await;
            let _ = events.send(Event::Setup(result));
        });
    }

    fn inspect(&mut self, cx: &App, use_browser: bool) {
        let url = self.url.read(cx).value().trim().to_owned();
        if !is_media_url(&url) {
            self.status = "Enter an HTTP or HTTPS media URL.".into();
            self.append_terminal(PEACH, "Enter an HTTP or HTTPS media URL.");
            return;
        }
        self.begin_inspection(url, use_browser, None);
    }

    fn proxy(&self) -> Option<String> {
        self.settings
            .warp_port
            .map(|port| format!("http://127.0.0.1:{port}"))
    }

    fn begin_inspection(&mut self, url: String, use_browser: bool, retry_id: Option<String>) {
        let proxy = self.proxy();
        self.busy = true;
        self.streams.clear();
        self.selected_stream = 0;
        self.inspection_url.clone_from(&url);
        self.inspection_browser = use_browser;
        self.retry_id = retry_id;
        self.downloads_scroll.set_offset(point(px(0.), px(0.)));
        self.status = if use_browser {
            "Opening browser. Press Play to detect the video."
        } else {
            "Inspecting media…"
        }
        .into();
        self.append_terminal(ACCENT, &self.status.clone());
        let events = self.events.clone();
        self.runtime.spawn(async move {
            let activity = |error, line| {
                let _ = events.send(Event::Activity(error, line));
            };
            let result = if use_browser {
                commands::inspect_with_browser(url, proxy, activity, |message| {
                    let _ = events.send(Event::BrowserStatus(message));
                })
                .await
            } else {
                commands::get_media_info(url, proxy, activity)
                    .await
                    .map(|media| vec![media])
            };
            let _ = events.send(Event::Inspected(result));
        });
    }

    fn download(&mut self, cx: &App) {
        let Some((source, media)) = self.streams.get(self.selected_stream) else {
            return;
        };
        let resolved = (source.clone(), commands::has_hls_formats(media));
        if let Some(id) = self.retry_id.take() {
            self.streams.clear();
            self.queue_retry(&id, Some(resolved));
            return;
        }
        let title = media["title"].as_str().unwrap_or(&source.url).to_owned();
        let thumbnail = media["thumbnail"].as_str().unwrap_or_default().to_owned();
        let output_dir = match self.resolve_destination(self.folder.read(cx).value().trim()) {
            Ok(path) => path,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let container = CONTAINERS[self.container].to_owned();
        let mut format = if self.container >= 3 {
            format!("bestaudio/best:{}", AUDIO_QUALITIES[self.quality])
        } else if let Some(height) = self
            .quality
            .checked_sub(1)
            .and_then(|index| self.heights.get(index))
        {
            format!("bestvideo[height<={height}]+bestaudio/best[height<={height}]")
        } else {
            "best".to_owned()
        };
        if self.container < 3 && self.subtitles > 0 {
            let language = self.language.read(cx).value();
            let language = language.trim();
            let language = if language.is_empty() { "en" } else { language };
            let mode = if self.subtitles == 1 { "embed" } else { "file" };
            format.push_str(&format!("|sub:{mode}:{language}"));
        }
        let plan = DownloadPlan {
            url: self.inspection_url.clone(),
            browser: self.inspection_browser,
            format,
            container,
            batch: false,
        };
        let item = queued_download(title, thumbnail, output_dir, plan);
        self.queued_sources.insert(item.id.clone(), resolved);
        self.history.insert(0, item);
        self.pump_queue();
    }

    fn resolve_destination(&self, folder: &str) -> Result<String, String> {
        let path = commands::download_path(self.download_folder(folder))?;
        std::path::absolute(path)
            .map(|path| path.to_string_lossy().into_owned())
            .map_err(|error| error.to_string())
    }

    fn download_batch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.batch_urls.read(cx).value();
        let links = match batch_links(text.as_str()) {
            Ok(links) => links,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        let output_dir = match self.resolve_destination("") {
            Ok(path) => path,
            Err(error) => {
                self.status = error;
                return;
            }
        };
        self.status = format!("Queued {} downloads.", links.len());
        for url in links {
            let plan = DownloadPlan {
                url: url.clone(),
                browser: false,
                format: "best".into(),
                container: "mp4".into(),
                batch: true,
            };
            self.history.insert(
                0,
                queued_download(url, String::new(), output_dir.clone(), plan),
            );
        }
        self.batch_urls
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.show_batch = false;
        self.filter = 0;
        self.pump_queue();
    }

    fn retry(&mut self, id: &str) {
        let Some(plan) = self
            .history
            .iter()
            .find(|item| item.id == id && can_retry(item))
            .and_then(|item| item.plan.clone())
        else {
            return;
        };
        if !is_media_url(&plan.url) {
            self.status = "This history entry has no valid source URL.".into();
            return;
        }
        if plan.browser {
            if !self.busy {
                self.begin_inspection(plan.url, true, Some(id.to_owned()));
            }
        } else {
            self.queue_retry(id, None);
        }
    }

    fn queue_retry(&mut self, id: &str, resolved: Option<(commands::MediaSource, bool)>) {
        let Some(item) = self
            .history
            .iter_mut()
            .find(|item| item.id == id && can_retry(item))
        else {
            return;
        };
        item.status = "queued".into();
        item.progress = None;
        item.file_path = None;
        if let Some(resolved) = resolved {
            self.queued_sources.insert(id.to_owned(), resolved);
        }
        self.pump_queue();
    }

    fn pump_queue(&mut self) {
        let running = self
            .history
            .iter()
            .filter(|item| item.status == "downloading")
            .count();
        let slots = self
            .settings
            .parallel_downloads
            .clamp(1, 8)
            .saturating_sub(running);
        let jobs: Vec<_> = self
            .history
            .iter_mut()
            .rev()
            .filter(|item| item.status == "queued")
            .filter_map(|item| item.plan.clone().map(|plan| (item, plan)))
            .take(if self.ready { slots } else { 0 })
            .map(|(item, plan)| {
                item.status = "downloading".into();
                (
                    item.id.clone(),
                    plan,
                    item.output_dir.clone(),
                    item.title.clone(),
                )
            })
            .collect();
        self.persist();
        for (id, plan, output_dir, title) in jobs {
            let resolved = self.queued_sources.remove(&id);
            self.append_terminal(ACCENT, &format!("[yt-dlp] Starting download: {title}"));
            self.launch_download(id, plan, output_dir, resolved);
        }
    }

    fn launch_download(
        &self,
        id: String,
        plan: DownloadPlan,
        output_dir: String,
        resolved: Option<(commands::MediaSource, bool)>,
    ) {
        let events = self.events.clone();
        let manager = self.manager.clone();
        let proxy = self.proxy();
        self.runtime.spawn(async move {
            let (source, has_hls_formats) = if let Some(resolved) = resolved {
                resolved
            } else {
                let result = tokio::time::timeout(
                    Duration::from_secs(45),
                    commands::get_media_info(plan.url.clone(), proxy, |error, line| {
                        let _ = events.send(Event::Activity(error, line));
                    }),
                )
                .await
                .unwrap_or_else(|_| Err("Media inspection timed out.".into()));
                match result {
                    Ok((source, media)) => {
                        let title = media["title"].as_str().unwrap_or(&plan.url).to_owned();
                        let thumbnail = media["thumbnail"].as_str().unwrap_or_default().to_owned();
                        let _ = events.send(Event::Resolved(id.clone(), title, thumbnail));
                        (source, commands::has_hls_formats(&media))
                    }
                    Err(error) => {
                        let _ = events.send(Event::Failed(id, error));
                        return;
                    }
                }
            };
            let progress = events.clone();
            let activity = events.clone();
            if let Err(error) = commands::start_download(
                move |update| {
                    let _ = progress.send(Event::Progress(update));
                },
                move |error, line| {
                    let _ = activity.send(Event::Activity(error, line));
                },
                id.clone(),
                source,
                plan.format,
                output_dir,
                plan.container,
                has_hls_formats,
                plan.batch,
                &manager,
            )
            .await
            {
                let _ = events.send(Event::Failed(id, error));
            }
        });
    }

    fn open_download(&mut self, path: &std::path::Path) {
        let media = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                CONTAINERS
                    .iter()
                    .any(|format| format.eq_ignore_ascii_case(extension))
            });
        if !media || !path.is_absolute() || !path.is_file() {
            self.status = "The downloaded media file could not be found. Check its folder.".into();
        } else if let Err(error) = open::that_detached(path) {
            self.status = format!("Could not open the downloaded file. {error}");
        }
    }

    fn persist(&mut self) {
        let Some(path) = &self.history_path else {
            return;
        };
        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let temp = path.with_extension("tmp");
            std::fs::write(&temp, serde_json::to_vec_pretty(&self.history)?)?;
            std::fs::rename(temp, path)
        })();
        if let Err(error) = result {
            self.status = format!("Could not save download history. {error}");
            self.append_terminal(PEACH, &self.status.clone());
        }
    }

    fn select_stream(&mut self, index: usize) {
        let Some((_, media)) = self.streams.get(index) else {
            return;
        };
        self.selected_stream = index;
        self.heights = media["formats"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|format| {
                format["vcodec"]
                    .as_str()
                    .is_some_and(|codec| codec != "none")
            })
            .filter_map(|format| format["height"].as_u64())
            .collect();
        self.heights.sort_unstable_by(|a, b| b.cmp(a));
        self.heights.dedup();
        self.quality = 0;
        if let Some(source) = media["thumbnail"].as_str().map(str::to_owned) {
            let events = self.events.clone();
            self.runtime.spawn(async move {
                if thumbnail::cache(&source).await.is_some() {
                    let _ = events.send(Event::PreviewReady);
                }
            });
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            #[cfg(windows)]
            Event::DiskSpace(request, bytes) => {
                if request == self.disk_check {
                    self.disk_space = bytes;
                }
            }
            Event::BrowserStatus(message) => self.status = message,
            Event::Activity(is_error, message) => {
                self.append_terminal(if is_error { PEACH } else { TEXT }, &message);
            }
            Event::PreviewReady => {}
            Event::SetupProgress(progress) => {
                let downloaded = progress.downloaded_bytes / 1_048_576;
                let total = progress.total_bytes / 1_048_576;
                self.status = if total == 0 {
                    format!("Downloading {} · {downloaded} MiB", progress.binary_name)
                } else {
                    format!(
                        "Downloading {} · {downloaded} / {total} MiB",
                        progress.binary_name
                    )
                };
            }
            Event::Setup(result) => {
                self.busy = false;
                self.ready = result.is_ok();
                self.status = result.err().unwrap_or_default();
                if self.ready {
                    self.append_terminal(ACCENT, "yt-dlp and FFmpeg are ready.");
                    if self.history.iter().any(|item| item.status == "queued") {
                        self.pump_queue();
                    }
                } else {
                    self.append_terminal(PEACH, &self.status.clone());
                }
            }
            Event::Inspected(result) => {
                self.busy = false;
                match result {
                    Ok(streams) => {
                        self.append_terminal(ACCENT, "[yt-dlp] Media inspection complete.");
                        self.streams = streams;
                        self.select_stream(0);
                        self.status = if self.retry_id.is_some() {
                            "Choose a stream and select Retry download to reuse the saved options."
                                .into()
                        } else {
                            String::new()
                        };
                    }
                    Err(error) => {
                        self.retry_id = None;
                        self.append_terminal(PEACH, &error);
                        self.status = error;
                    }
                }
            }
            Event::Resolved(id, title, thumbnail) => {
                if let Some(item) = self
                    .history
                    .iter_mut()
                    .find(|item| item.id == id && item.status == "downloading")
                {
                    item.title = title;
                    item.thumbnail = thumbnail;
                }
            }
            Event::Progress(progress) => {
                if let Some(item) = self
                    .history
                    .iter_mut()
                    .find(|item| item.id == progress.id && item.status == "downloading")
                {
                    let terminal = progress.status != "downloading";
                    if progress.status == "error" {
                        self.status = progress
                            .error
                            .clone()
                            .unwrap_or_else(|| "yt-dlp could not complete the download.".into());
                    }
                    item.status.clone_from(&progress.status);
                    if let Some(path) = &progress.file_path {
                        item.file_path = Some(path.clone());
                    }
                    item.progress = Some(progress);
                    if terminal {
                        let success = item.status == "finished";
                        let message = if success {
                            format!("[yt-dlp] Download completed: {}", item.title)
                        } else {
                            format!("[yt-dlp] Download failed: {}", item.title)
                        };
                        self.append_terminal(if success { ACCENT } else { PEACH }, &message);
                        self.pump_queue();
                        #[cfg(windows)]
                        self.refresh_disk_space();
                    }
                }
            }
            Event::Failed(id, error) => {
                self.append_terminal(PEACH, &error);
                self.status = error;
                if let Some(item) = self.history.iter_mut().find(|item| item.id == id) {
                    item.status = "error".into();
                }
                self.pump_queue();
            }
            Event::Cancelled(id) => {
                if let Some(item) = self.history.iter_mut().find(|item| item.id == id) {
                    item.status = "cancelled".into();
                    let message = format!("[yt-dlp] Download cancelled: {}", item.title);
                    self.append_terminal(MUTED, &message);
                }
                self.pump_queue();
            }
        }
    }
}

fn option_menu(
    id: &'static str,
    label: &str,
    choices: Vec<String>,
    selected: usize,
    apply: fn(&mut MeowLoad, usize),
    cx: &Context<MeowLoad>,
) -> impl IntoElement {
    let view = cx.weak_entity();
    Button::new(id)
        .label(format!("{label} · {}", choices[selected]))
        .dropdown_menu(move |menu, _, _| {
            choices
                .iter()
                .enumerate()
                .fold(menu, |menu, (index, choice)| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(choice.clone())
                            .checked(index == selected)
                            .on_click(move |_, _, cx| {
                                let _ = view.update(cx, |view, cx| {
                                    apply(view, index);
                                    cx.notify();
                                });
                            }),
                    )
                })
        })
}

impl MeowLoad {
    fn downloads_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let panel = || {
            div()
                .flex()
                .flex_col()
                .gap_4()
                .p_5()
                .rounded_2xl()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
        };
        let field = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().text_color(rgb(MUTED)).child(label))
                .child(Input::new(input))
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .w_full()
            .max_w(px(1040.))
            .mx_auto()
            .px_6()
            .py_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id("mascot")
                            .relative()
                            .size(px(48.))
                            .flex_shrink_0()
                            .rounded_full()
                            .bg(linear_gradient(
                                135.,
                                linear_color_stop(rgb(0x3b2b68), 0.),
                                linear_color_stop(rgb(0x201b38), 1.),
                            ))
                            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                                if *hovered {
                                    this.mascot_leaps += 1;
                                    cx.notify();
                                }
                            }))
                            .child(
                                svg()
                                    .path(MASCOT)
                                    .absolute()
                                    .left(px(5.))
                                    .size(px(38.))
                                    .text_color(rgb(ACCENT))
                                    .with_animation(
                                        ("mascot-leap", self.mascot_leaps),
                                        Animation::new(Duration::from_millis(560)),
                                        |cat, frame| cat.top(px(5. - 0.6 * mascot_leap(frame))),
                                    ),
                            ),
                    )
                    .child(
                        div().flex().flex_col().child(
                            div()
                                .text_xl()
                                .font_weight(FontWeight::BOLD)
                                .child("MeowLoad"),
                        ),
                    ),
            )
            .child(
                Button::new("open-downloads")
                    .label("Open downloads")
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Err(error) =
                            commands::open_file_location(&this.settings.download_folder)
                        {
                            this.status = error;
                            cx.notify();
                        }
                    })),
            )
            .with_animation(
                "header-entrance",
                Animation::new(Duration::from_millis(260)),
                |header, frame| header.opacity(0.45 + 0.55 * frame),
            );
        let mut page = div()
            .w_full()
            .max_w(px(1040.))
            .mx_auto()
            .flex()
            .flex_col()
            .gap_5()
            .p_6()
            .child(
                panel()
                    .border_color(rgb(0x373258))
                    .bg(linear_gradient(
                        115.,
                        linear_color_stop(rgb(0x211b36), 0.),
                        linear_color_stop(rgb(0x13242c), 1.),
                    ))
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Add a download"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_end()
                            .gap_3()
                            .child(field("Media URL", &self.url).min_w(px(205.)))
                            .child(
                                Button::new("inspect")
                                    .primary()
                                    .label(if self.ready && self.busy {
                                        "Inspecting"
                                    } else {
                                        "Inspect"
                                    })
                                    .disabled(!self.ready || self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.inspect(cx, false);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("inspect-browser")
                                    .label("Inspect in browser")
                                    .disabled(!self.ready || self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.inspect(cx, true);
                                        cx.notify();
                                    })),
                            ),
                    ),
            );

        if !self.status.is_empty() {
            let status = div()
                .flex()
                .items_center()
                .gap_2()
                .when(self.busy, |status| status.child(loading_indicator()))
                .child(div().min_w(px(0.)).child(self.status.clone()));
            page = page.child(panel().py_3().child(status).when(
                !self.ready && !self.busy,
                |row| {
                    row.child(Button::new("retry-setup").label("Retry setup").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.setup();
                            cx.notify();
                        }),
                    ))
                },
            ));
        }

        page = page.child(
            div().flex().items_center().justify_end().child(
                Button::new("toggle-batch")
                    .label(if self.show_batch {
                        "Hide batch downloads"
                    } else {
                        "Batch downloads"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_batch = !this.show_batch;
                        cx.notify();
                    })),
            ),
        );
        if self.show_batch {
            page =
                page.child(
                    panel()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Batch downloads"),
                        )
                        .child(Input::new(&self.batch_urls).h(px(94.)))
                        .child(div().text_sm().text_color(rgb(MUTED)).child(
                            "Uses best available quality, MP4, and your default save folder.",
                        ))
                        .child(
                            div().flex().justify_end().child(
                                Button::new("start-batch")
                                    .primary()
                                    .label("Queue downloads")
                                    .disabled(!self.ready)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.download_batch(window, cx);
                                        cx.notify();
                                    })),
                            ),
                        ),
                );
        }

        if let Some((source, media)) = self.streams.get(self.selected_stream) {
            let audio = self.container >= 3;
            let quality_choices = if audio {
                std::iter::once("Best audio".to_owned())
                    .chain(AUDIO_QUALITIES[1..].iter().map(|rate| rate.to_string()))
                    .collect()
            } else {
                std::iter::once("Best video".to_owned())
                    .chain(self.heights.iter().map(|height| format!("{height}p")))
                    .collect()
            };
            page = page.child(
                panel()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(media["title"].as_str().unwrap_or(&source.url).to_owned()),
                    )
                    .when(self.streams.len() > 1, |card| {
                        let choices = self
                            .streams
                            .iter()
                            .enumerate()
                            .map(|(index, (source, media))| stream_label(index, source, media))
                            .collect();
                        card.child(div().flex().child(option_menu(
                            "stream-choice",
                            "Stream",
                            choices,
                            self.selected_stream,
                            MeowLoad::select_stream,
                            cx,
                        )))
                    })
                    .when_some(
                        media["thumbnail"]
                            .as_str()
                            .and_then(thumbnail::path)
                            .filter(|path| path.is_file()),
                        |card, path| card.child(img(path).w(px(176.)).h(px(99.)).rounded_lg()),
                    )
                    .when_some(media["duration_string"].as_str(), |card, duration| {
                        card.child(format!("Duration · {duration}"))
                    })
                    .when_some(
                        media["uploader"]
                            .as_str()
                            .or_else(|| media["channel"].as_str()),
                        |card, uploader| {
                            card.child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(MUTED))
                                    .child(uploader.to_owned()),
                            )
                        },
                    )
                    .when(self.retry_id.is_none(), |card| {
                        card.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(option_menu(
                                    "format",
                                    "Format",
                                    CONTAINERS
                                        .iter()
                                        .map(|format| format.to_uppercase())
                                        .collect(),
                                    self.container,
                                    |view, index| {
                                        view.container = index;
                                        view.quality = 0;
                                    },
                                    cx,
                                ))
                                .child(option_menu(
                                    "quality",
                                    "Quality",
                                    quality_choices,
                                    self.quality,
                                    |view, index| view.quality = index,
                                    cx,
                                ))
                                .when(!audio, |row| {
                                    row.child(option_menu(
                                        "subtitles",
                                        "Subtitles",
                                        SUBTITLE_MODES
                                            .iter()
                                            .map(|mode| mode.to_string())
                                            .collect(),
                                        self.subtitles,
                                        |view, index| view.subtitles = index,
                                        cx,
                                    ))
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_3()
                            .when(self.retry_id.is_none(), |row| {
                                row.child(field("Save to", &self.folder))
                            })
                            .when(
                                self.retry_id.is_none() && !audio && self.subtitles > 0,
                                |row| row.child(field("Subtitle language", &self.language)),
                            )
                            .child(
                                Button::new("download")
                                    .primary()
                                    .label(if self.retry_id.is_some() {
                                        "Retry download"
                                    } else {
                                        "Download"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.download(cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .with_animation(
                        "preview-entrance",
                        Animation::new(Duration::from_millis(220)),
                        |card, frame| card.opacity(frame).relative().top(px(8. * (1. - frame))),
                    ),
            );
        }

        let mut downloads = div().flex().flex_col().gap_3().child(
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_3()
                .child(
                    div()
                        .flex_1()
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Downloads"),
                )
                .children({
                    #[cfg(windows)]
                    let space = self.disk_space;
                    #[cfg(not(windows))]
                    let space: Option<u64> = None;
                    space.map(|bytes| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .rounded_full()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgb(SURFACE))
                            .px_3()
                            .py_1()
                            .text_sm()
                            .child(
                                div()
                                    .text_color(rgb(MINT))
                                    .child(format_bytes(bytes as f64)),
                            )
                            .child(div().text_color(rgb(MUTED)).child("free"))
                    })
                }),
        );
        let active_count = self.history.iter().filter(|item| is_active(item)).count();
        let filters = [
            "All".to_owned(),
            format!("Active ({active_count})"),
            "Completed".to_owned(),
            "Issues".to_owned(),
        ];
        downloads = downloads.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .p_2()
                .rounded_xl()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(RAIL))
                .children(filters.into_iter().enumerate().map(|(index, label)| {
                    Button::new(("history-filter", index))
                        .label(label)
                        .when(index == self.filter, |button| button.primary())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.filter = index;
                            cx.notify();
                        }))
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(125.))
                        .child(Input::new(&self.search)),
                ),
        );
        let query = self.search.read(cx).value().trim().to_lowercase();
        let mut visible = self
            .history
            .iter()
            .filter(|item| item.status == "downloading")
            .chain(
                self.history
                    .iter()
                    .filter(|item| item.status != "downloading"),
            )
            .filter(|item| {
                let group = match item.status.as_str() {
                    "downloading" | "queued" => 1,
                    "finished" => 2,
                    _ => 3,
                };
                (self.filter == 0 || self.filter == group)
                    && item.title.to_lowercase().contains(&query)
            })
            .peekable();
        if visible.peek().is_none() {
            downloads = downloads.child(
                panel()
                    .items_center()
                    .py_10()
                    .text_color(rgb(MUTED))
                    .child(
                        svg()
                            .path(PAW)
                            .size(px(32.))
                            .text_color(rgb(ACCENT))
                            .with_animation(
                                "empty-paw",
                                Animation::new(Duration::from_millis(430)),
                                |paw, frame| {
                                    paw.relative()
                                        .top(px(-0.55 * mascot_leap(frame)))
                                        .opacity(0.35 + 0.65 * frame)
                                },
                            ),
                    )
                    .child(if self.history.is_empty() {
                        "No downloads yet"
                    } else {
                        "No matching downloads"
                    }),
            );
        }
        for item in visible {
            let status = match (&*item.status, &item.progress) {
                ("downloading", Some(progress)) => progress.phase.clone(),
                ("downloading", None) => "Starting…".into(),
                ("queued", _) => "Queued".into(),
                ("finished", _) => "Completed".into(),
                ("error", _) => "Download failed".into(),
                ("cancelled", _) => "Cancelled".into(),
                _ => "Interrupted".into(),
            };
            let id = item.id.clone();
            let status_color = match item.status.as_str() {
                "downloading" => CYAN,
                "finished" => MINT,
                "error" => 0xffa9b9,
                _ => MUTED,
            };
            let mut row = panel()
                .gap_3()
                .when(item.status == "downloading", |card| {
                    card.border_color(rgb(0x474077)).bg(rgb(0x1b1c30))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            if let Some(path) =
                                thumbnail::path(&item.thumbnail).filter(|path| path.is_file())
                            {
                                img(path)
                                    .w(px(112.))
                                    .h(px(63.))
                                    .flex_shrink_0()
                                    .rounded_lg()
                                    .into_any_element()
                            } else {
                                div()
                                    .size(px(48.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_lg()
                                    .bg(rgb(0x28223f))
                                    .child(
                                        svg()
                                            .path(DOWNLOAD_ICON)
                                            .size(px(20.))
                                            .text_color(rgb(ACCENT)),
                                    )
                                    .into_any_element()
                            },
                        )
                        .child(
                            div()
                                .min_w(px(0.))
                                .flex_1()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap_1()
                                .child(
                                    div()
                                        .rounded_full()
                                        .bg(rgb(RAIL))
                                        .px_2()
                                        .py_0p5()
                                        .text_xs()
                                        .text_color(rgb(status_color))
                                        .child(status),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(item.title.clone()),
                                ),
                        ),
                );
            let folder = if item.output_dir.is_empty() {
                dirs::download_dir()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "Downloads".into())
            } else {
                item.output_dir.clone()
            };
            row = row.child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(folder)
                    .when(!item.date.is_empty(), |details| {
                        details.child(format!(" · {}", item.date))
                    }),
            );
            if item.status == "downloading" {
                let progress = item.progress.as_ref();
                let fraction = progress.and_then(|progress| progress.percentage);
                let stats = progress
                    .map(transfer_stats)
                    .filter(|stats| !stats.is_empty());
                row = row
                    .child(download_track(&id, fraction))
                    .when_some(stats, |row, stats| {
                        row.child(div().text_sm().text_color(rgb(MUTED)).child(stats))
                    })
                    .child(
                        div().flex().justify_end().child(
                            Button::new((ElementId::from("cancel"), id.clone()))
                                .label("Cancel")
                                .disabled(item.progress.is_none())
                                .on_click(cx.listener(move |this, _, _, _| {
                                    let manager = this.manager.clone();
                                    let events = this.events.clone();
                                    let id = id.clone();
                                    this.runtime.spawn(async move {
                                        if commands::cancel_download(id.clone(), &manager)
                                            .await
                                            .is_ok()
                                        {
                                            let _ = events.send(Event::Cancelled(id));
                                        }
                                    });
                                })),
                        ),
                    );
            } else if item.status == "queued" {
                row = row.child(
                    div().flex().justify_end().child(
                        Button::new((ElementId::from("cancel-queued"), id.clone()))
                            .label("Cancel")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.queued_sources.remove(&id);
                                this.handle(Event::Cancelled(id.clone()));
                                cx.notify();
                            })),
                    ),
                );
            } else {
                let output = item.output_dir.clone();
                row = row.child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .when_some(
                            item.file_path.clone().filter(|_| item.status == "finished"),
                            |actions, path| {
                                actions.child(
                                    Button::new((ElementId::from("open-file"), id.clone()))
                                        .label("Open file")
                                        .primary()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.open_download(&path);
                                            cx.notify();
                                        })),
                                )
                            },
                        )
                        .when(can_retry(item), |actions| {
                            let retry = id.clone();
                            actions.child(
                                Button::new((ElementId::from("retry-download"), id.clone()))
                                    .label("Retry")
                                    .primary()
                                    .disabled(
                                        !self.ready
                                            || (self.busy
                                                && item
                                                    .plan
                                                    .as_ref()
                                                    .is_some_and(|plan| plan.browser)),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.retry(&retry);
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(
                            Button::new((ElementId::from("folder"), id.clone()))
                                .label("Open folder")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Err(error) = commands::open_file_location(&output) {
                                        this.status = error;
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new((ElementId::from("remove"), id.clone()))
                                .label("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.history.retain(|item| item.id != id);
                                    this.persist();
                                    cx.notify();
                                })),
                        ),
                );
            }
            downloads = downloads.child(row);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(RAIL))
                    .child(header),
            )
            .child(
                div()
                    .id("content")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .track_scroll(&self.downloads_scroll)
                    .child(page.child(downloads)),
            )
    }
}

impl Render for MeowLoad {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .w(px(60.))
                    .flex_shrink_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .border_r_1()
                    .border_color(rgb(BORDER))
                    .bg(rgb(RAIL))
                    .children(
                        [
                            ("Downloads", DOWNLOAD_ICON, Page::Downloads),
                            ("Terminal", TERMINAL_ICON, Page::Terminal),
                            ("Settings", SETTINGS_ICON, Page::Settings),
                        ]
                        .map(|(label, icon, page)| {
                            let selected = self.page == page;
                            Button::new(label)
                                .tooltip(label)
                                .when(selected, |button| button.primary())
                                .child(
                                    svg().path(icon).size(px(18.)).text_color(rgb(if selected {
                                        TEXT
                                    } else {
                                        MUTED
                                    })),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.page = page;
                                    if page == Page::Terminal {
                                        this.terminal_scroll.scroll_to_bottom();
                                    }
                                    cx.notify();
                                }))
                        }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h_full()
                    .child(match self.page {
                        Page::Downloads => self.downloads_view(cx).into_any_element(),
                        Page::Terminal => self.terminal_view(cx).into_any_element(),
                        Page::Settings => self.settings_view(cx).into_any_element(),
                    }),
            )
    }
}

fn main() {
    Application::new()
        .with_assets(MeowLoadAssets)
        .run(|cx: &mut App| {
            gpui_component::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let theme = Theme::global_mut(cx);
            theme.background = rgb(BACKGROUND).into();
            theme.foreground = rgb(TEXT).into();
            theme.border = rgb(BORDER).into();
            theme.input = rgb(0x363950).into();
            theme.ring = rgb(ACCENT).into();
            theme.muted_foreground = rgb(MUTED).into();
            theme.primary = rgb(VIOLET).into();
            theme.primary_hover = rgb(0x886cf7).into();
            theme.primary_active = rgb(0x694bd6).into();
            theme.primary_foreground = rgb(0xffffff).into();
            theme.secondary = rgb(0x24283a).into();
            theme.secondary_hover = rgb(0x30364c).into();
            theme.secondary_active = rgb(0x343b54).into();
            theme.secondary_foreground = rgb(TEXT).into();
            theme.radius = px(9.);
            theme.radius_lg = px(16.);
            cx.on_window_closed(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let bounds = Bounds::centered(None, size(px(920.), px(680.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("MeowLoad".into()),
                        ..Default::default()
                    }),
                    window_min_size: Some(size(px(620.), px(420.))),
                    ..Default::default()
                },
                |window, cx| {
                    let view = cx.new(|cx| MeowLoad::new(window, cx));
                    cx.new(|cx| Root::new(view, window, cx))
                },
            )
            .expect("open MeowLoad window");
            cx.activate(true);
        });
}

#[cfg(test)]
mod settings_tests {
    use super::{Settings, batch_links};

    #[test]
    fn batch_validates_lines_and_deduplicates_in_input_order() {
        assert_eq!(
            batch_links(
                " https://example.com/2\r\n\r\nhttp://example.com/1\nhttps://example.com/2"
            )
            .unwrap(),
            ["https://example.com/2", "http://example.com/1"]
        );
        assert!(
            batch_links("https://example.com/1\nfile:///video.mp4")
                .unwrap_err()
                .contains("Line 2")
        );
        assert!(batch_links(" ").is_err());
    }

    #[test]
    fn settings_use_defaults_and_can_be_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path();
        assert!(Settings::load(path).download_folder.is_empty());

        let saved = Settings {
            download_folder: "Custom Media Folder".into(),
            warp_port: "40000".parse().ok(),
            parallel_downloads: 4,
        };
        saved.save(path).unwrap();
        let loaded = Settings::load(path);
        assert_eq!(loaded.download_folder, saved.download_folder);
        assert_eq!(loaded.warp_port.unwrap().get(), 40000);
        assert_eq!(loaded.parallel_downloads, 4);

        Settings::default().save(path).unwrap();
        assert!(Settings::load(path).download_folder.is_empty());
        assert!(Settings::load(path).warp_port.is_none());
    }
}
