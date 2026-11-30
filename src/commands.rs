use crate::bin_manager::{self, get_binaries_dir};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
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

pub async fn get_media_info(url: String, activity: impl Fn(bool, String)) -> Result<Value, String> {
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
        "--",
        &url,
    ]);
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

pub async fn start_download(
    progress: impl Fn(DownloadProgressPayload) + Send + Sync + 'static,
    activity: impl Fn(bool, String) + Clone + Send + Sync + 'static,
    id: String,
    url: String,
    format_id: String,
    output_dir: String,
    container: String,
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
        "%(title)s.%(ext)s".into(),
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
                format!("subtitle:%(title)s.meowload-{id}.%(ext)s"),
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

    args.push("--no-playlist".into());
    args.push("--".into());
    args.push(url);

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

        while let Ok(Some(line)) = reader.next_line().await {
            let line_str = line.trim();

            if let Some(data) = line_str.strip_prefix("MEOW_PROGRESS:") {
                if let Some(update) = parse_progress(&download_id, data) {
                    progress(update);
                }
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

fn output_path(path: &str) -> Result<std::path::PathBuf, String> {
    let path = if path.trim().is_empty() {
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
            .ok_or("Could not locate the Downloads directory")?
    } else {
        std::path::PathBuf::from(path.trim())
    };
    std::fs::create_dir_all(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

pub fn open_file_location(path: &str) -> Result<(), String> {
    open::that_detached(output_path(path)?).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::parse_progress;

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
