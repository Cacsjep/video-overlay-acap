//! The camera's SD card, through the storage library of AXIS OS (libaxstorage.so.1). Signatures
//! from ax_storage.h of ACAP Native SDK 12.11.0. The app needs the group "storage" in its manifest.
//!
//! The library reports through callbacks on a GLib main loop, so `start` gives it a thread of its
//! own: it subscribes to the card, asks for the app's folder on it when the card can be written,
//! and gives the folder back when the card is about to go away. `card` says how things stand.

use crate::library;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

type Ptr = *mut c_void;

#[repr(C)]
pub struct GError {
    domain: u32,
    code: c_int,
    message: *const c_char,
}

#[repr(C)]
pub struct GList {
    data: Ptr,
    next: *mut GList,
    prev: *mut GList,
}

type Changed = unsafe extern "C" fn(*mut c_char, Ptr, *mut GError);
type SetUp = unsafe extern "C" fn(Ptr, Ptr, *mut GError);
type Released = unsafe extern "C" fn(Ptr, *mut GError);

library! {
    StorageLib {
        fn ax_storage_list(*mut *mut GError) -> *mut GList;
        fn ax_storage_subscribe(*mut c_char, Changed, Ptr, *mut *mut GError) -> c_uint;
        fn ax_storage_setup_async(*mut c_char, SetUp, Ptr, *mut *mut GError) -> c_int;
        fn ax_storage_release_async(Ptr, Released, Ptr, *mut *mut GError) -> c_int;
        fn ax_storage_get_path(Ptr, *mut *mut GError) -> *mut c_char;
        fn ax_storage_get_status(*mut c_char, c_uint, *mut *mut GError) -> c_int;
    }
}

library! {
    GLib {
        fn g_error_free(*mut GError);
        fn g_list_free(*mut GList);
        fn g_free(Ptr);
        fn g_main_loop_new(Ptr, c_int) -> Ptr;
        fn g_main_loop_run(Ptr);
    }
}

// AXStorageStatusEventId.
const AVAILABLE: c_uint = 0;
const EXITING: c_uint = 1;
const WRITABLE: c_uint = 2;

/// The name AXIS OS gives the SD card.
const SD_DISK: &str = "SD_DISK";

enum Setup {
    No,
    Pending,
    /// The handle of the library (a pointer) and the app's folder on the card.
    Ready(usize, PathBuf),
}

struct State {
    setup: Setup,
    /// Why there is no folder, in words for the page.
    note: String,
}

struct Native {
    storage: StorageLib,
    glib: GLib,
    /// The card's id as the library gave it. Never freed.
    id: usize,
}

static NATIVE: OnceLock<Native> = OnceLock::new();
static STATE: Mutex<State> = Mutex::new(State { setup: Setup::No, note: String::new() });

fn note(text: impl Into<String>) {
    STATE.lock().unwrap().note = text.into();
}

/// How the card stands: the app's folder on it when it can be written, or the reason why not.
pub fn card() -> Result<PathBuf, String> {
    let state = STATE.lock().unwrap();
    match &state.setup {
        Setup::Ready(_, folder) => Ok(folder.clone()),
        _ if state.note.is_empty() => Err("The SD card is being looked for".into()),
        _ => Err(state.note.clone()),
    }
}

/// Starts watching the card. Returns at once; `card` has the answer a moment later.
pub fn start() {
    std::thread::spawn(|| unsafe {
        let (storage, glib) = match (StorageLib::open("libaxstorage.so.1"), GLib::open("libglib-2.0.so.0")) {
            (Ok(storage), Ok(glib)) => (storage, glib),
            (Err(e), _) | (_, Err(e)) => return note(format!("This camera has no storage library the app can use: {e}")),
        };
        // The ids belong to the caller. The card's is kept for good, the others are freed.
        let mut error = std::ptr::null_mut();
        let list = (storage.ax_storage_list)(&mut error);
        let mut id = std::ptr::null_mut::<c_char>();
        let mut node = list;
        while !node.is_null() {
            let data = (*node).data as *mut c_char;
            if !data.is_null() && id.is_null() && CStr::from_ptr(data).to_bytes() == SD_DISK.as_bytes() {
                id = data;
            } else if !data.is_null() {
                (glib.g_free)(data.cast());
            }
            node = (*node).next;
        }
        if !list.is_null() {
            (glib.g_list_free)(list);
        }
        if !error.is_null() {
            let reason = take(&glib, error);
            return note(format!("The camera's storages cannot be listed: {reason}"));
        }
        if id.is_null() {
            return note("This camera has no SD card slot");
        }
        let main_loop = (glib.g_main_loop_new)(std::ptr::null_mut(), 0);
        let native = NATIVE.get_or_init(|| Native { storage, glib, id: id as usize });
        let mut error = std::ptr::null_mut();
        if (native.storage.ax_storage_subscribe)(id, on_change, std::ptr::null_mut(), &mut error) == 0 {
            let reason = take(&native.glib, error);
            return note(format!("The SD card cannot be watched: {reason}"));
        }
        look(native);
        (native.glib.g_main_loop_run)(main_loop);
    });
}

/// Copies a GError's text and frees it.
unsafe fn take(glib: &GLib, error: *mut GError) -> String {
    if error.is_null() {
        return "no reason given".into();
    }
    let text = if (*error).message.is_null() { String::new() } else { CStr::from_ptr((*error).message).to_string_lossy().into_owned() };
    (glib.g_error_free)(error);
    text
}

unsafe fn status(native: &Native, event: c_uint) -> bool {
    let mut error = std::ptr::null_mut();
    let on = (native.storage.ax_storage_get_status)(native.id as *mut c_char, event, &mut error) != 0;
    if !error.is_null() {
        take(&native.glib, error);
        return false;
    }
    on
}

/// Reads the card's state and acts on it. Runs on the GLib thread only; the lock is never held
/// inside the library.
unsafe fn look(native: &Native) {
    let (available, writable, exiting) = (status(native, AVAILABLE), status(native, WRITABLE), status(native, EXITING));
    if exiting || !available || !writable {
        let held = {
            let mut state = STATE.lock().unwrap();
            state.note = if exiting {
                "The SD card is being removed".into()
            } else if !available {
                "No SD card".into()
            } else {
                "The SD card cannot be written (write-protected or damaged)".into()
            };
            match std::mem::replace(&mut state.setup, Setup::No) {
                Setup::Ready(storage, _) => Some(storage),
                _ => None,
            }
        };
        if let Some(storage) = held {
            let mut error = std::ptr::null_mut();
            if (native.storage.ax_storage_release_async)(storage as Ptr, on_release, std::ptr::null_mut(), &mut error) == 0 {
                eprintln!("card: cannot give the SD card back: {}", take(&native.glib, error));
            }
        }
        return;
    }
    {
        let mut state = STATE.lock().unwrap();
        if !matches!(state.setup, Setup::No) {
            return;
        }
        state.setup = Setup::Pending;
        state.note = "The SD card is being prepared".into();
    }
    let mut error = std::ptr::null_mut();
    if (native.storage.ax_storage_setup_async)(native.id as *mut c_char, on_setup, std::ptr::null_mut(), &mut error) == 0 {
        let reason = take(&native.glib, error);
        let mut state = STATE.lock().unwrap();
        state.setup = Setup::No;
        state.note = format!("The SD card cannot be used: {reason}");
    }
}

unsafe extern "C" fn on_change(_id: *mut c_char, _data: Ptr, error: *mut GError) {
    let Some(native) = NATIVE.get() else { return };
    if !error.is_null() {
        eprintln!("card: a change came with an error: {}", take(&native.glib, error));
        return;
    }
    look(native);
}

unsafe extern "C" fn on_setup(storage: Ptr, _data: Ptr, error: *mut GError) {
    let Some(native) = NATIVE.get() else { return };
    let mut failed = None;
    let mut folder = None;
    if !error.is_null() || storage.is_null() {
        failed = Some(take(&native.glib, error));
    } else {
        let mut error = std::ptr::null_mut();
        let path = (native.storage.ax_storage_get_path)(storage, &mut error);
        if path.is_null() {
            failed = Some(take(&native.glib, error));
        } else {
            folder = Some(PathBuf::from(CStr::from_ptr(path).to_string_lossy().into_owned()));
            (native.glib.g_free)(path.cast());
        }
    }
    {
        let mut state = STATE.lock().unwrap();
        match (folder, failed) {
            (Some(folder), _) => {
                eprintln!("card: the SD card is ready, clips go to {}", folder.display());
                state.setup = Setup::Ready(storage as usize, folder);
                state.note.clear();
            }
            (None, reason) => {
                state.setup = Setup::No;
                state.note = format!("The SD card cannot be used: {}", reason.unwrap_or_default());
            }
        }
    }
    // The card may have started to go away while it was being set up.
    look(native);
}

unsafe extern "C" fn on_release(_data: Ptr, error: *mut GError) {
    if let (Some(native), false) = (NATIVE.get(), error.is_null()) {
        eprintln!("card: giving the SD card back failed: {}", take(&native.glib, error));
    }
}
