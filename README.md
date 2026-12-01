# MeowLoad

MeowLoad is a native desktop media downloader built in Rust with GPUI and powered by yt-dlp and FFmpeg.

## Run from source

Install stable Rust for Windows and Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK.

```sh
cargo run --locked
```

On first launch, MeowLoad downloads yt-dlp and FFmpeg as needed. Paste a media URL and select **Inspect**. Choose the format, quality, and subtitle options, then select **Download**. The default destination is your Downloads folder.

You can also paste a direct HTTP or HTTPS link to an HLS (`.m3u8`) playlist. If the playlist offers multiple resolutions, choose one under **Quality** after inspection. Select **MP4** to save the video as a single file.

When you paste a website URL, **Inspect** also looks for M3U8 URLs in the page source if the normal extractor fails. If the URL only appears after scripts run in a browser, paste the direct playlist URL.

To route inspection and downloads through Cloudflare, open WARP and enable **Local proxy** under **Preferences → Advanced → Configure Proxy**. Connect WARP in Local proxy mode, then enter the configured port in MeowLoad’s **Cloudflare WARP proxy port** field before selecting **Inspect**. Leave the field blank to use your normal network. If WARP is already connected in **Traffic and DNS** mode, MeowLoad uses the system’s WARP connection with the field blank. [Cloudflare WARP modes](https://developers.cloudflare.com/warp-client/warp-modes/)

MeowLoad reuses tools from the previous app's data directory. The GPUI app stores its own download history in `Meowload/history.json` under `%APPDATA%`. To migrate history from the old Tauri app, save the JSON array from its webview local storage key `meowload_download_history` as a JSON file. Select **Import history** in the GPUI window and choose that file. Repeat imports skip existing download IDs.

## Build

```sh
cargo build --release --locked
```

The Windows build workflow uploads `target/release/meowload.exe`.
