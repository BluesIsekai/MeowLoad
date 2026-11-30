use futures_util::StreamExt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, serde::Serialize)]
pub struct DownloadProgress {
    pub binary_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
}

/// Resolves or creates the local `bin/` path inside application data directory
pub fn data_dir() -> Result<PathBuf, String> {
    dirs::data_dir()
        .map(|path| path.join("Meowload"))
        .ok_or_else(|| "Could not locate the application data directory".into())
}

pub fn get_binaries_dir() -> Result<PathBuf, String> {
    let dir = data_dir()?.join("bin");
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

/// Downloads a binary or file directly from a URL to the local binary folder
pub async fn download_file(
    progress: &(impl Fn(DownloadProgress) + Send + Sync),
    url: &str,
    target_filename: &str,
) -> Result<PathBuf, String> {
    let bin_dir = get_binaries_dir()?;
    let target_path = bin_dir.join(target_filename);

    if target_path.exists() {
        return Ok(target_path);
    }

    let client = reqwest::Client::new();
    let res = client
        .get(url)
        .header("User-Agent", "MeowLoad-Downloader")
        .send()
        .await
        .map_err(|e| e.to_string())?;

    save_download(progress, res, target_path).await
}

pub fn ytdlp_path(bin_dir: &Path, original_name: &str) -> PathBuf {
    let suffix = if original_name.ends_with(".exe") {
        ".exe"
    } else {
        ""
    };
    fs::read_dir(bin_dir)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            let name = entry.file_name();
            name.to_str()
                .and_then(|name| name.strip_prefix("yt-dlp-"))
                .and_then(|name| name.strip_suffix(suffix))
                .is_some_and(|version| {
                    chrono::NaiveDate::parse_from_str(version, "%Y.%m.%d").is_ok()
                })
                && entry.file_type().is_ok_and(|kind| kind.is_file())
        })
        .max_by_key(|entry| entry.file_name())
        .map_or_else(|| bin_dir.join(original_name), |entry| entry.path())
}

pub async fn update_ytdlp(
    progress: &(impl Fn(DownloadProgress) + Send + Sync),
    bin_dir: &Path,
    filename: &str,
    installed_version: &str,
) -> Result<(), String> {
    let client = reqwest::Client::builder()
        .user_agent("MeowLoad-Downloader")
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|error| error.to_string())?;
    let metadata = client
        .get("https://api.github.com/repos/yt-dlp/yt-dlp/releases/latest")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.to_string())?
        .text()
        .await
        .map_err(|error| error.to_string())?;
    let release: serde_json::Value =
        serde_json::from_str(&metadata).map_err(|error| error.to_string())?;
    let version = release["tag_name"]
        .as_str()
        .filter(|version| {
            !version.is_empty()
                && version
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || byte == b'.')
        })
        .ok_or("Invalid yt-dlp release version")?;
    if version <= installed_version {
        return Ok(());
    }
    let suffix = if filename.ends_with(".exe") {
        ".exe"
    } else {
        ""
    };
    let target = bin_dir.join(format!("yt-dlp-{version}{suffix}"));
    let response = client
        .get(format!(
            "https://github.com/yt-dlp/yt-dlp/releases/download/{version}/{filename}"
        ))
        .send()
        .await
        .map_err(|error| error.to_string())?;
    save_download(progress, response, target).await?;
    Ok(())
}

async fn save_download(
    progress: &(impl Fn(DownloadProgress) + Send + Sync),
    response: reqwest::Response,
    target_path: PathBuf,
) -> Result<PathBuf, String> {
    let res = response.error_for_status().map_err(|e| e.to_string())?;
    let parent = target_path.parent().ok_or("Missing binary directory")?;
    let target_filename = target_path
        .file_name()
        .ok_or("Missing binary name")?
        .to_string_lossy();
    let total_size = res.content_length().unwrap_or(0);

    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    let mut downloaded: u64 = 0;
    let mut stream = res.bytes_stream();

    while let Some(item) = stream.next().await {
        let chunk = item.map_err(|e| e.to_string())?;
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;

        progress(DownloadProgress {
            binary_name: target_filename.to_string(),
            downloaded_bytes: downloaded,
            total_bytes: total_size,
        });
    }

    // Grant execution permissions on Unix/Linux/macOS platforms
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = file
            .as_file()
            .metadata()
            .map_err(|e| e.to_string())?
            .permissions();
        perms.set_mode(0o755);
        file.as_file()
            .set_permissions(perms)
            .map_err(|e| e.to_string())?;
    }

    file.persist(&target_path).map_err(|e| e.to_string())?;
    Ok(target_path)
}

/// Unzips ffmpeg.exe and ffprobe.exe from a .zip archive (Windows)
pub fn extract_ffmpeg_zip(archive_path: &Path, target_dir: &Path) -> Result<(), String> {
    let zip_file = File::open(archive_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(zip_file).map_err(|e| e.to_string())?;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let outpath = match entry.enclosed_name() {
            Some(path) => path.to_owned(),
            None => continue,
        };

        if let Some(filename) = outpath.file_name() {
            let filename_str = filename.to_string_lossy();
            if filename_str == "ffmpeg.exe" || filename_str == "ffprobe.exe" {
                let dest_path = target_dir.join(filename);
                let mut outfile = File::create(&dest_path).map_err(|e| e.to_string())?;
                io::copy(&mut entry, &mut outfile).map_err(|e| e.to_string())?;
            }
        }
    }

    let _ = fs::remove_file(archive_path);
    Ok(())
}

/// Extracts ffmpeg binary from a .tar.xz archive (Linux)
pub fn extract_ffmpeg_tar_xz(archive_path: &Path, target_dir: &Path) -> Result<(), String> {
    let tar_file = File::open(archive_path).map_err(|e| e.to_string())?;
    let xz_decoder = xz2::read::XzDecoder::new(tar_file);
    let mut archive = tar::Archive::new(xz_decoder);

    if let Ok(entries) = archive.entries() {
        for entry in entries.flatten() {
            if let Ok(path) = entry.path() {
                if let Some(filename) = path.file_name() {
                    let name_str = filename.to_string_lossy();
                    if name_str == "ffmpeg" || name_str == "ffprobe" {
                        let dest_path = target_dir.join(filename);
                        let mut outfile = File::create(&dest_path).map_err(|e| e.to_string())?;
                        let mut entry_file = entry;
                        io::copy(&mut entry_file, &mut outfile).map_err(|e| e.to_string())?;

                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            if let Ok(meta) = fs::metadata(&dest_path) {
                                let mut perms = meta.permissions();
                                perms.set_mode(0o755);
                                let _ = fs::set_permissions(&dest_path, perms);
                            }
                        }
                    }
                }
            }
        }
    }

    let _ = fs::remove_file(archive_path);
    Ok(())
}
