//! What the camera's video system (VDO, libvdostream.so.1) knows about pictures and streams.
//! Signatures from vdo-stream.h, vdo-channel.h, vdo-map.h and vdo-types.h of ACAP Native SDK 12.11.0.
//!
//! An overlay is drawn in pixels of one stream, and streams of one camera have different sizes.
//! So whoever wants an overlay at the same place of the picture in every stream needs the list of
//! streams with their sizes: that is what this module gives.

use crate::library;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr};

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

/// VdoResolutionSet: a count, then that many (width, height).
#[repr(C)]
pub struct ResolutionSet {
    count: usize,
    resolutions: [[u32; 2]; 0],
}

library! {
    VdoLib {
        fn vdo_stream_get_all(*mut *mut GError) -> *mut GList;
        fn vdo_stream_get_id(Ptr) -> c_uint;
        fn vdo_stream_get_info(Ptr, *mut *mut GError) -> Ptr;
        fn vdo_stream_get_settings(Ptr, *mut *mut GError) -> Ptr;
        fn vdo_map_get_uint32(Ptr, *const c_char, u32) -> u32;
        fn vdo_channel_get(c_uint, *mut *mut GError) -> Ptr;
        fn vdo_channel_get_resolutions(Ptr, Ptr, *mut *mut GError) -> *mut ResolutionSet;
    }
}

library! {
    GLib {
        fn g_error_free(*mut GError);
        fn g_list_free(*mut GList);
        fn g_free(Ptr);
    }
}

library! {
    GObject {
        fn g_object_unref(Ptr);
    }
}

/// A stream somebody is watching or recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stream {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    /// The video channel (camera) the stream shows, 1 for the first.
    pub channel: u32,
}

pub struct Vdo {
    vdo: VdoLib,
    glib: GLib,
    gobject: GObject,
}

// Every call is a request to the video system of its own; the library keeps no state per thread.
unsafe impl Send for Vdo {}
unsafe impl Sync for Vdo {}

impl Vdo {
    pub fn open() -> Result<Vdo, String> {
        Ok(Vdo { vdo: VdoLib::open("libvdostream.so.1")?, glib: GLib::open("libglib-2.0.so.0")?, gobject: GObject::open("libgobject-2.0.so.0")? })
    }

    /// Copies a GError into Rust and frees it.
    unsafe fn take(&self, error: *mut GError) -> String {
        if error.is_null() {
            return "The video system gave no reason".into();
        }
        let message = if (*error).message.is_null() { String::new() } else { CStr::from_ptr((*error).message).to_string_lossy().into_owned() };
        (self.glib.g_error_free)(error);
        message
    }

    /// The streams that exist right now. A stream without a size (not started yet) is left out.
    pub fn streams(&self) -> Result<Vec<Stream>, String> {
        unsafe {
            let mut error: *mut GError = std::ptr::null_mut();
            let list = (self.vdo.vdo_stream_get_all)(&mut error);
            if list.is_null() {
                // No stream at all is an empty list, which is a null pointer too.
                return if error.is_null() { Ok(Vec::new()) } else { Err(self.take(error)) };
            }
            let mut streams = Vec::new();
            let mut item = list;
            while !item.is_null() {
                let stream = (*item).data;
                if !stream.is_null() {
                    let id = (self.vdo.vdo_stream_get_id)(stream);
                    let mut ignored: *mut GError = std::ptr::null_mut();
                    let info = (self.vdo.vdo_stream_get_info)(stream, &mut ignored);
                    if !ignored.is_null() {
                        (self.glib.g_error_free)(ignored);
                        ignored = std::ptr::null_mut();
                    }
                    let settings = (self.vdo.vdo_stream_get_settings)(stream, &mut ignored);
                    if !ignored.is_null() {
                        (self.glib.g_error_free)(ignored);
                    }
                    let value = |map: Ptr, name: &CStr, default: u32| if map.is_null() { default } else { (self.vdo.vdo_map_get_uint32)(map, name.as_ptr(), default) };
                    // The size as it is (info), else as it was asked for (settings).
                    let width = value(info, c"width", value(settings, c"width", 0));
                    let height = value(info, c"height", value(settings, c"height", 0));
                    let channel = value(settings, c"channel", value(settings, c"input", 1));
                    if id != 0 && width > 0 && height > 0 {
                        streams.push(Stream { id, width, height, channel });
                    }
                    for map in [info, settings] {
                        if !map.is_null() {
                            (self.gobject.g_object_unref)(map);
                        }
                    }
                    (self.gobject.g_object_unref)(stream);
                }
                item = (*item).next;
            }
            (self.glib.g_list_free)(list);
            streams.sort_by_key(|s| s.id);
            Ok(streams)
        }
    }

    /// The largest picture of a video channel (1 for the first): the camera's own resolution.
    pub fn picture(&self, channel: u32) -> Result<(u32, u32), String> {
        unsafe {
            let mut error: *mut GError = std::ptr::null_mut();
            let handle = (self.vdo.vdo_channel_get)(channel, &mut error);
            if handle.is_null() {
                return Err(self.take(error));
            }
            let set = (self.vdo.vdo_channel_get_resolutions)(handle, std::ptr::null_mut(), &mut error);
            (self.gobject.g_object_unref)(handle);
            if set.is_null() {
                return Err(self.take(error));
            }
            let list = std::slice::from_raw_parts((*set).resolutions.as_ptr(), (*set).count);
            let largest = list.iter().copied().max_by_key(|[w, h]| *w as u64 * *h as u64);
            (self.glib.g_free)(set as Ptr);
            largest.map(|[w, h]| (w, h)).ok_or("The video channel lists no resolution".into())
        }
    }
}
