//! Checks every WebView2 request against the filter lists.

use super::blocker::Blocker;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};
use webview2_com::{Microsoft::Web::WebView2::Win32::*, WebResourceRequestedEventHandler, take_pwstr};
use windows::core::{Interface, PCWSTR, PWSTR, w};
use wry::{WebView, WebViewExtWindows};

pub type Message = Arc<Blocker>;

/// The blocker in use; None until the lists are ready.
pub type Current = Rc<RefCell<Option<Arc<Blocker>>>>;

/// `main_url` is the latest top-level navigation, which is never blocked: only the user's
/// blocklist does that.
pub fn attach(
    webview: &WebView,
    current: Current,
    main_url: Arc<Mutex<String>>,
) -> windows::core::Result<()> {
    let core = webview.webview();
    let env = webview.environment();
    let handler = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
        let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
        let blocker = current.borrow();
        let Some(blocker) = blocker.as_ref() else { return Ok(()) };
        // SAFETY: COM calls on the UI thread; the returned strings are freed by `take_pwstr`.
        unsafe {
            let mut uri = PWSTR::null();
            args.Request()?.Uri(&mut uri)?;
            let uri = take_pwstr(uri);
            let mut page = PWSTR::null();
            sender.Source(&mut page)?;
            let page = take_pwstr(page);
            let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
            args.ResourceContext(&mut context)?;

            let is_document = context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
            if is_document && *main_url.lock().unwrap() == uri {
                return Ok(());
            }
            if blocker.should_block(&uri, &page, resource_type(context)) {
                let response =
                    env.CreateWebResourceResponse(None, 403, w!("Blocked"), PCWSTR::null())?;
                args.SetResponse(&response)?;
            }
        }
        Ok(())
    }));
    // SAFETY: COM calls on the UI thread.
    unsafe {
        // The newer API also covers requests from iframes of other sites.
        if let Ok(core) = core.cast::<ICoreWebView2_22>() {
            core.AddWebResourceRequestedFilterWithRequestSourceKinds(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?;
        } else {
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        }
        let mut token = 0;
        core.add_WebResourceRequested(&handler, &mut token)
    }
}

fn resource_type(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> &'static str {
    match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => "subdocument",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => "stylesheet",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => "image",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => "media",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => "font",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => "script",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH
        | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_EVENT_SOURCE => "xmlhttprequest",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => "websocket",
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => "ping",
        _ => "other",
    }
}
