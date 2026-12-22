//! PNG capture of the visible page. wry has no API for this, so each platform's
//! web engine is called directly. Must run on the event loop thread.

use crate::mcp::Reply;
use wry::WebView;

#[cfg(target_os = "linux")]
pub fn capture(webview: &WebView, reply: Reply) {
    use gtk::{cairo, gdk, gio};
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    use wry::WebViewExtUnix;

    fn to_png(surface: cairo::Surface) -> Result<Vec<u8>, String> {
        let (scale_x, scale_y) = surface.device_scale();
        let image = cairo::ImageSurface::try_from(surface).map_err(|_| "Not an image surface")?;
        let width = (f64::from(image.width()) / scale_x) as i32;
        let height = (f64::from(image.height()) / scale_y) as i32;
        gdk::pixbuf_get_from_surface(&image, 0, 0, width, height)
            .ok_or("Could not read the snapshot")?
            .save_to_bufferv("png", &[])
            .map_err(|e| e.to_string())
    }

    webview.webview().snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        gio::Cancellable::NONE,
        move |result| {
            let _ = reply.send(result.map_err(|e| e.to_string()).and_then(to_png));
        },
    );
}

#[cfg(windows)]
pub fn capture(webview: &WebView, reply: Reply) {
    use webview2_com::{
        CapturePreviewCompletedHandler,
        Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
    };
    use windows::Win32::{
        System::Com::{IStream, STREAM_SEEK_SET},
        UI::Shell::SHCreateMemStream,
    };
    use wry::WebViewExtWindows;

    fn read_all(stream: &IStream) -> windows::core::Result<Vec<u8>> {
        let mut png = Vec::new();
        let mut chunk = vec![0u8; 64 * 1024];
        // SAFETY: `chunk` is valid for the length passed and `read` outlives the call.
        unsafe {
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            loop {
                let mut read = 0;
                stream
                    .Read(chunk.as_mut_ptr().cast(), chunk.len() as u32, Some(&mut read))
                    .ok()?;
                if read == 0 {
                    return Ok(png);
                }
                png.extend_from_slice(&chunk[..read as usize]);
            }
        }
    }

    // SAFETY: plain COM calls on the thread that owns the webview.
    unsafe {
        let Some(stream) = SHCreateMemStream(None) else {
            let _ = reply.send(Err("Out of memory".into()));
            return;
        };
        let output = stream.clone();
        let done = reply.clone();
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            let png = result.and_then(|_| read_all(&output));
            let _ = done.send(png.map_err(|e| e.to_string()));
            Ok(())
        }));
        if let Err(e) = webview.webview().CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &handler,
        ) {
            let _ = reply.send(Err(e.to_string()));
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
pub fn capture(_webview: &WebView, reply: Reply) {
    let _ = reply.send(Err("Screenshots are not supported on this platform".into()));
}
