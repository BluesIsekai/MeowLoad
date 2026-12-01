# MeowLoad

MeowLoad is a native desktop media downloader built in Rust with GPUI and powered by yt-dlp and FFmpeg.

## Run from source

Install stable Rust for Windows and Visual Studio Build Tools with **Desktop development with C++** and a Windows SDK.

```sh
cargo run --locked
```

On first launch, MeowLoad downloads yt-dlp and FFmpeg as needed. Paste a media URL and select **Inspect**. Choose the format, quality, and subtitle options, then select **Download**. Set a default destination under **Settings → Default save folder**, or leave it blank to use the system Downloads folder. The **Save to** field can override the default.

You can also paste a direct HTTP or HTTPS link to an HLS (`.m3u8`) playlist. If the playlist offers multiple resolutions, choose one under **Quality** after inspection. Select **MP4** to save the video as a single file.

When you paste a website URL, **Inspect** also looks for M3U8 URLs in the page source if the normal extractor fails.

For a JavaScript video player, select **Inspect in browser**, then press **Play** in the window that opens. MeowLoad keeps the inspection tab and closes additional tabs and pop-ups. It detects HLS, DASH, MP4, WebM, and QuickTime responses and checks them with yt-dlp. The browser closes after capture. Streams that need session cookies or DRM may still fail.

On Windows, the first browser inspection downloads a private Python runtime and [Camoufox with uBlock Origin](https://camoufox.com/python/installation/) into MeowLoad’s local app data. The browser download is about 1.3 GB. Later inspections reuse the downloaded browser.

On macOS and Linux, browser inspection uses [Playwright for Python](https://playwright.dev/python/docs/intro) with installed Chrome, Edge, or Playwright Chromium.

When browser inspection finds multiple playable streams, choose one in the **Stream** menu before downloading. Use **Batch downloads** for a list of URLs, one per line. Batch uses regular inspection, best available quality, MP4, and the default save folder. Set the number of simultaneous downloads in **Settings**.

New history entries record the finished file for **Open file** and retain the original download options for **Retry**. Browser retries open the source page again so you can capture a fresh stream.

To route inspection and downloads through Cloudflare, open WARP and enable **Local proxy** under **Preferences → Advanced → Configure Proxy**. Connect WARP in Local proxy mode, then save the configured port under **Settings → Cloudflare WARP proxy port** in MeowLoad. Leave the field blank to use the system connection, including WARP’s **Traffic and DNS** mode. [Cloudflare WARP modes](https://developers.cloudflare.com/warp-client/warp-modes/)

MeowLoad reuses tools from the previous app's data directory. The GPUI app stores its own download history in `Meowload/history.json` under `%APPDATA%`. To migrate history from the old Tauri app, save the JSON array from its webview local storage key `meowload_download_history` as a JSON file. Select **Import history** in **Settings** and choose that file. Repeat imports skip existing download IDs.

## Build

```sh
cargo build --release --locked
```

The Windows build workflow uploads `target/release/meowload.exe`.
