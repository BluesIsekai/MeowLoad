use futures_util::StreamExt;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io::Write,
    path::PathBuf,
};

pub fn path(url: &str) -> Option<PathBuf> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return None;
    }
    let mut hash = DefaultHasher::new();
    url.hash(&mut hash);
    Some(
        dirs::cache_dir()?
            .join("Meowload")
            .join("thumbnails")
            .join(format!("{:016x}", hash.finish())),
    )
}

pub async fn cache(url: &str) -> Option<()> {
    let path = path(url)?;
    if path.is_file() {
        return Some(());
    }
    let parent = path.parent()?;
    std::fs::create_dir_all(parent).ok()?;
    let mut file = tempfile::NamedTempFile::new_in(parent).ok()?;
    let mut stream = reqwest::get(url)
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .bytes_stream();
    let mut size = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.ok()?;
        size += chunk.len();
        if size > 8 * 1024 * 1024 {
            return None;
        }
        file.write_all(&chunk).ok()?;
    }
    file.persist_noclobber(path).ok()?;
    Some(())
}
