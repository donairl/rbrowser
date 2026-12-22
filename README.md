# rbrowser (Focus Browser)

A minimal, fullscreen, distraction-free web browser written in Rust. It has no tabs, toolbar, or bookmarks: just the page, and an address overlay when you press `Ctrl+G`.

## Features

- **Fullscreen by default**, with `F11` to toggle
- **Address overlay** (`Ctrl+G`) that accepts a URL or a search query; searches go to DuckDuckGo
- **Start page** with a clock and shortcut hints
- **Ad blocking** with EasyList and ABPindo, updated automatically (Linux and Windows)
- **Site blocklist** covering each listed domain and its subdomains, including links, redirects, and iframes
- **External links** such as `mailto:`, `tel:`, `magnet:`, and app links open in the OS default application
- **Single view**: `target="_blank"` links and `window.open` load in the same window
- **Zoom** from 30% to 300%
- **Mouse side buttons** for back and forward
- **Quit** from the right-click menu (Linux) or with `Ctrl+Q`
- **Crash screen** with one-key reload if a page process dies (Linux)
- **MCP server** (`--mcp`) so AI agents can control the browser
- **URL argument** to open a page directly from the command line

## Tech stack

| Component | Used for |
|-----------|----------|
| [Rust](https://www.rust-lang.org/) (edition 2024) | Application language |
| [tao](https://crates.io/crates/tao) | Window creation and event loop |
| [wry](https://crates.io/crates/wry) | Webview, using the system web engine (WebKitGTK on Linux, WebView2 on Windows) |
| [gtk](https://crates.io/crates/gtk) 0.18 | GTK 3 integration (Linux only) |
| [url](https://crates.io/crates/url) | URL parsing and query encoding |
| [open](https://crates.io/crates/open) | Handing external links to the OS |
| [adblock](https://crates.io/crates/adblock) | Parsing and applying ad filter lists |
| [ureq](https://crates.io/crates/ureq) | Downloading the filter lists |
| [serde_json](https://crates.io/crates/serde_json), [base64](https://crates.io/crates/base64) | MCP messages and screenshots |
| HTML, CSS, JavaScript | Start page and address overlay, embedded in the binary |

## Build and run

You need Rust 1.85 or later. On Linux, you also need the GTK 3, WebKitGTK 4.1 and OpenSSL development packages, plus GStreamer plugins for video and audio:

```sh
# Arch / CachyOS
sudo pacman -S --needed base-devel openssl gtk3 webkit2gtk-4.1 gst-plugins-good gst-libav

# Debian / Ubuntu
sudo apt install build-essential pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev gstreamer1.0-plugins-good gstreamer1.0-libav
```

```sh
cargo run --release                  # open the start page
cargo run --release -- github.com    # open a URL
cargo run --release -- --no-adblock  # turn off ad blocking
cargo run --release -- --mcp         # let an AI agent control the browser
cargo test                           # run the tests
```

The release binary is written to `target/release/rbrowser` (`target\release\rbrowser.exe` on Windows).

On Windows, you need the Visual Studio Build Tools with the "Desktop development with C++" workload, and the WebView2 Runtime (included in Windows 11). The `Windows` GitHub Actions workflow also builds `rbrowser.exe` and attaches it to each run as an artifact.

## Keyboard shortcuts

| Shortcut | Action |
|----------|--------|
| `Ctrl+G` | Open or close the address overlay |
| `Esc` | Close the address overlay |
| `Alt+←` / `Alt+→` | Back / forward |
| `Ctrl+R` or `F5` | Reload |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset |
| `F11` | Toggle fullscreen |
| `Ctrl+Q` | Quit (works even if the page has crashed) |

## Blocking sites

List domains, one per line, in `~/.config/rbrowser/blocklist.txt` (or `$XDG_CONFIG_HOME/rbrowser/blocklist.txt`), or in `%APPDATA%\rbrowser\blocklist.txt` on Windows:

```text
# Lines starting with # are comments
youtube.com
x.com
```

Restart the browser to apply changes.

## Ad blocking

Ad blocking is on by default on Linux and Windows. It blocks requests to ad servers and hides the ad elements left on the page, using two filter lists:

- [EasyList](https://easylist.to), for international sites
- [ABPindo](https://github.com/ABPindo/indonesianadblockrules), for Indonesian sites

At startup, lists older than 4 days are downloaded again in the background from `easylist.to` and `raw.githubusercontent.com`. If a download fails, the previous copy stays in use. On the very first run, ads are blocked once the lists are ready, which takes a few seconds; reload the page if you already see ads.

To allow ads on some sites, list their domains, one per line, in `adblock-allow.txt` in the same folder as `blocklist.txt` (see [Blocking sites](#blocking-sites)), then restart the browser:

```text
# Subdomains are included
example.com
```

To turn off ad blocking for one session, start the browser with `--no-adblock`.

The lists are cached in `~/.cache/rbrowser/adblock` (or `$XDG_CACHE_HOME/rbrowser/adblock`), or in `%LOCALAPPDATA%\rbrowser\adblock` on Windows. You can delete that folder at any time.

## MCP server

`rbrowser --mcp` lets an AI agent control the browser over stdin/stdout, using the [Model Context Protocol](https://modelcontextprotocol.io). For example, in Claude Code:

```sh
claude mcp add rbrowser -- /path/to/rbrowser --mcp
```

For clients configured with a JSON file:

```json
{
  "mcpServers": {
    "rbrowser": {
      "command": "/path/to/rbrowser",
      "args": ["--mcp"]
    }
  }
}
```

The agent gets its own browser window, which closes when the agent disconnects.

| Tool | Action |
|------|--------|
| `navigate` | Open a URL or search |
| `back`, `forward`, `reload` | Move through history or reload |
| `read_page` | Get the URL, title, text, and interactive elements with CSS selectors |
| `click` | Click an element |
| `type_text` | Fill in a field, and optionally submit the form |
| `evaluate` | Run JavaScript in the page |
| `screenshot` | Capture the visible page as PNG (Linux and Windows) |

The blocklist and ad blocking still apply; add `--no-adblock` after `--mcp` to turn off ad blocking. `file:` URLs and links to other apps (`mailto:` and so on) are blocked in this mode. The agent can do anything on a page that you could, including on sites you log in to in that window, so only connect agents you trust.

## Known limitations

- Ads that come from the same server as the content, such as YouTube video ads, are usually not blocked.
- The `evaluate` MCP tool does not wait for promises.
- Login flows that depend on a popup window (`window.opener`), including some OAuth logins, do not work because new windows open in the same view.
- On Linux, video and audio need the GStreamer "good" plugins. If they are missing, media is turned off at startup and a message is printed to the terminal.
- On Linux, NVIDIA explicit sync is disabled by default to avoid Wayland "Error 71" crashes. Set `__NV_DISABLE_EXPLICIT_SYNC=0` to override this. Avoid `WEBKIT_DISABLE_DMABUF_RENDERER=1`: it makes YouTube crash with WebKitGTK 2.54.
