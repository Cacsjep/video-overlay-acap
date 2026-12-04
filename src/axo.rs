//! Axoverlay 2 (libaxoverlay2.so.2). Signatures from axoverlay2.h of ACAP Native SDK 12.11.0.
//!
//! The client creates an overlay, asks for a buffer, draws into it and submits it. A buffer is
//! device memory that is also reachable as a dma-buf, which is how the GPU renders into it.
//! One pixel of the buffer is one pixel of each matching stream.

use crate::library;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CStr};

pub type Ptr = *mut c_void;
/// axo_err: only the library can create and read it.
pub type AxoErr = *mut c_void;

pub const ERR_WAIT: u32 = 3;
pub const ERR_NO_STREAM: u32 = 4;
pub const FORMAT_ARGB32: c_int = 1;
pub const FLAGS_NONE: c_int = 0;
pub const FLAGS_COMPRESSED: c_int = 1 << 1;
pub const FLAGS_GPU: c_int = 1 << 2;

library! {
    Lib {
        fn axo_start(Ptr, *mut AxoErr) -> bool;
        fn axo_create_overlay(Ptr, Ptr, *mut AxoErr) -> c_int;
        fn axo_remove_overlay(c_int, *mut AxoErr) -> bool;
        fn axo_suggest_detailed_format(c_int, c_int, *mut AxoErr) -> Ptr;
        fn axo_detailed_format_free(Ptr);
        fn axo_detailed_format_get_aligned_size(Ptr, c_uint, c_uint, *mut c_uint, *mut c_uint);
        fn axo_detailed_format_get_drm_fourcc(Ptr) -> u32;
        fn axo_detailed_format_get_drm_modifier(Ptr, c_uint) -> u64;
        fn axo_props_new() -> Ptr;
        fn axo_props_free(Ptr);
        fn axo_props_set_detailed_format(Ptr, Ptr);
        fn axo_props_set_size(Ptr, c_uint, c_uint);
        fn axo_props_set_position(Ptr, f64, f64);
        fn axo_props_set_position_reference(Ptr, *const c_char);
        fn axo_props_set_anchor_point(Ptr, f64, f64);
        fn axo_props_set_nbr_of_buffers(Ptr, c_uint);
        fn axo_props_set_manual_dma_sync(Ptr, bool);
        fn axo_match_new() -> Ptr;
        fn axo_match_free(Ptr);
        // Not in the 12.11 header, but in the library: matches every stream of a video channel,
        // also streams that start later. Used by the benchmark app only; the player matches streams by number.
        fn axo_match_camera(Ptr, *const c_char);
        fn axo_match_stream_id(Ptr, c_int);
        fn axo_get_buffer(c_int, Ptr, *mut AxoErr) -> Ptr;
        fn axo_submit_buffer(Ptr, Ptr, *mut AxoErr) -> bool;
        fn axo_buffer_get_id(Ptr) -> c_ulong;
        fn axo_buffer_get_data(Ptr, *mut AxoErr) -> *mut c_char;
        fn axo_buffer_get_dma_buf_fd(Ptr) -> c_int;
        fn axo_buffer_get_byte_size(Ptr) -> usize;
        fn axo_buffer_get_width(Ptr) -> c_uint;
        fn axo_buffer_get_height(Ptr) -> c_uint;
        fn axo_buffer_dma_buf_supported() -> bool;
        fn axo_err_get_message(AxoErr) -> *const c_char;
        fn axo_err_get_code(AxoErr) -> c_int;
        fn axo_err_clear(*mut AxoErr);
    }
}

#[derive(Debug)]
pub struct Error {
    pub code: u32,
    pub message: String,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} (axoverlay code {})", self.message, self.code)
    }
}

/// The pixel storage the device picked for an overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct Format {
    pub fourcc: u32,
    pub modifier: u64,
}

impl Format {
    /// The fourcc as its four letters, for example "AR24".
    pub fn fourcc_text(&self) -> String {
        self.fourcc.to_le_bytes().iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '?' }).collect()
    }
}

pub struct Overlay {
    pub id: i32,
    /// The size that was asked for.
    pub width: u32,
    pub height: u32,
    /// The size of the buffers, with the padding the device and the GPU want.
    pub full_width: u32,
    pub full_height: u32,
    pub format: Format,
}

pub struct Buffer {
    pub ptr: Ptr,
    pub id: u64,
}

/// The library, started. It stays started for the life of the process.
pub struct Axo(Lib);

// The library holds no thread-bound state that we know of; one render thread uses it at a time.
unsafe impl Send for Axo {}
unsafe impl Sync for Axo {}

impl Axo {
    pub fn open() -> Result<Axo, String> {
        let lib = Lib::open("libaxoverlay2.so.2")?;
        let axo = Axo(lib);
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            if !(axo.0.axo_start)(std::ptr::null_mut(), &mut err) {
                return Err(format!("axo_start: {}", axo.take(err)));
            }
        }
        Ok(axo)
    }

    /// Copies an axo_err into Rust and frees it.
    unsafe fn take(&self, mut err: AxoErr) -> Error {
        if err.is_null() {
            return Error { code: 0, message: "The library gave no reason".into() };
        }
        let code = (self.0.axo_err_get_code)(err) as u32;
        let text = (self.0.axo_err_get_message)(err);
        let message = if text.is_null() { String::new() } else { CStr::from_ptr(text).to_string_lossy().into_owned() };
        (self.0.axo_err_clear)(&mut err);
        Error { code, message }
    }

    pub fn dma_buf_supported(&self) -> bool {
        unsafe { (self.0.axo_buffer_dma_buf_supported)() }
    }

    /// What the device would store ARGB32 pixels as, for the given flags.
    pub fn suggest(&self, flags: c_int) -> Result<Format, Error> {
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            let detailed = (self.0.axo_suggest_detailed_format)(FORMAT_ARGB32, flags, &mut err);
            if detailed.is_null() {
                return Err(self.take(err));
            }
            let format = Format { fourcc: (self.0.axo_detailed_format_get_drm_fourcc)(detailed), modifier: (self.0.axo_detailed_format_get_drm_modifier)(detailed, 0) };
            (self.0.axo_detailed_format_free)(detailed);
            Ok(format)
        }
    }

    /// Creates an ARGB32 overlay on one stream (its number in the video system), or with `None` on
    /// every stream of video channel 1. Its top left corner is at (x, y), fractions of the picture
    /// from 0 to 1; its size is in pixels of the stream.
    /// `gpu`: the buffers are only drawn by the GPU, so the CPU cache is not synchronized.
    pub fn create(&self, stream: Option<u32>, width: u32, height: u32, x: f64, y: f64, flags: c_int, buffers: u32, gpu: bool) -> Result<Overlay, Error> {
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            let detailed = (self.0.axo_suggest_detailed_format)(FORMAT_ARGB32, flags, &mut err);
            if detailed.is_null() {
                return Err(self.take(err));
            }
            let format = Format { fourcc: (self.0.axo_detailed_format_get_drm_fourcc)(detailed), modifier: (self.0.axo_detailed_format_get_drm_modifier)(detailed, 0) };
            let (mut full_width, mut full_height) = (0, 0);
            (self.0.axo_detailed_format_get_aligned_size)(detailed, width, height, &mut full_width, &mut full_height);
            if gpu {
                // The GPU driver may want more than the overlay system: 16 x 16 is taken to be enough (Axis example).
                full_width = (full_width + 15) & !15;
                full_height = (full_height + 15) & !15;
            }
            let props = (self.0.axo_props_new)();
            (self.0.axo_props_set_detailed_format)(props, detailed);
            (self.0.axo_props_set_size)(props, full_width, full_height);
            // "channel": -1 is the left or top edge of the picture, +1 the right or bottom edge.
            // The anchor point (0, 0) is the overlay's own top left corner.
            (self.0.axo_props_set_position_reference)(props, c"channel".as_ptr());
            (self.0.axo_props_set_anchor_point)(props, 0.0, 0.0);
            (self.0.axo_props_set_position)(props, x * 2.0 - 1.0, y * 2.0 - 1.0);
            (self.0.axo_props_set_nbr_of_buffers)(props, buffers);
            if gpu {
                (self.0.axo_props_set_manual_dma_sync)(props, true);
            }
            let matching = (self.0.axo_match_new)();
            match stream {
                Some(id) => (self.0.axo_match_stream_id)(matching, id as c_int),
                None => (self.0.axo_match_camera)(matching, c"1".as_ptr()),
            }
            let id = (self.0.axo_create_overlay)(props, matching, &mut err);
            (self.0.axo_props_free)(props);
            (self.0.axo_match_free)(matching);
            (self.0.axo_detailed_format_free)(detailed);
            if id < 0 {
                return Err(self.take(err));
            }
            Ok(Overlay { id, width, height, full_width, full_height, format })
        }
    }

    pub fn remove(&self, id: i32) -> Result<(), Error> {
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            if !(self.0.axo_remove_overlay)(id, &mut err) {
                return Err(self.take(err));
            }
            Ok(())
        }
    }

    /// A free buffer of the overlay. Blocks until the device has one, or gives ERR_WAIT.
    pub fn get_buffer(&self, id: i32) -> Result<Buffer, Error> {
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            let ptr = (self.0.axo_get_buffer)(id, std::ptr::null_mut(), &mut err);
            if ptr.is_null() {
                return Err(self.take(err));
            }
            Ok(Buffer { ptr, id: (self.0.axo_buffer_get_id)(ptr) as u64 })
        }
    }

    /// A buffer that was handed out is always submitted, there is no other way to give it back.
    pub fn submit(&self, buffer: Buffer) -> Result<(), Error> {
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            if !(self.0.axo_submit_buffer)(buffer.ptr, std::ptr::null_mut(), &mut err) {
                return Err(self.take(err));
            }
            Ok(())
        }
    }

    pub fn dma_buf_fd(&self, buffer: &Buffer) -> i32 {
        unsafe { (self.0.axo_buffer_get_dma_buf_fd)(buffer.ptr) }
    }

    /// The buffer's memory for drawing with the CPU: (pixels, bytes, width, height).
    pub fn data(&self, buffer: &Buffer) -> Result<(*mut u8, usize, u32, u32), Error> {
        unsafe {
            let mut err: AxoErr = std::ptr::null_mut();
            let data = (self.0.axo_buffer_get_data)(buffer.ptr, &mut err) as *mut u8;
            if data.is_null() {
                return Err(self.take(err));
            }
            Ok((data, (self.0.axo_buffer_get_byte_size)(buffer.ptr), (self.0.axo_buffer_get_width)(buffer.ptr), (self.0.axo_buffer_get_height)(buffer.ptr)))
        }
    }
}
