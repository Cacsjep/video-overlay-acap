//! E3: what the GPU of this device can do, as one JSON object. Collected on a thread of its own,
//! because an OpenGL context belongs to its thread.

use overlaycore::axo::{self, Axo};
use overlaycore::gl::{self, Gl};
use overlaycore::json;
use overlaycore::library;
use overlaycore::sys;
use std::ffi::c_void;

type Ptr = *mut c_void;

library! {
    OpenCl {
        fn clGetPlatformIDs(u32, *mut Ptr, *mut u32) -> i32;
        fn clGetPlatformInfo(Ptr, u32, usize, *mut c_void, *mut usize) -> i32;
        fn clGetDeviceIDs(Ptr, u64, u32, *mut Ptr, *mut u32) -> i32;
        fn clGetDeviceInfo(Ptr, u32, usize, *mut c_void, *mut usize) -> i32;
    }
}

const CL_PLATFORM_VERSION: u32 = 0x0901;
const CL_PLATFORM_NAME: u32 = 0x0902;
const CL_PLATFORM_VENDOR: u32 = 0x0903;
const CL_DEVICE_NAME: u32 = 0x102B;
const CL_DEVICE_VERSION: u32 = 0x102F;
const CL_DEVICE_TYPE_ALL: u64 = 0xFFFF_FFFF;

pub fn collect(axo: Result<&Axo, &str>) -> String {
    let overlay = match axo {
        Ok(axo) => {
            let format = |flags| match axo.suggest(flags) {
                Ok(f) => format!("{{\"fourcc\":{},\"modifier\":{}}}", json::string(&f.fourcc_text()), json::string(&format!("0x{:x}", f.modifier))),
                Err(e) => format!("{{\"error\":{}}}", json::string(&e.to_string())),
            };
            format!(
                "{{\"available\":true,\"dmaBuf\":{},\"formatCpu\":{},\"formatGpu\":{},\"formatGpuCompressed\":{}}}",
                axo.dma_buf_supported(), format(axo::FLAGS_NONE), format(axo::FLAGS_GPU), format(axo::FLAGS_GPU | axo::FLAGS_COMPRESSED)
            )
        }
        Err(e) => format!("{{\"available\":false,\"error\":{}}}", json::string(e)),
    };
    let gpu = match Gl::new() {
        Ok(gl) => {
            let compressed: Vec<String> = gl.compressed_formats().into_iter().map(gl::compressed_name).collect();
            format!(
                "{{\"available\":true,\"vendor\":{},\"renderer\":{},\"version\":{},\"shadingLanguage\":{},\"maxTextureSize\":{},\"maxRenderbufferSize\":{},\"compressedFormats\":{},\"extensions\":{},\"eglVendor\":{},\"eglVersion\":{},\"eglApis\":{},\"eglExtensions\":{}}}",
                json::string(&gl.string(gl::VENDOR)), json::string(&gl.string(gl::RENDERER)), json::string(&gl.string(gl::VERSION)),
                json::string(&gl.string(gl::SHADING_LANGUAGE_VERSION)), gl.integer(gl::MAX_TEXTURE_SIZE), gl.integer(gl::MAX_RENDERBUFFER_SIZE),
                json::strings(&compressed), json::strings(&gl.extensions()),
                json::string(&gl.egl_vendor()), json::string(&gl.egl_version()), json::string(&gl.egl_apis()), json::strings(&gl.egl_extensions())
            )
        }
        Err(e) => format!("{{\"available\":false,\"error\":{}}}", json::string(&e)),
    };
    let temperatures: Vec<String> = sys::temperature_sources()
        .iter()
        .map(|(name, file)| format!("{{\"name\":{},\"file\":{},\"value\":{}}}", json::string(name), json::string(file), json::option(sys::read_temperature(file), 1)))
        .collect();
    format!(
        "{{\"overlay\":{overlay},\"gpu\":{gpu},\"opencl\":{},\"cores\":{},\"cpu\":{},\"temperatures\":[{}]}}",
        opencl(), sys::cores(), json::string(&cpu_model()), temperatures.join(",")
    )
}

fn opencl() -> String {
    let lib = match OpenCl::open("libOpenCL.so.1") {
        Ok(lib) => lib,
        Err(e) => return format!("{{\"available\":false,\"error\":{}}}", json::string(&e)),
    };
    unsafe {
        let mut platforms = [std::ptr::null_mut(); 4];
        let mut count = 0u32;
        let code = (lib.clGetPlatformIDs)(platforms.len() as u32, platforms.as_mut_ptr(), &mut count);
        if code != 0 || count == 0 {
            return format!("{{\"available\":false,\"error\":{}}}", json::string(&format!("clGetPlatformIDs gave error {code} and {count} platforms")));
        }
        let platform = platforms[0];
        let info = |what: u32| {
            let mut text = vec![0u8; 256];
            let mut length = 0usize;
            (lib.clGetPlatformInfo)(platform, what, text.len(), text.as_mut_ptr() as *mut c_void, &mut length);
            String::from_utf8_lossy(&text[..length.min(text.len())]).trim_end_matches('\0').to_string()
        };
        let mut devices = [std::ptr::null_mut(); 4];
        let mut device_count = 0u32;
        (lib.clGetDeviceIDs)(platform, CL_DEVICE_TYPE_ALL, devices.len() as u32, devices.as_mut_ptr(), &mut device_count);
        let list: Vec<String> = devices[..(device_count as usize).min(devices.len())]
            .iter()
            .map(|device| {
                let info = |what: u32| {
                    let mut text = vec![0u8; 256];
                    let mut length = 0usize;
                    (lib.clGetDeviceInfo)(*device, what, text.len(), text.as_mut_ptr() as *mut c_void, &mut length);
                    String::from_utf8_lossy(&text[..length.min(text.len())]).trim_end_matches('\0').to_string()
                };
                format!("{{\"name\":{},\"version\":{}}}", json::string(&info(CL_DEVICE_NAME)), json::string(&info(CL_DEVICE_VERSION)))
            })
            .collect();
        format!(
            "{{\"available\":true,\"platform\":{},\"vendor\":{},\"version\":{},\"devices\":[{}]}}",
            json::string(&info(CL_PLATFORM_NAME)), json::string(&info(CL_PLATFORM_VENDOR)), json::string(&info(CL_PLATFORM_VERSION)), list.join(",")
        )
    }
}

/// The processor as /proc/cpuinfo names it (implementer and part of the first core).
fn cpu_model() -> String {
    let Ok(info) = std::fs::read_to_string("/proc/cpuinfo") else { return String::new() };
    let field = |name: &str| info.lines().find(|l| l.starts_with(name)).and_then(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string());
    if let Some(model) = field("model name") {
        return model;
    }
    match (field("CPU implementer"), field("CPU part")) {
        (Some(implementer), Some(part)) => format!("implementer {implementer} part {part}"),
        _ => String::new(),
    }
}
