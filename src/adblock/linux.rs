//! Compiles the lists into a WebKitGTK content filter, which blocks requests and hides
//! elements inside the engine. The compiled filter is cached on disk.
//!
//! webkit2gtk-rs has no safe wrapper for `WebKitUserContentFilterStore`, hence the FFI.

use super::{Lists, webkit_rules};
use gtk::glib::{self, translate::*};
use std::{
    ffi::{CStr, CString},
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use webkit2gtk::{UserContentManager, UserContentManagerExt, ffi};

const FILTER_ID: &CStr = c"adblock";
/// Change when `webkit_rules` changes, so filters compiled from the old output are rebuilt.
const RULES_VERSION: u32 = 1;

#[derive(Debug, Clone)]
pub enum Message {
    Lists(Lists),
    /// Rules ready to be compiled into the given directory.
    Rules { dir: PathBuf, json: String },
}

/// Handles `message` on the GTK thread. `send` queues a follow-up message from another thread.
/// `ready` runs once the filter is in place, or as soon as it's clear that this takes longer.
pub fn handle(
    manager: UserContentManager,
    cache: &Path,
    allow: &[String],
    message: Message,
    send: impl Fn(Message) + Send + 'static,
    ready: impl FnOnce() + 'static,
) {
    match message {
        Message::Lists(lists) if lists.is_empty() => ready(),
        Message::Lists(lists) => {
            // One directory per combination of lists and exceptions.
            let mut hasher = DefaultHasher::new();
            (RULES_VERSION, &lists, allow).hash(&mut hasher);
            let dir = cache.join("compiled").join(format!("{:016x}", hasher.finish()));
            let allow = allow.to_vec();
            store_filter(&dir.clone(), None, move |filter| {
                match filter {
                    Ok(filter) => install(&manager, filter),
                    // Not compiled yet.
                    Err(_) => {
                        std::thread::spawn(move || match webkit_rules(&lists, &allow) {
                            Some(json) => send(Message::Rules { dir, json }),
                            None => eprintln!("Ad filter lists could not be converted"),
                        });
                    }
                }
                ready();
            });
        }
        Message::Rules { dir, json } => {
            store_filter(&dir.clone(), Some(json), move |filter| {
                match filter {
                    Ok(filter) => {
                        install(&manager, filter);
                        remove_siblings(&dir);
                    }
                    Err(e) => eprintln!("Ad filters could not be compiled: {e}"),
                }
                ready();
            });
        }
    }
}

struct Filter(*mut ffi::WebKitUserContentFilter);

impl Drop for Filter {
    fn drop(&mut self) {
        // SAFETY: `Filter` owns one reference, from a `*_finish` call.
        unsafe { ffi::webkit_user_content_filter_unref(self.0) }
    }
}

fn install(manager: &UserContentManager, filter: Filter) {
    manager.remove_filter_by_id(&FILTER_ID.to_string_lossy());
    // SAFETY: both pointers are valid; the manager takes its own reference.
    unsafe { ffi::webkit_user_content_manager_add_filter(manager.to_glib_none().0, filter.0) }
}

/// Deletes filters compiled from older lists.
fn remove_siblings(dir: &Path) {
    let Some(entries) = dir.parent().and_then(|p| fs::read_dir(p).ok()) else { return };
    for entry in entries.flatten().filter(|e| e.path() != dir) {
        let _ = fs::remove_dir_all(entry.path());
    }
}

type Done = Box<dyn FnOnce(Result<Filter, String>)>;

/// Compiles `json` into `dir`, or loads what was compiled there before if `json` is `None`.
fn store_filter(
    dir: &Path,
    json: Option<String>,
    done: impl FnOnce(Result<Filter, String>) + 'static,
) {
    unsafe extern "C" fn finish(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gtk::gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
        call: unsafe extern "C" fn(
            *mut ffi::WebKitUserContentFilterStore,
            *mut gtk::gio::ffi::GAsyncResult,
            *mut *mut glib::ffi::GError,
        ) -> *mut ffi::WebKitUserContentFilter,
    ) {
        // SAFETY: called once by GIO with the `data` boxed below.
        unsafe {
            let done = Box::from_raw(data as *mut Done);
            let mut error = std::ptr::null_mut();
            let filter = call(source as *mut _, result, &mut error);
            done(if !error.is_null() {
                let error: glib::Error = from_glib_full(error);
                Err(error.to_string())
            } else if filter.is_null() {
                Err("no filter".into())
            } else {
                Ok(Filter(filter))
            });
        }
    }
    unsafe extern "C" fn loaded(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gtk::gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
    ) {
        unsafe { finish(source, result, data, ffi::webkit_user_content_filter_store_load_finish) }
    }
    unsafe extern "C" fn saved(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gtk::gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
    ) {
        unsafe { finish(source, result, data, ffi::webkit_user_content_filter_store_save_finish) }
    }

    let Ok(path) = CString::new(dir.as_os_str().as_bytes()) else {
        return done(Err("invalid cache path".into()));
    };
    let done: Box<Done> = Box::new(Box::new(done));
    let data = Box::into_raw(done) as glib::ffi::gpointer;
    let no_cancel = std::ptr::null_mut();
    // SAFETY: the strings and bytes outlive the calls, which copy or reference what they keep.
    // The pending operation holds its own reference to the store.
    unsafe {
        let store = ffi::webkit_user_content_filter_store_new(path.as_ptr());
        let id = FILTER_ID.as_ptr();
        match json {
            Some(json) => {
                let bytes = glib::Bytes::from_owned(json);
                ffi::webkit_user_content_filter_store_save(
                    store, id, bytes.to_glib_none().0, no_cancel, Some(saved), data,
                );
            }
            None => ffi::webkit_user_content_filter_store_load(
                store, id, no_cancel, Some(loaded), data,
            ),
        }
        glib::gobject_ffi::g_object_unref(store as *mut _);
    }
}
