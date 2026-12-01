"""Find media responses in an isolated browser window."""

import json
import re
import sys
import time
from contextlib import ExitStack, redirect_stdout
from urllib.parse import unquote, urlsplit

try:
    from playwright.sync_api import Error, TimeoutError, sync_playwright
except ImportError:
    sys.exit("Browser inspection requires Playwright for Python. See the MeowLoad README.")


EPISODE = re.compile(r"\b(?:episode|ep)[\s._-]*#?\s*(\d{1,5}(?:\.\d+)?)(?!\d)", re.I)


def page_video_title(page):
    metadata = page.evaluate("""() => {
        const items = [];
        for (const script of document.querySelectorAll('script[type="application/ld+json"]')) {
            try { items.push(...[JSON.parse(script.textContent)].flat()); } catch {}
        }
        const nodes = items.flatMap(item => [item, ...(item?.['@graph'] || [])]);
        const episode = nodes.find(item => [item?.['@type']].flat().includes('TVEpisode'));
        const video = nodes.find(item => [item?.['@type']].flat().includes('VideoObject'));
        return {
            names: [episode?.partOfSeries?.name, episode?.name, navigator.mediaSession?.metadata?.title,
                    video?.name, document.querySelector('h1')?.textContent,
                    document.querySelector('meta[property="og:title"]')?.content, document.title],
            episode: episode?.episodeNumber ?? null
        };
    }""")
    names = [" ".join(name.split()) for name in metadata["names"] if isinstance(name, str)]
    names = [name for name in names if name]
    if not names:
        return None
    title = next((name for name in names if not EPISODE.fullmatch(name)), names[0])
    if EPISODE.search(title):
        return title
    number = str(metadata["episode"])
    if not re.fullmatch(r"\d{1,5}(?:\.\d+)?", number):
        match = next((match for text in [*names, unquote(urlsplit(page.url).path)]
                      if (match := EPISODE.search(text))), None)
        number = match.group(1) if match else None
    return f"{title} - Episode {number}" if number else title


def open_inspection_page(browser):
    context = browser.new_context(accept_downloads=False)
    page = context.new_page()

    def close_extra_page(extra_page):
        try:
            extra_page.close()
        except Error:
            # The site or the browser may have already closed it.
            if not extra_page.is_closed() and not page.is_closed():
                raise

    context.on("page", close_extra_page)
    return page


def capture(url, proxy, engine):
    options = {"headless": False, "timeout": 8000}
    if proxy:
        options["proxy"] = {"server": proxy}

    with ExitStack() as stack:
        if engine == "camoufox":
            from camoufox.sync_api import Camoufox

            browser = stack.enter_context(Camoufox(**options))
        else:
            playwright = stack.enter_context(sync_playwright())
            for channel in ("msedge", "chrome", None):
                try:
                    browser = playwright.chromium.launch(
                        channel=channel, chromium_sandbox=True, **options
                    )
                    break
                except Error:
                    continue
            else:
                sys.exit("Could not launch Edge, Chrome, or Playwright Chromium.")

        try:
            page = open_inspection_page(browser)
            candidates = {}
            first_seen = None

            def observe(response):
                nonlocal first_seen
                target = urlsplit(response.url)
                if target.scheme not in ("http", "https") or not response.ok:
                    return
                content_type = response.headers.get("content-type", "").split(";")[0].strip().lower()
                path = target.path.lower()
                if path.endswith((".m3u8", ".mpd")) or content_type in (
                    "application/vnd.apple.mpegurl", "application/x-mpegurl",
                    "audio/mpegurl", "audio/x-mpegurl", "application/dash+xml",
                ):
                    priority = 0
                elif not path.endswith((".ts", ".m4s")) and (
                    content_type in ("video/mp4", "video/webm", "video/quicktime")
                    or (response.request.resource_type == "media"
                        and path.endswith((".mp4", ".webm", ".mov")))
                ):
                    priority = 1
                else:
                    return

                if response.url in candidates or len(candidates) >= 24:
                    return
                headers = response.request.headers
                candidates[response.url] = (priority, {
                    "url": response.url,
                    "referer": headers.get("referer"),
                    "user_agent": headers.get("user-agent"),
                })
                if first_seen is None:
                    first_seen = time.monotonic()

            page.on("response", observe)
            try:
                page.goto(url, wait_until="commit", timeout=20000)
            except TimeoutError:
                pass
            deadline = time.monotonic() + 75
            while not page.is_closed() and time.monotonic() < deadline:
                if first_seen is not None and time.monotonic() - first_seen >= 5:
                    break
                try:
                    page.wait_for_timeout(250)
                except Error:
                    if page.is_closed():
                        break
                    raise
            streams = [item for _, item in sorted(candidates.values(), key=lambda pair: pair[0])][:6]
            if streams and not page.is_closed():
                try:
                    title = page_video_title(page)
                except Error:
                    title = None
                for stream in streams:
                    stream["title"] = title
            return streams
        finally:
            if engine != "camoufox":
                browser.close()


if __name__ == "__main__":
    try:
        with redirect_stdout(sys.stderr):
            streams = capture(*sys.argv[1:])
        print(json.dumps(streams))
    except (Error, ImportError) as error:
        sys.exit(f"Browser inspection failed. {str(error).splitlines()[0]}")
