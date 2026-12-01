use crate::bin_manager::{self, get_binaries_dir};
use futures_util::StreamExt;
use regex::Regex;
use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

#[cfg(target_os = "windows")]
#[allow(unused_imports)]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

#[derive(Clone, Serialize)]
pub struct DownloadProgressPayload {
    pub id: String,
    pub percentage: Option<f32>,
    pub downloaded_bytes: Option<f64>,
    pub total_bytes: Option<f64>,
    pub total_is_estimate: bool,
    pub speed: Option<f64>,
    pub eta: Option<u64>,
    pub phase: String,
    pub status: String, // "downloading" | "finished" | "error"
    pub error: Option<String>,
    pub file_path: Option<std::path::PathBuf>,
}

pub struct DownloadManager {
    pub processes: Arc<Mutex<HashMap<String, Child>>>,
}

impl DownloadManager {
    pub fn new() -> Self {
        Self {
            processes: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

pub async fn check_and_prepare_binaries(
    progress: impl Fn(bin_manager::DownloadProgress) + Send + Sync,
) -> Result<bool, String> {
    let target_os = std::env::consts::OS;

    let (ytdlp_url, ytdlp_name) = match target_os {
        "windows" => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
            "yt-dlp.exe",
        ),
        "macos" => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos",
            "yt-dlp",
        ),
        "linux" => (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp",
            "yt-dlp",
        ),
        _ => return Err("Unsupported Operating System".into()),
    };

    // 1. Download yt-dlp binary if missing
    let bin_dir = get_binaries_dir()?;
    let ytdlp_path = bin_manager::ytdlp_path(&bin_dir, ytdlp_name);
    if ytdlp_path.is_file() {
        let mut version_command = Command::new(&ytdlp_path);
        version_command
            .kill_on_drop(true)
            .args(["--ignore-config", "--version"]);
        #[cfg(windows)]
        version_command.creation_flags(CREATE_NO_WINDOW);
        let version = version_command
            .output()
            .await
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            .unwrap_or_default();
        if let Err(error) =
            bin_manager::update_ytdlp(&progress, &bin_dir, ytdlp_name, &version).await
        {
            if version.is_empty() {
                return Err(format!("Could not repair yt-dlp. {error}"));
            }
            eprintln!("[yt-dlp] Update check failed. Using {version}. {error}");
        }
    } else {
        bin_manager::download_file(&progress, ytdlp_url, ytdlp_name).await?;
    }

    // 2. Resolve or preparation for FFmpeg
    let bin_dir = get_binaries_dir()?;
    let ffmpeg_exe = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    // Check if system ffmpeg exists on Linux/macOS before downloading
    if !bin_dir.join(ffmpeg_exe).exists() {
        if target_os == "windows" {
            let ffmpeg_url = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
            let zip_path = bin_manager::download_file(&progress, ffmpeg_url, "ffmpeg.zip").await?;
            bin_manager::extract_ffmpeg_zip(&zip_path, &bin_dir)?;
        } else if target_os == "linux" {
            // Check if user has system ffmpeg installed via pacman/apt first
            if std::process::Command::new("ffmpeg")
                .arg("-version")
                .output()
                .is_err()
            {
                // Download static Linux x86_64 FFmpeg binary tarball
                let ffmpeg_url =
                    "https://johnvansickle.com/ffmpeg/releases/ffmpeg-release-amd64-static.tar.xz";
                let tar_path =
                    bin_manager::download_file(&progress, ffmpeg_url, "ffmpeg.tar.xz").await?;
                // Extract static binary
                bin_manager::extract_ffmpeg_tar_xz(&tar_path, &bin_dir)?;
            }
        }
    }

    Ok(true)
}

#[derive(Clone, Deserialize)]
pub struct MediaSource {
    pub url: String,
    pub referer: Option<String>,
    user_agent: Option<String>,
    title: Option<String>,
    #[serde(skip)]
    pub proxy: Option<String>,
}

pub type InspectedMedia = (MediaSource, Value);

pub fn has_hls_formats(media: &Value) -> bool {
    media["formats"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|format| matches!(format["protocol"].as_str(), Some("m3u8" | "m3u8_native")))
}

pub async fn inspect_with_browser(
    url: String,
    proxy: Option<String>,
    activity: impl Fn(bool, String),
    status: impl Fn(String),
) -> Result<Vec<InspectedMedia>, String> {
    #[cfg(windows)]
    let mut command = crate::browser_runtime::capture_command(&status).await?;
    #[cfg(not(windows))]
    let mut command = Command::new(
        dirs::data_local_dir()
            .map(|dir| dir.join("Meowload/browser/bin/python"))
            .filter(|path| path.is_file())
            .unwrap_or_else(|| "python3".into()),
    );
    status("Opening browser. Press Play to detect the video.".into());
    command.kill_on_drop(true).args([
        "-I",
        "-c",
        include_str!("browser_capture.py"),
        &url,
        proxy.as_deref().unwrap_or_default(),
        if cfg!(windows) {
            "camoufox"
        } else {
            "chromium"
        },
    ]);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);

    let output = tokio::time::timeout(Duration::from_secs(130), command.output())
        .await
        .map_err(|_| "Browser inspection timed out. Try again and start playback promptly.")?
        .map_err(|error| format!("Could not run Python for browser inspection. {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let candidates: Vec<MediaSource> = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Could not read detected browser streams. {error}"))?;
    if candidates.is_empty() {
        return Err("No video stream detected. Try again and press Play in the browser.".into());
    }

    activity(
        false,
        "Browser detected media. Checking download formats…".into(),
    );
    let inspected = futures_util::future::join_all(candidates.into_iter().map(|mut source| {
        let activity = &activity;
        source.proxy.clone_from(&proxy);
        async move {
            let mut media =
                tokio::time::timeout(Duration::from_secs(10), inspect_source(&source, activity))
                    .await
                    .ok()?
                    .ok()?;
            if let Some(title) = &source.title {
                media["title"] = Value::String(title.clone());
            }
            Some((source, media))
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    if inspected.is_empty() {
        Err("The browser detected media, but yt-dlp could not inspect any of the streams.".into())
    } else {
        Ok(inspected)
    }
}

pub async fn get_media_info(
    url: String,
    proxy: Option<String>,
    activity: impl Fn(bool, String),
) -> Result<(MediaSource, Value), String> {
    let source = MediaSource {
        url,
        referer: None,
        user_agent: None,
        title: None,
        proxy,
    };
    let original_error = match inspect_source(&source, &activity).await {
        Ok(media) => return Ok((source, media)),
        Err(error) => error,
    };

    activity(
        false,
        "Looking for HLS playlists in the page source…".into(),
    );
    let Ok((page_url, candidates)) = page_playlists(&source).await else {
        return Err(original_error);
    };
    for candidate in candidates {
        let playlist = MediaSource {
            url: candidate.into(),
            referer: Some(page_url.clone().into()),
            user_agent: None,
            title: None,
            proxy: source.proxy.clone(),
        };
        if let Ok(Ok(media)) = tokio::time::timeout(
            Duration::from_secs(10),
            inspect_source(&playlist, &activity),
        )
        .await
        {
            activity(false, "Found an HLS playlist in the page source.".into());
            return Ok((playlist, media));
        }
    }
    Err(original_error)
}

async fn page_playlists(source: &MediaSource) -> Result<(Url, Vec<Url>), reqwest::Error> {
    let mut client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .user_agent("Mozilla/5.0");
    if let Some(proxy) = &source.proxy {
        client = client.proxy(reqwest::Proxy::all(proxy)?);
    }
    let response = client
        .build()?
        .get(&source.url)
        .send()
        .await?
        .error_for_status()?;
    let mut page_url = response.url().clone();
    page_url.set_fragment(None);
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while body.len() < 2 * 1024 * 1024 {
        let Some(chunk) = stream.next().await else {
            break;
        };
        let chunk = chunk?;
        let remaining = 2 * 1024 * 1024 - body.len();
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
    }
    let candidates = extract_playlists(&page_url, &String::from_utf8_lossy(&body));
    Ok((page_url, candidates))
}

fn extract_playlists(page_url: &Url, body: &str) -> Vec<Url> {
    static PLAYLIST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?i)((?:https?://|//)?[a-z0-9_%~!$&*+@./=:\[\]-]+\.m3u8(?:\?[^\s"'<>#`\\]*)?)(?:[\s"'<>#`\\,;)]|$)"#)
            .expect("valid playlist URL pattern")
    });
    let body = body
        .replace(r"\/", "/")
        .replace(r"\u0026", "&")
        .replace("&amp;", "&")
        .replace("&#38;", "&")
        .replace("&#x26;", "&");
    let mut seen = HashSet::new();
    PLAYLIST
        .captures_iter(&body)
        .filter_map(|captures| page_url.join(&captures[1]).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https") && url != page_url)
        .filter(|url| seen.insert(url.clone()))
        .take(8)
        .collect()
}

async fn inspect_source(
    source: &MediaSource,
    activity: &impl Fn(bool, String),
) -> Result<Value, String> {
    let bin_dir = get_binaries_dir()?;
    let ytdlp_name = if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    let ytdlp_path = bin_manager::ytdlp_path(&bin_dir, ytdlp_name);

    let mut cmd = Command::new(ytdlp_path);
    cmd.kill_on_drop(true).args([
        "--ignore-config",
        "--encoding",
        "utf-8",
        "--dump-single-json",
        "--no-playlist",
    ]);
    if let Some(referer) = &source.referer {
        cmd.args(["--referer", referer]);
    }
    if let Some(user_agent) = &source.user_agent {
        cmd.args(["--user-agent", user_agent]);
    }
    if let Some(proxy) = &source.proxy {
        cmd.args(["--proxy", proxy]);
    }
    cmd.args(["--", &source.url]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let output = cmd.output().await.map_err(|e| e.to_string())?;
    let stderr = String::from_utf8_lossy(&output.stderr);

    if !output.status.success() {
        return Err(stderr.into_owned());
    }
    for line in stderr.lines().filter(|line| !line.trim().is_empty()) {
        activity(true, format!("[yt-dlp] {line}"));
    }

    let stdout_str = String::from_utf8_lossy(&output.stdout);
    let json_data: Value = serde_json::from_str(&stdout_str).map_err(|e| e.to_string())?;

    Ok(json_data)
}

fn output_stem(title: Option<&str>) -> String {
    let Some(title) = title else {
        return "%(title)s".into();
    };
    let mut stem = String::new();
    for character in title.chars() {
        if stem.len() + character.len_utf8() > 200 {
            break;
        }
        let safe = match character {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other if other.is_control() => ' ',
            other => other,
        };
        stem.push(safe);
    }
    let stem = stem.trim_matches([' ', '.']);
    if stem.is_empty() {
        return "%(title)s".into();
    }
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let stem = stem.replace('%', "%%");
    if matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            device.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        })
    {
        format!("_{stem}")
    } else {
        stem
    }
}

pub async fn start_download(
    progress: impl Fn(DownloadProgressPayload) + Send + Sync + 'static,
    activity: impl Fn(bool, String) + Clone + Send + Sync + 'static,
    id: String,
    source: MediaSource,
    format_id: String,
    output_dir: String,
    container: String,
    has_hls_formats: bool,
    batch: bool,
    state: &DownloadManager,
) -> Result<(), String> {
    let bin_dir = get_binaries_dir()?;
    let ytdlp_name = if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };
    let ytdlp_path = bin_manager::ytdlp_path(&bin_dir, ytdlp_name);

    let safe_dir = output_path(&output_dir)?;

    let target_container =
        if container.trim().is_empty() || container.contains('/') || container.contains('\\') {
            "mp4".to_string()
        } else {
            container.trim().to_lowercase()
        };

    // 2. Resolve FFmpeg
    let ffmpeg_name = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    let local_ffmpeg = bin_dir.join(ffmpeg_name);

    let (format_and_audio, sub_spec) = if let Some((base, sub_part)) = format_id.split_once("|sub:")
    {
        (base, Some(sub_part))
    } else {
        (format_id.as_str(), None)
    };

    let (clean_format_id, audio_quality) =
        if let Some((fmt, qual)) = format_and_audio.split_once(':') {
            (fmt.to_string(), Some(qual.to_string()))
        } else {
            (format_and_audio.to_string(), None)
        };

    let format_val = clean_format_id.trim();
    let selected_format = if format_val.is_empty() || format_val == "best" {
        "bestvideo+bestaudio/best".to_string()
    } else {
        clean_format_id
    };

    let audio_formats = ["mp3", "m4a", "flac", "wav", "aac", "opus"];
    let is_audio_only = audio_formats.contains(&target_container.as_str());
    let mut output_stem = output_stem(source.title.as_deref());
    if batch {
        output_stem.push_str(&format!(" [{id}]"));
    }

    let mut args = vec![
        "--ignore-config".into(),
        "--encoding".into(),
        "utf-8".into(),
        "-P".into(),
        std::path::absolute(&safe_dir)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned(),
        "-f".into(),
        selected_format,
        "-o".to_string(),
        format!("{output_stem}.%(ext)s"),
    ];

    if let Some(sub_str) = sub_spec {
        let (sub_mode, sub_lang) = sub_str.split_once(':').unwrap_or((sub_str, "en"));
        args.push("--write-subs".to_string());
        args.push("--write-auto-subs".to_string());
        args.push("--sub-langs".to_string());
        args.push(sub_lang.to_string());
        args.push("--convert-subs".to_string());
        args.push(
            if sub_mode == "embed" && target_container == "webm" {
                "vtt"
            } else {
                "srt"
            }
            .to_string(),
        );

        if sub_mode == "embed" {
            args.extend([
                "--embed-subs".into(),
                "--compat-options".into(),
                "no-keep-subs".into(),
                "-o".into(),
                format!("subtitle:{output_stem}.meowload-{id}.%(ext)s"),
            ]);
        }
    }

    // 3. Audio Extraction vs. Video Merging Flags
    if is_audio_only {
        args.push("-x".to_string()); // Extract audio track
        args.push("--audio-format".to_string());
        args.push(target_container);
        if let Some(qual) = audio_quality {
            args.push("--audio-quality".to_string());
            args.push(qual);
        }
    } else {
        args.push("--merge-output-format".to_string());
        if target_container == "webm" {
            args.extend(["webm/mkv".into(), "--recode-video".into()]);
        } else {
            args.extend([target_container.clone(), "--remux-video".into()]);
        }
        args.push(target_container);
    }

    args.extend([
        "--newline".into(),
        "--no-simulate".into(),
        "--print".into(),
        "after_move:MEOW_FILE:%(filepath)j".into(),
        "--progress".into(),
        "--progress-delta".into(),
        "0.25".into(),
        "--progress-template".into(),
        "download:MEOW_PROGRESS:%(info.format_id)j|%(progress)j".into(),
        "--progress-template".into(),
        "postprocess:MEOW_PROCESSING:%(progress.status)s".into(),
    ]);
    if local_ffmpeg.exists() {
        args.push("--ffmpeg-location".to_string());
        args.push(bin_dir.to_string_lossy().to_string());
    }

    args.push("--retries".to_string());
    args.push("10".to_string());
    args.push("--fragment-retries".to_string());
    args.push("10".to_string());
    if has_hls_formats {
        args.push("--abort-on-unavailable-fragments".into());
    }

    args.push("--no-playlist".into());
    if let Some(referer) = source.referer {
        args.extend(["--referer".into(), referer]);
    }
    if let Some(user_agent) = source.user_agent {
        args.extend(["--user-agent".into(), user_agent]);
    }
    if let Some(proxy) = source.proxy {
        args.extend(["--proxy".into(), proxy]);
    }
    args.push("--".into());
    args.push(source.url);

    let mut cmd = Command::new(&ytdlp_path);
    cmd.kill_on_drop(true)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let stdout = child.stdout.take().ok_or("Failed to capture stdout")?;
    let stderr = child.stderr.take();

    {
        let mut processes = state.processes.lock().await;
        processes.insert(id.clone(), child);
    }
    progress(DownloadProgressPayload {
        id: id.clone(),
        percentage: None,
        downloaded_bytes: None,
        total_bytes: None,
        total_is_estimate: false,
        speed: None,
        eta: None,
        phase: "Starting…".into(),
        status: "downloading".into(),
        error: None,
        file_path: None,
    });

    let download_id = id.clone();
    let processes_ref = state.processes.clone();

    tokio::spawn(async move {
        let stderr_activity = activity.clone();
        let drain_errors = tokio::spawn(async move {
            let mut last_error = None;
            if let Some(stderr) = stderr {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    if !line.trim().is_empty() {
                        stderr_activity(true, format!("[yt-dlp] {line}"));
                    }
                    if line.starts_with("ERROR:") {
                        last_error = Some(line);
                    }
                }
            }
            last_error
        });

        let mut reader = BufReader::new(stdout).lines();
        let mut file_path = None;

        while let Ok(Some(line)) = reader.next_line().await {
            let line_str = line.trim();

            if let Some(data) = line_str.strip_prefix("MEOW_PROGRESS:") {
                if let Some(update) = parse_progress(&download_id, data) {
                    progress(update);
                }
            } else if let Some(path) = line_str.strip_prefix("MEOW_FILE:") {
                file_path = serde_json::from_str::<std::path::PathBuf>(path).ok();
            } else if line_str == "MEOW_PROCESSING:started" {
                activity(false, "[yt-dlp] Processing media…".into());
                progress(DownloadProgressPayload {
                    id: download_id.clone(),
                    percentage: None,
                    downloaded_bytes: None,
                    total_bytes: None,
                    total_is_estimate: false,
                    speed: None,
                    eta: None,
                    phase: "Processing media…".into(),
                    status: "downloading".into(),
                    error: None,
                    file_path: None,
                });
            } else if !line_str.is_empty() {
                activity(false, format!("[yt-dlp] {line_str}"));
            }
        }

        let error = drain_errors.await.ok().flatten();
        let Some(mut child) = processes_ref.lock().await.remove(&download_id) else {
            return;
        };
        let success = child.wait().await.is_ok_and(|status| status.success());
        progress(DownloadProgressPayload {
            id: download_id,
            percentage: success.then_some(100.0),
            downloaded_bytes: None,
            total_bytes: None,
            total_is_estimate: false,
            speed: None,
            eta: None,
            phase: String::new(),
            status: if success { "finished" } else { "error" }.into(),
            error,
            file_path: if success { file_path } else { None },
        });
    });

    Ok(())
}

fn parse_progress(id: &str, data: &str) -> Option<DownloadProgressPayload> {
    let (format, stats) = data.split_once('|')?;
    let stats: Value = serde_json::from_str(stats).ok()?;
    let number = |key: &str| {
        stats[key]
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.)
    };
    let finished = stats["status"] == "finished";
    let exact_total = number("total_bytes").filter(|total| *total > 0.);
    let downloaded = number("downloaded_bytes").or(exact_total.filter(|_| finished));
    let estimate = number("total_bytes_estimate")
        .filter(|total| *total > 0. && downloaded.is_none_or(|bytes| bytes < *total));
    let total = exact_total.or(estimate);
    let speed = number("speed").filter(|speed| *speed > 0. && !finished);
    let eta = number("eta").or_else(|| {
        let remaining = (total? - downloaded?).max(0.);
        Some(remaining / speed?)
    });
    let percentage = downloaded
        .zip(total)
        .map(|(downloaded, total)| (100. * downloaded / total).clamp(0., 100.) as f32)
        .or_else(|| {
            let fragments = number("fragment_count").filter(|count| *count > 0.)?;
            Some((100. * number("fragment_index")? / fragments).clamp(0., 100.) as f32)
        });
    let phase = serde_json::from_str::<String>(format).ok().map_or_else(
        || "Downloading".into(),
        |format| format!("Downloading stream {format}"),
    );
    Some(DownloadProgressPayload {
        id: id.into(),
        percentage: if finished { Some(100.) } else { percentage },
        downloaded_bytes: downloaded,
        total_bytes: total,
        total_is_estimate: exact_total.is_none() && estimate.is_some(),
        speed,
        eta: eta
            .filter(|seconds| !finished && seconds.is_finite())
            .map(|seconds| seconds.ceil() as u64),
        phase,
        status: "downloading".into(),
        error: None,
        file_path: None,
    })
}

pub async fn cancel_download(id: String, state: &DownloadManager) -> Result<bool, String> {
    let mut processes = state.processes.lock().await;

    if let Some(mut child) = processes.remove(&id) {
        let _ = child.kill().await;
        Ok(true)
    } else {
        Err("No active download found with that ID".into())
    }
}

pub fn download_path(path: &str) -> Result<std::path::PathBuf, String> {
    if path.trim().is_empty() {
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
            .ok_or_else(|| "Could not locate the Downloads directory".into())
    } else {
        Ok(std::path::PathBuf::from(path.trim()))
    }
}

fn output_path(path: &str) -> Result<std::path::PathBuf, String> {
    let path = download_path(path)?;
    std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

#[cfg(windows)]
pub fn available_disk_space(path: &str) -> Option<u64> {
    use std::{os::windows::ffi::OsStrExt, ptr::null_mut};

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }

    let path = std::path::absolute(download_path(path).ok()?).ok()?;
    let directory = path.ancestors().find(|parent| parent.is_dir())?;
    let path: Vec<_> = directory.as_os_str().encode_wide().chain([0]).collect();
    let mut bytes = 0;
    // The directory string is NUL-terminated and the optional output pointers are null.
    let success = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut bytes, null_mut(), null_mut()) };
    (success != 0).then_some(bytes)
}

pub fn open_file_location(path: &str) -> Result<(), String> {
    open::that_detached(output_path(path)?).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::{extract_playlists, output_stem, parse_progress};

    #[test]
    fn browser_titles_are_literal_safe_output_templates() {
        assert_eq!(output_stem(None), "%(title)s");
        assert_eq!(
            output_stem(Some("100% Fun: Episode 7")),
            "100%% Fun_ Episode 7"
        );
        assert_eq!(output_stem(Some("../AUX\\file")), "_AUX_file");
        assert_eq!(output_stem(Some("CON.extra")), "_CON.extra");
    }
    use reqwest::Url;

    #[test]
    fn finds_static_playlists_and_preserves_query_parameters() {
        let page = Url::parse("https://example.com/watch/episode").unwrap();
        let html = r#"
            <video src="../media/main.M3U8?token=abc&amp;expires=123"></video>
            <a href="//cdn.example.net:8443/live.m3u8">Playlist</a>
            <script type="application/json">
                {"url":"https:\/\/cdn.example.net\/vod.m3u8?x=1\u0026y=2"}
            </script>
            <a href="/media/main.M3U8?token=abc&#38;expires=123">Duplicate</a>
            <a href="fake.m3u8.js">Script</a>
        "#;

        let urls: Vec<_> = extract_playlists(&page, html)
            .into_iter()
            .map(|url| url.to_string())
            .collect();
        assert_eq!(
            urls,
            [
                "https://example.com/media/main.M3U8?token=abc&expires=123",
                "https://cdn.example.net:8443/live.m3u8",
                "https://cdn.example.net/vod.m3u8?x=1&y=2",
            ]
        );
    }

    #[test]
    fn parses_estimated_stream_progress() {
        let update = parse_progress(
            "download",
            r#""137"|{"downloaded_bytes":500,"total_bytes":null,"total_bytes_estimate":1000,"speed":1280.5,"eta":1.2}"#,
        ).unwrap();
        assert_eq!(update.percentage, Some(50.));
        assert_eq!(update.speed, Some(1280.5));
        assert_eq!(update.eta, Some(2));
        assert_eq!(update.phase, "Downloading stream 137");
    }

    #[test]
    fn handles_unknown_totals_and_discards_stale_estimates() {
        let unknown = parse_progress("download", r#"null|{"downloaded_bytes":500}"#).unwrap();
        assert_eq!(unknown.percentage, None);
        assert_eq!(unknown.speed, None);
        assert_eq!(unknown.eta, None);
        let over = parse_progress(
            "download",
            r#""audio"|{"downloaded_bytes":1200,"total_bytes_estimate":1000}"#,
        )
        .unwrap();
        assert_eq!(over.percentage, None);
        assert_eq!(over.downloaded_bytes, Some(1200.));
    }

    #[test]
    fn uses_fragment_progress_and_derives_missing_eta() {
        let fragment = parse_progress(
            "download",
            r#"null|{"fragment_index":2,"fragment_count":8}"#,
        )
        .unwrap();
        assert_eq!(fragment.percentage, Some(25.));
        let transfer = parse_progress(
            "download",
            r#"null|{"downloaded_bytes":256,"total_bytes":1024,"speed":256}"#,
        )
        .unwrap();
        assert_eq!(transfer.eta, Some(3));
        let finished = parse_progress(
            "download",
            r#"null|{"status":"finished","total_bytes":1024,"speed":256,"eta":3}"#,
        )
        .unwrap();
        assert_eq!(finished.downloaded_bytes, Some(1024.));
        assert_eq!(finished.speed, None);
        assert_eq!(finished.eta, None);
    }
}
