# rbrowser (Focus Browser)

A minimal, fullscreen, distraction-free web browser written in Rust. It has no tabs, toolbar, or bookmarks: just the page, and an address overlay when you press `Ctrl+G`.

## Features

- **Fullscreen by default**, with `F11` to toggle
- **Address overlay** (`Ctrl+G`) that accepts a URL or a search query; searches go to DuckDuckGo
- **Start page** with a clock and shortcut hints
- **Site blocklist** covering each listed domain and its subdomains, including links, redirects, and iframes
- **External links** such as `mailto:`, `tel:`, `magnet:`, and app links open in the OS default application
- **Single view**: `target="_blank"` links and `window.open` load in the same window
- **Zoom** from 30% to 300%
- **Mouse side buttons** for back and forward
- **URL argument** to open a page directly from the command line

## Tech stack

| Component | Used for |
|-----------|----------|
| [Rust](https://www.rust-lang.org/) (edition 2024) | Application language |
| [tao](https://crates.io/crates/tao) | Window creation and event loop |
| [wry](https://crates.io/crates/wry) | Webview, using the system web engine (WebKitGTK on Linux) |
| [gtk](https://crates.io/crates/gtk) 0.18 | GTK 3 integration (Linux only) |
| [url](https://crates.io/crates/url) | URL parsing and query encoding |
| [open](https://crates.io/crates/open) | Handing external links to the OS |
| HTML, CSS, JavaScript | Start page and address overlay, embedded in the binary |

## Build and run

You need Rust 1.85 or later. On Linux, you also need the GTK 3 and WebKitGTK 4.1 development packages, plus GStreamer plugins for video and audio:

```sh
# Arch / CachyOS
sudo pacman -S --needed base-devel gtk3 webkit2gtk-4.1 gst-plugins-good gst-libav

# Debian / Ubuntu
sudo apt install build-essential pkg-config libgtk-3-dev libwebkit2gtk-4.1-dev gstreamer1.0-plugins-good gstreamer1.0-libav
```

```sh
cargo run --release                  # open the start page
cargo run --release -- github.com    # open a URL
cargo test                           # run the tests
```

The release binary is written to `target/release/rbrowser`.

## Keyboard shortcuts

| Shortcut | Action |
|----------|--------|
| `Ctrl+G` | Open or close the address overlay |
| `Esc` | Close the address overlay |
| `Alt+←` / `Alt+→` | Back / forward |
| `Ctrl+R` or `F5` | Reload |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset |
| `F11` | Toggle fullscreen |
| `Ctrl+Q` | Quit |

## Blocking sites

List domains, one per line, in `~/.config/rbrowser/blocklist.txt` (or `$XDG_CONFIG_HOME/rbrowser/blocklist.txt`):

```text
# Lines starting with # are comments
youtube.com
x.com
```

Restart the browser to apply changes.

## Known limitations

- Login flows that depend on a popup window (`window.opener`), including some OAuth logins, do not work because new windows open in the same view.
- On Linux, video and audio need the GStreamer "good" plugins. If they are missing, media is turned off at startup and a message is printed to the terminal.
- On Linux, NVIDIA explicit sync is disabled by default to avoid Wayland "Error 71" crashes. Set `__NV_DISABLE_EXPLICIT_SYNC=0` to override this. Avoid `WEBKIT_DISABLE_DMABUF_RENDERER=1`: it makes YouTube crash with WebKitGTK 2.54.
