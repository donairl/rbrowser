// No console window next to the browser in Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod adblock;
mod mcp;
mod screenshot;
mod ui;
mod url;

use std::{error::Error, sync::Arc};
use tao::{
    event::{ElementState, Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    keyboard::{KeyCode, ModifiersState},
    window::{Fullscreen, WindowBuilder},
};
use wry::{http, NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder};

#[cfg(target_os = "linux")]
use gtk::prelude::*;
#[cfg(target_os = "linux")]
use tao::platform::unix::WindowExtUnix;
#[cfg(target_os = "linux")]
use wry::{WebViewBuilderExtUnix, WebViewExtUnix};

#[cfg(not(windows))]
const START_URL: &str = "focus://localhost/index.html";
/// WebView2 can't navigate to custom schemes; wry serves them from this host instead
/// and only rewrites `with_url`, not the `load_url` used here.
#[cfg(windows)]
const START_URL: &str = "http://focus.localhost/index.html";

#[derive(Debug, Clone)]
pub enum UserEvent {
    Navigate(String),
    Zoom(String),
    Reload,
    ToggleFullscreen,
    Close,
    Mcp(mcp::Command, mcp::Reply),
    #[cfg(any(target_os = "linux", windows))]
    Adblock(adblock::platform::Message),
    /// Opens the page from the command line, once ad blocking had a chance to start.
    LoadStartUrl,
    #[cfg(windows)]
    PageStarted(String),
    #[cfg(windows)]
    Cosmetic(String),
}

/// Opens a URL the webview can't load with the OS default handler (xdg-open on Linux).
fn open_external(url: &str) {
    if let Err(e) = open::that_detached(url) {
        eprintln!("Failed to open {} externally: {:?}", url, e);
    }
}

/// Runs a command from the MCP thread. Scripts and screenshots reply when they complete.
fn run_mcp_command(webview: &WebView, command: mcp::Command, reply: mcp::Reply) {
    let step = |possible: wry::Result<bool>, go: &dyn Fn() -> wry::Result<()>| match possible {
        Ok(false) => Err("No page in that direction".to_string()),
        Ok(true) => go().map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    let result = match command {
        mcp::Command::Load(url) => webview.load_url(&url).map_err(|e| e.to_string()),
        mcp::Command::Back => step(webview.can_go_back(), &|| webview.go_back()),
        mcp::Command::Forward => step(webview.can_go_forward(), &|| webview.go_forward()),
        mcp::Command::Reload => webview.reload().map_err(|e| e.to_string()),
        mcp::Command::Eval(js) => {
            let done = reply.clone();
            let started = webview.evaluate_script_with_callback(&js, move |json| {
                let _ = done.send(Ok(json.into_bytes()));
            });
            match started {
                Ok(()) => return,
                Err(e) => Err(e.to_string()),
            }
        }
        mcp::Command::Screenshot => return screenshot::capture(webview, reply),
    };
    let _ = reply.send(result.map(|()| Vec::new()));
}

/// WebKit aborts the page process (frozen, unclickable page) when media starts
/// without gst-plugins-good's autoaudiosink, which lives in libgstautodetect.so.
// ponytail: checks common plugin dirs, not the GStreamer registry; unusual layouts
// count as missing and only lose video/audio.
#[cfg(target_os = "linux")]
fn has_autoaudiosink() -> bool {
    let triplet = format!("/usr/lib/{}-linux-gnu/gstreamer-1.0", std::env::consts::ARCH);
    ["GST_PLUGIN_PATH", "GST_PLUGIN_SYSTEM_PATH_1_0"]
        .into_iter()
        .filter_map(std::env::var_os)
        .flat_map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .chain(["/usr/lib/gstreamer-1.0", "/usr/lib64/gstreamer-1.0", &triplet].map(Into::into))
        .any(|dir| dir.join("libgstautodetect.so").exists())
}

fn main() -> Result<(), Box<dyn Error>> {
    // NVIDIA's explicit sync can kill WebKitGTK windows with Wayland "Error 71".
    // Don't use WEBKIT_DISABLE_DMABUF_RENDERER=1 for this: with it, WebKitGTK 2.54
    // aborts the web process on YouTube video pages. Other drivers ignore this variable.
    #[cfg(target_os = "linux")]
    if std::env::var_os("__NV_DISABLE_EXPLICIT_SYNC").is_none() {
        // SAFETY: single-threaded at this point, before GTK/WebKit init.
        unsafe { std::env::set_var("__NV_DISABLE_EXPLICIT_SYNC", "1") };
    }

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    // `--mcp`: controlled by an AI agent over stdin/stdout, in a normal window.
    let (flags, args): (Vec<_>, Vec<_>) = std::env::args()
        .skip(1)
        .partition(|a| a == "--mcp" || a == "--no-adblock");
    let mcp_mode = flags.iter().any(|f| f == "--mcp");
    #[cfg(any(target_os = "linux", windows))]
    let adblock_dir = adblock::cache_dir().filter(|_| !flags.iter().any(|f| f == "--no-adblock"));

    let window = WindowBuilder::new()
        .with_title("Focus Browser")
        .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 800.0))
        .with_fullscreen((!mcp_mode).then_some(Fullscreen::Borderless(None)))
        .build(&event_loop)?;

    let proxy = event_loop.create_proxy();
    let new_window_proxy = event_loop.create_proxy();

    let blocklist = url::load_domains("blocklist.txt");
    let nav_blocklist = blocklist.clone();

    let load_state = Arc::new(mcp::LoadState::default());
    let nav_load_state = load_state.clone();
    let page_load_state = load_state.clone();

    #[cfg(windows)]
    let main_url = Arc::new(std::sync::Mutex::new(String::new()));
    #[cfg(windows)]
    let nav_main_url = main_url.clone();
    #[cfg(windows)]
    let page_proxy = event_loop.create_proxy();

    let start_url = args
        .first()
        .map(|arg| url::normalize_url(arg))
        .filter(|u| !url::is_blocked(u, &blocklist))
        .unwrap_or_else(|| START_URL.to_string());

    // WebView2 keeps its profile next to the .exe by default, which isn't writable
    // under Program Files.
    #[cfg(windows)]
    let mut web_context = wry::WebContext::new(
        std::env::var_os("LOCALAPPDATA").map(|d| std::path::Path::new(&d).join("rbrowser")),
    );
    #[cfg(windows)]
    let webview_builder = WebViewBuilder::new_with_web_context(&mut web_context);
    #[cfg(not(windows))]
    let webview_builder = WebViewBuilder::new();

    let webview_builder = webview_builder
        .with_custom_protocol("focus".to_string(), |_id, _req| {
            http::Response::builder()
                .header("content-type", "text/html; charset=UTF-8")
                .body(std::borrow::Cow::Owned(
                    ui::get_start_page_html().into_bytes(),
                ))
                .unwrap()
        })
        .with_initialization_script(ui::INIT_SCRIPT)
        .with_focused(true)
        .with_devtools(true)
        // Hands mailto:, tel:, app links etc. to the OS; silently drops links,
        // redirects and iframes to blocked sites.
        .with_navigation_handler(move |uri| {
            // An agent, or a page it visits, must not reach local files or OS apps.
            if mcp_mode && (url::is_external(&uri) || url::is_local_file(&uri)) {
                eprintln!("Blocked in MCP mode: {uri}");
                return false;
            }
            if url::is_external(&uri) {
                open_external(&uri);
                return false;
            }
            let allowed = !url::is_blocked(&uri, &nav_blocklist);
            if allowed {
                nav_load_state.on_request();
                #[cfg(windows)]
                nav_main_url.lock().unwrap().clone_from(&uri);
            }
            allowed
        })
        .with_on_page_load_handler(move |event, _url| match event {
            PageLoadEvent::Started => {
                page_load_state.on_started();
                #[cfg(windows)]
                let _ = page_proxy.send_event(UserEvent::PageStarted(_url));
            }
            PageLoadEvent::Finished => page_load_state.on_finished(),
        })
        // ponytail: target=_blank and window.open load in the same view; popup flows
        // relying on window.opener (some OAuth logins) break. Add a real popup window if needed.
        .with_new_window_req_handler(move |uri, _features| {
            if !uri.is_empty() && uri != "about:blank" {
                let _ = new_window_proxy.send_event(UserEvent::Navigate(uri));
            }
            NewWindowResponse::Deny
        })
        .with_ipc_handler(move |request: http::Request<String>| {
            let body = request.body();
            #[cfg(windows)]
            if let Some(names) = body.strip_prefix("cosmetic:") {
                let _ = proxy.send_event(UserEvent::Cosmetic(names.to_string()));
                return;
            }
            if let Some(url_str) = body.strip_prefix("navigate:") {
                let _ = proxy.send_event(UserEvent::Navigate(url_str.to_string()));
            } else if let Some(dir) = body.strip_prefix("zoom:") {
                let _ = proxy.send_event(UserEvent::Zoom(dir.to_string()));
            } else if body == "reload" {
                let _ = proxy.send_event(UserEvent::Reload);
            } else if body == "toggle_fullscreen" {
                let _ = proxy.send_event(UserEvent::ToggleFullscreen);
            } else if body == "close" {
                let _ = proxy.send_event(UserEvent::Close);
            }
        });

    #[cfg(target_os = "linux")]
    let webview = {
        let vbox = window.default_vbox().expect("default_vbox");
        let wv = webview_builder.build_gtk(vbox)?;
        use webkit2gtk::{ContextMenuExt, ContextMenuItem, SettingsExt, WebViewExt};
        // A dead page process otherwise leaves a frozen page. Loading the crash screen as
        // alternate content for the same URL makes a native reload retry the original page.
        wv.webview().connect_web_process_terminated(|view, reason| {
            let uri = view.uri().unwrap_or_else(|| START_URL.into());
            eprintln!("Page process terminated ({reason:?}): {uri}");
            view.load_alternate_html(&ui::crashed_page_html(), &uri, None);
        });
        // Adds "Quit" at the bottom of the right-click menu.
        let quit = gtk::gio::SimpleAction::new("quit", None);
        let quit_proxy = event_loop.create_proxy();
        quit.connect_activate(move |_, _| {
            let _ = quit_proxy.send_event(UserEvent::Close);
        });
        wv.webview().connect_context_menu(move |_, menu, _, _| {
            menu.append(&ContextMenuItem::new_separator());
            menu.append(&ContextMenuItem::from_gaction(&quit, "Quit", None));
            false
        });
        if !has_autoaudiosink() {
            eprintln!("gst-plugins-good not found: video/audio disabled");
            if let Some(s) = WebViewExt::settings(&wv.webview()) {
                // Media alone is not enough: MSE/EME/capability probes still build GStreamer pipelines.
                s.set_enable_media(false);
                s.set_enable_webaudio(false);
                s.set_enable_mediasource(false);
                s.set_enable_encrypted_media(false);
                s.set_enable_media_capabilities(false);
                s.set_enable_media_stream(false);
                s.set_enable_webrtc(false);
            }
        }
        vbox.show_all();
        window.gtk_window().show_all();
        let _ = wv.focus();
        wv
    };

    #[cfg(not(target_os = "linux"))]
    let webview = webview_builder.build(&window)?;

    #[cfg(any(target_os = "linux", windows))]
    let adblock_allow = url::load_domains("adblock-allow.txt");
    #[cfg(windows)]
    let blocker = adblock::platform::Current::default();
    #[cfg(any(target_os = "linux", windows))]
    let wait_for_adblock = if let Some(dir) = &adblock_dir {
        #[cfg(windows)]
        adblock::platform::attach(&webview, blocker.clone(), main_url)?;
        #[cfg(windows)]
        let allow = adblock_allow.clone();
        let proxy = event_loop.create_proxy();
        adblock::spawn(dir.clone(), move |lists| {
            #[cfg(target_os = "linux")]
            let message = adblock::platform::Message::Lists(lists);
            #[cfg(windows)]
            let message = Arc::new(adblock::blocker::Blocker::new(lists, allow.clone()));
            let _ = proxy.send_event(UserEvent::Adblock(message));
        });
        start_url != START_URL
    } else {
        false
    };
    #[cfg(not(any(target_os = "linux", windows)))]
    let wait_for_adblock = false;

    // Loaded after build so the media settings above apply from the first page.
    let mut pending_start_url = Some(start_url);
    let main_proxy = event_loop.create_proxy();
    if !wait_for_adblock {
        let _ = main_proxy.send_event(UserEvent::LoadStartUrl);
    }

    if mcp_mode {
        let command_proxy = event_loop.create_proxy();
        let close_proxy = event_loop.create_proxy();
        let server = mcp::Server {
            send: move |command, reply| {
                command_proxy.send_event(UserEvent::Mcp(command, reply)).is_ok()
            },
            load: load_state,
            blocklist: blocklist.clone(),
        };
        std::thread::spawn(move || {
            server.run();
            // The client is gone.
            let _ = close_proxy.send_event(UserEvent::Close);
        });
    }

    let mut modifiers = ModifiersState::empty();
    let mut zoom = 1.0_f64;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::UserEvent(user_event) => match user_event {
                UserEvent::Navigate(raw_url) => {
                    let formatted_url = url::normalize_url(&raw_url);
                    let result = if url::is_external(&formatted_url) {
                        // Pages can send this event too, so MCP mode doesn't hand it to the OS.
                        if !mcp_mode {
                            open_external(&formatted_url);
                        }
                        Ok(())
                    } else if url::is_blocked(&formatted_url, &blocklist) {
                        webview.load_html(&ui::blocked_page_html(&formatted_url))
                    } else {
                        webview.load_url(&formatted_url)
                    };
                    if let Err(e) = result {
                        eprintln!("Failed to load url {}: {:?}", formatted_url, e);
                    }
                }
                UserEvent::Zoom(dir) => {
                    zoom = match dir.as_str() {
                        "in" => (zoom + 0.1).min(3.0),
                        "out" => (zoom - 0.1).max(0.3),
                        _ => 1.0,
                    };
                    let _ = webview.zoom(zoom);
                }
                UserEvent::Reload => {
                    let _ = webview.reload();
                }
                UserEvent::ToggleFullscreen => {
                    let is_fullscreen = window.fullscreen().is_some();
                    if is_fullscreen {
                        window.set_fullscreen(None);
                    } else {
                        window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                    }
                }
                UserEvent::Mcp(command, reply) => run_mcp_command(&webview, command, reply),
                #[cfg(target_os = "linux")]
                UserEvent::Adblock(message) => {
                    use webkit2gtk::WebViewExt;
                    let manager = webview.webview().user_content_manager();
                    if let (Some(manager), Some(dir)) = (manager, &adblock_dir) {
                        let (proxy, ready_proxy) = (main_proxy.clone(), main_proxy.clone());
                        adblock::platform::handle(
                            manager,
                            dir,
                            &adblock_allow,
                            message,
                            move |m| drop(proxy.send_event(UserEvent::Adblock(m))),
                            move || drop(ready_proxy.send_event(UserEvent::LoadStartUrl)),
                        );
                    }
                }
                #[cfg(windows)]
                UserEvent::Adblock(message) => {
                    *blocker.borrow_mut() = Some(message);
                    let _ = main_proxy.send_event(UserEvent::LoadStartUrl);
                }
                #[cfg(windows)]
                UserEvent::PageStarted(page) => {
                    if let Some(js) = blocker.borrow().as_ref().and_then(|b| b.hide_script(&page)) {
                        let _ = webview.evaluate_script(&js);
                    }
                }
                #[cfg(windows)]
                UserEvent::Cosmetic(names) => {
                    let page = webview.url().unwrap_or_default();
                    let script = blocker.borrow().as_ref().and_then(|b| b.hide_more_script(&page, &names));
                    if let Some(js) = script {
                        let _ = webview.evaluate_script(&js);
                    }
                }
                UserEvent::LoadStartUrl => {
                    if let Some(url) = pending_start_url.take()
                        && let Err(e) = webview.load_url(&url)
                    {
                        eprintln!("Failed to load url {url}: {e:?}");
                    }
                }
                UserEvent::Close => {
                    *control_flow = ControlFlow::Exit;
                }
            },
            Event::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => {
                    *control_flow = ControlFlow::Exit;
                }
                WindowEvent::ModifiersChanged(m) => {
                    modifiers = m;
                }
                WindowEvent::KeyboardInput {
                    event: key_event, ..
                } if key_event.state == ElementState::Pressed => {
                    let is_ctrl = modifiers.contains(ModifiersState::CONTROL)
                        || modifiers.contains(ModifiersState::SUPER);
                    if is_ctrl && key_event.physical_key == KeyCode::KeyG {
                        let _ = webview.evaluate_script(
                            "if (window.__focusBrowserToggle) { window.__focusBrowserToggle(); }",
                        );
                        let _ = webview.focus();
                    } else if is_ctrl && key_event.physical_key == KeyCode::KeyQ {
                        // Also handled in the page script; this one works when the page is dead.
                        *control_flow = ControlFlow::Exit;
                    } else if key_event.physical_key == KeyCode::F11 {
                        let is_fullscreen = window.fullscreen().is_some();
                        if is_fullscreen {
                            window.set_fullscreen(None);
                        } else {
                            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
                        }
                    } else if key_event.physical_key == KeyCode::Escape {
                        let _ = webview.evaluate_script(
                            "if (window.__focusBrowserHide) { window.__focusBrowserHide(); }",
                        );
                    }
                }
                _ => {}
            },
            _ => {}
        }
    });
}
