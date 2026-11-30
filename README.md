# MeowLoad

MeowLoad is a native desktop media downloader built in Rust with GPUI and powered by yt-dlp and FFmpeg.

## Run from source

Install stable Rust for Windows and Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK.

```sh
cargo run --locked
```

On first launch, MeowLoad downloads yt-dlp and FFmpeg as needed. Paste a media URL and select **Inspect**. Choose the format, quality, and subtitle options, then select **Download**. The default destination is your Downloads folder.

MeowLoad reuses tools from the previous app's data directory. The GPUI app stores its own download history in `Meowload/history.json` under `%APPDATA%`. To migrate history from the old Tauri app, save the JSON array from its webview local storage key `meowload_download_history` as a JSON file. Select **Import history** in the GPUI window and choose that file. Repeat imports skip existing download IDs.

## Build

```sh
cargo build --release --locked
```

The Windows build workflow uploads `target/release/meowload.exe`.
