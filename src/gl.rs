//! The camera's GPU through EGL and OpenGL ES 3 (libEGL.so.1, libGLESv2.so.2), opened at run time.
//!
//! The context has no window: it is made current on a 1 x 1 pbuffer, and every frame is rendered
//! into a framebuffer whose colour attachment is an overlay buffer imported as a dma-buf
//! (EGL_EXT_image_dma_buf_import), the way Axis' axoverlay2-skia example does it.
//!
//! A context belongs to the thread that created it: create, use and drop a `Gl` on one thread.

use crate::axo::Format;
use crate::library;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};

pub type Ptr = *mut c_void;

library! {
    Egl {
        fn eglGetDisplay(Ptr) -> Ptr;
        fn eglInitialize(Ptr, *mut c_int, *mut c_int) -> c_uint;
        fn eglBindAPI(c_uint) -> c_uint;
        fn eglChooseConfig(Ptr, *const c_int, *mut Ptr, c_int, *mut c_int) -> c_uint;
        fn eglCreateContext(Ptr, Ptr, Ptr, *const c_int) -> Ptr;
        fn eglCreatePbufferSurface(Ptr, Ptr, *const c_int) -> Ptr;
        fn eglMakeCurrent(Ptr, Ptr, Ptr, Ptr) -> c_uint;
        fn eglDestroyContext(Ptr, Ptr) -> c_uint;
        fn eglDestroySurface(Ptr, Ptr) -> c_uint;
        fn eglGetError() -> c_int;
        fn eglQueryString(Ptr, c_int) -> *const c_char;
        fn eglGetProcAddress(*const c_char) -> Ptr;
    }
}

library! {
    Gles {
        fn glGetString(c_uint) -> *const c_char;
        fn glGetStringi(c_uint, c_uint) -> *const c_char;
        fn glGetIntegerv(c_uint, *mut c_int);
        fn glGetError() -> c_uint;
        fn glGenTextures(c_int, *mut c_uint);
        fn glBindTexture(c_uint, c_uint);
        fn glActiveTexture(c_uint);
        fn glTexParameteri(c_uint, c_uint, c_int);
        fn glTexImage2D(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void);
        fn glTexSubImage2D(c_uint, c_int, c_int, c_int, c_int, c_int, c_uint, c_uint, *const c_void);
        fn glPixelStorei(c_uint, c_int);
        fn glDeleteTextures(c_int, *const c_uint);
        fn glGenFramebuffers(c_int, *mut c_uint);
        fn glBindFramebuffer(c_uint, c_uint);
        fn glFramebufferTexture2D(c_uint, c_uint, c_uint, c_uint, c_int);
        fn glCheckFramebufferStatus(c_uint) -> c_uint;
        fn glDeleteFramebuffers(c_int, *const c_uint);
        fn glViewport(c_int, c_int, c_int, c_int);
        fn glScissor(c_int, c_int, c_int, c_int);
        fn glEnable(c_uint);
        fn glDisable(c_uint);
        fn glClearColor(f32, f32, f32, f32);
        fn glClear(c_uint);
        fn glCreateShader(c_uint) -> c_uint;
        fn glShaderSource(c_uint, c_int, *const *const c_char, *const c_int);
        fn glCompileShader(c_uint);
        fn glGetShaderiv(c_uint, c_uint, *mut c_int);
        fn glGetShaderInfoLog(c_uint, c_int, *mut c_int, *mut c_char);
        fn glDeleteShader(c_uint);
        fn glCreateProgram() -> c_uint;
        fn glAttachShader(c_uint, c_uint);
        fn glBindAttribLocation(c_uint, c_uint, *const c_char);
        fn glLinkProgram(c_uint);
        fn glGetProgramiv(c_uint, c_uint, *mut c_int);
        fn glGetProgramInfoLog(c_uint, c_int, *mut c_int, *mut c_char);
        fn glUseProgram(c_uint);
        fn glGetUniformLocation(c_uint, *const c_char) -> c_int;
        fn glUniform1f(c_int, f32);
        fn glUniform1i(c_int, c_int);
        fn glGenBuffers(c_int, *mut c_uint);
        fn glBindBuffer(c_uint, c_uint);
        fn glBufferData(c_uint, isize, *const c_void, c_uint);
        fn glVertexAttribPointer(c_uint, c_int, c_uint, u8, c_int, *const c_void);
        fn glEnableVertexAttribArray(c_uint);
        fn glDrawArrays(c_uint, c_int, c_int);
        fn glFinish();
    }
}

const EGL_OPENGL_ES_API: c_uint = 0x30A0;
const EGL_SURFACE_TYPE: c_int = 0x3033;
const EGL_PBUFFER_BIT: c_int = 0x0001;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_ES3_BIT: c_int = 0x0040;
const EGL_NONE: c_int = 0x3038;
const EGL_CONTEXT_CLIENT_VERSION: c_int = 0x3098;
const EGL_WIDTH: c_int = 0x3057;
const EGL_HEIGHT: c_int = 0x3056;
const EGL_VENDOR: c_int = 0x3053;
const EGL_VERSION: c_int = 0x3054;
const EGL_EXTENSIONS: c_int = 0x3055;
const EGL_CLIENT_APIS: c_int = 0x308D;
const EGL_LINUX_DMA_BUF_EXT: c_uint = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: c_int = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: c_int = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: c_int = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: c_int = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: c_int = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: c_int = 0x3444;

pub const VENDOR: c_uint = 0x1F00;
pub const RENDERER: c_uint = 0x1F01;
pub const VERSION: c_uint = 0x1F02;
pub const EXTENSIONS: c_uint = 0x1F03;
pub const SHADING_LANGUAGE_VERSION: c_uint = 0x8B8C;
pub const NUM_EXTENSIONS: c_uint = 0x821D;
pub const MAX_TEXTURE_SIZE: c_uint = 0x0D33;
pub const MAX_RENDERBUFFER_SIZE: c_uint = 0x84E8;
pub const NUM_COMPRESSED_TEXTURE_FORMATS: c_uint = 0x86A2;
pub const COMPRESSED_TEXTURE_FORMATS: c_uint = 0x86A3;
pub const UNPACK_ROW_LENGTH: c_uint = 0x0CF2;
pub const TEXTURE_2D: c_uint = 0x0DE1;
pub const TEXTURE0: c_uint = 0x84C0;
pub const TEXTURE_MAG_FILTER: c_uint = 0x2800;
pub const TEXTURE_MIN_FILTER: c_uint = 0x2801;
pub const TEXTURE_WRAP_S: c_uint = 0x2802;
pub const TEXTURE_WRAP_T: c_uint = 0x2803;
pub const LINEAR: c_int = 0x2601;
pub const CLAMP_TO_EDGE: c_int = 0x812F;
pub const RGBA: c_uint = 0x1908;
pub const RGBA8: c_uint = 0x8058;
pub const RED: c_uint = 0x1903;
pub const R8: c_uint = 0x8229;
pub const RG: c_uint = 0x8227;
pub const RG8: c_uint = 0x822B;
pub const UNSIGNED_BYTE: c_uint = 0x1401;
pub const UNPACK_ALIGNMENT: c_uint = 0x0CF5;
pub const FRAMEBUFFER: c_uint = 0x8D40;
pub const COLOR_ATTACHMENT0: c_uint = 0x8CE0;
pub const FRAMEBUFFER_COMPLETE: c_uint = 0x8CD5;
pub const COLOR_BUFFER_BIT: c_uint = 0x4000;
pub const SCISSOR_TEST: c_uint = 0x0C11;
pub const VERTEX_SHADER: c_uint = 0x8B31;
pub const FRAGMENT_SHADER: c_uint = 0x8B30;
pub const COMPILE_STATUS: c_uint = 0x8B81;
pub const LINK_STATUS: c_uint = 0x8B82;
pub const ARRAY_BUFFER: c_uint = 0x8892;
pub const STATIC_DRAW: c_uint = 0x88E4;
pub const FLOAT: c_uint = 0x1406;
pub const TRIANGLE_STRIP: c_uint = 0x0005;

type CreateImage = unsafe extern "C" fn(Ptr, Ptr, c_uint, Ptr, *const c_int) -> Ptr;
type DestroyImage = unsafe extern "C" fn(Ptr, Ptr) -> c_uint;
type ImageTargetTexture = unsafe extern "C" fn(c_uint, Ptr);

pub struct Gl {
    pub egl: Egl,
    pub gl: Gles,
    display: Ptr,
    context: Ptr,
    surface: Ptr,
    create_image: Option<CreateImage>,
    destroy_image: Option<DestroyImage>,
    image_target_texture: Option<ImageTargetTexture>,
}

/// An overlay buffer as a render target: the dma-buf as an EGL image, a texture of it, and a
/// framebuffer with that texture as its colour.
pub struct Target {
    image: Ptr,
    texture: c_uint,
    pub framebuffer: c_uint,
}

impl Gl {
    /// Creates an OpenGL ES 3 context and makes it current on this thread.
    pub fn new() -> Result<Gl, String> {
        let egl = Egl::open("libEGL.so.1")?;
        let gl = Gles::open("libGLESv2.so.2")?;
        unsafe {
            let fail = |what: &str| format!("EGL: {what} failed (error 0x{:04x})", (egl.eglGetError)());
            let display = (egl.eglGetDisplay)(std::ptr::null_mut());
            if display.is_null() {
                return Err(fail("eglGetDisplay"));
            }
            // The display stays initialized for the life of the process; EGL counts nothing here.
            if (egl.eglInitialize)(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                return Err(fail("eglInitialize"));
            }
            if (egl.eglBindAPI)(EGL_OPENGL_ES_API) == 0 {
                return Err(fail("eglBindAPI"));
            }
            let config_attribs = [EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT, EGL_NONE];
            let mut config: Ptr = std::ptr::null_mut();
            let mut count = 0;
            if (egl.eglChooseConfig)(display, config_attribs.as_ptr(), &mut config, 1, &mut count) == 0 || count < 1 {
                return Err(fail("eglChooseConfig (OpenGL ES 3 with a pbuffer)"));
            }
            let context_attribs = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            let context = (egl.eglCreateContext)(display, config, std::ptr::null_mut(), context_attribs.as_ptr());
            if context.is_null() {
                return Err(fail("eglCreateContext"));
            }
            let surface_attribs = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            let surface = (egl.eglCreatePbufferSurface)(display, config, surface_attribs.as_ptr());
            if surface.is_null() {
                let e = fail("eglCreatePbufferSurface");
                (egl.eglDestroyContext)(display, context);
                return Err(e);
            }
            if (egl.eglMakeCurrent)(display, surface, surface, context) == 0 {
                let e = fail("eglMakeCurrent");
                (egl.eglDestroySurface)(display, surface);
                (egl.eglDestroyContext)(display, context);
                return Err(e);
            }
            let proc = |name: &CStr| (egl.eglGetProcAddress)(name.as_ptr());
            let create_image = proc(c"eglCreateImageKHR");
            let destroy_image = proc(c"eglDestroyImageKHR");
            let image_target_texture = proc(c"glEGLImageTargetTexture2DOES");
            Ok(Gl {
                create_image: (!create_image.is_null()).then(|| std::mem::transmute::<Ptr, CreateImage>(create_image)),
                destroy_image: (!destroy_image.is_null()).then(|| std::mem::transmute::<Ptr, DestroyImage>(destroy_image)),
                image_target_texture: (!image_target_texture.is_null()).then(|| std::mem::transmute::<Ptr, ImageTargetTexture>(image_target_texture)),
                egl,
                gl,
                display,
                context,
                surface,
            })
        }
    }

    pub fn egl_string(&self, name: c_int) -> String {
        unsafe { text((self.egl.eglQueryString)(self.display, name)) }
    }

    pub fn string(&self, name: c_uint) -> String {
        unsafe { text((self.gl.glGetString)(name)) }
    }

    pub fn integer(&self, name: c_uint) -> i32 {
        let mut value = [0 as c_int; 4];
        unsafe { (self.gl.glGetIntegerv)(name, value.as_mut_ptr()) };
        value[0]
    }

    pub fn extensions(&self) -> Vec<String> {
        let count = self.integer(NUM_EXTENSIONS).max(0) as c_uint;
        (0..count).map(|i| unsafe { text((self.gl.glGetStringi)(EXTENSIONS, i)) }).collect()
    }

    pub fn compressed_formats(&self) -> Vec<u32> {
        let count = self.integer(NUM_COMPRESSED_TEXTURE_FORMATS).max(0) as usize;
        let mut formats = vec![0 as c_int; count.max(1)];
        unsafe { (self.gl.glGetIntegerv)(COMPRESSED_TEXTURE_FORMATS, formats.as_mut_ptr()) };
        formats.truncate(count);
        formats.into_iter().map(|f| f as u32).collect()
    }

    /// The first pending OpenGL error, as an Err that names what was being done.
    pub fn check(&self, what: &str) -> Result<(), String> {
        let code = unsafe { (self.gl.glGetError)() };
        if code == 0 {
            return Ok(());
        }
        // Empty the queue, so the next check reports its own error.
        while unsafe { (self.gl.glGetError)() } != 0 {}
        Err(format!("OpenGL: {what} failed (error 0x{code:04x})"))
    }

    /// Imports an overlay buffer (a dma-buf of `width` x `height` pixels, 4 bytes each) as a render target.
    pub fn target(&self, fd: i32, width: u32, height: u32, format: Format) -> Result<Target, String> {
        let (Some(create_image), Some(image_target_texture)) = (self.create_image, self.image_target_texture) else {
            return Err("The GPU driver has no eglCreateImageKHR or glEGLImageTargetTexture2DOES".into());
        };
        unsafe {
            let attribs = [
                EGL_WIDTH, width as c_int,
                EGL_HEIGHT, height as c_int,
                EGL_LINUX_DRM_FOURCC_EXT, format.fourcc as c_int,
                EGL_DMA_BUF_PLANE0_FD_EXT, fd,
                EGL_DMA_BUF_PLANE0_OFFSET_EXT, 0,
                EGL_DMA_BUF_PLANE0_PITCH_EXT, (width * 4) as c_int,
                EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, (format.modifier & 0xffff_ffff) as u32 as c_int,
                EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, (format.modifier >> 32) as u32 as c_int,
                EGL_NONE,
            ];
            let image = create_image(self.display, std::ptr::null_mut(), EGL_LINUX_DMA_BUF_EXT, std::ptr::null_mut(), attribs.as_ptr());
            if image.is_null() {
                return Err(format!(
                    "EGL: importing the overlay buffer failed (error 0x{:04x}, {}x{}, format {} modifier 0x{:x})",
                    (self.egl.eglGetError)(), width, height, format.fourcc_text(), format.modifier
                ));
            }
            let mut target = Target { image, texture: 0, framebuffer: 0 };
            let g = &self.gl;
            (g.glGenTextures)(1, &mut target.texture);
            (g.glBindTexture)(TEXTURE_2D, target.texture);
            image_target_texture(TEXTURE_2D, image);
            let bound = self.check("glEGLImageTargetTexture2DOES");
            (g.glBindTexture)(TEXTURE_2D, 0);
            (g.glGenFramebuffers)(1, &mut target.framebuffer);
            (g.glBindFramebuffer)(FRAMEBUFFER, target.framebuffer);
            (g.glFramebufferTexture2D)(FRAMEBUFFER, COLOR_ATTACHMENT0, TEXTURE_2D, target.texture, 0);
            let status = (g.glCheckFramebufferStatus)(FRAMEBUFFER);
            let result = bound.and_then(|_| if status == FRAMEBUFFER_COMPLETE { Ok(()) } else { Err(format!("OpenGL: the overlay buffer is not a complete framebuffer (status 0x{status:04x})")) });
            if let Err(e) = result {
                self.release(target);
                return Err(e);
            }
            Ok(target)
        }
    }

    pub fn release(&self, target: Target) {
        unsafe {
            (self.gl.glBindFramebuffer)(FRAMEBUFFER, 0);
            if target.framebuffer != 0 {
                (self.gl.glDeleteFramebuffers)(1, &target.framebuffer);
            }
            if target.texture != 0 {
                (self.gl.glDeleteTextures)(1, &target.texture);
            }
            if let Some(destroy_image) = self.destroy_image {
                destroy_image(self.display, target.image);
            }
        }
    }

    /// Compiles and links a program. The vertex attribute `pos` is at location 0.
    pub fn program(&self, vertex: &str, fragment: &str) -> Result<c_uint, String> {
        unsafe {
            let g = &self.gl;
            let vs = self.shader(VERTEX_SHADER, vertex)?;
            let fs = self.shader(FRAGMENT_SHADER, fragment)?;
            let program = (g.glCreateProgram)();
            (g.glAttachShader)(program, vs);
            (g.glAttachShader)(program, fs);
            (g.glBindAttribLocation)(program, 0, c"pos".as_ptr());
            (g.glLinkProgram)(program);
            (g.glDeleteShader)(vs);
            (g.glDeleteShader)(fs);
            let mut ok = 0;
            (g.glGetProgramiv)(program, LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 1024];
                let mut length = 0;
                (g.glGetProgramInfoLog)(program, log.len() as c_int, &mut length, log.as_mut_ptr() as *mut c_char);
                return Err(format!("OpenGL: linking failed: {}", String::from_utf8_lossy(&log[..length.max(0) as usize])));
            }
            Ok(program)
        }
    }

    unsafe fn shader(&self, kind: c_uint, source: &str) -> Result<c_uint, String> {
        let g = &self.gl;
        let shader = (g.glCreateShader)(kind);
        let text = CString::new(source).map_err(|_| "shader source with a zero byte".to_string())?;
        let pointer = text.as_ptr();
        (g.glShaderSource)(shader, 1, &pointer, std::ptr::null());
        (g.glCompileShader)(shader);
        let mut ok = 0;
        (g.glGetShaderiv)(shader, COMPILE_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0u8; 1024];
            let mut length = 0;
            (g.glGetShaderInfoLog)(shader, log.len() as c_int, &mut length, log.as_mut_ptr() as *mut c_char);
            return Err(format!("OpenGL: a shader does not compile: {}", String::from_utf8_lossy(&log[..length.max(0) as usize])));
        }
        Ok(shader)
    }

    pub fn uniform(&self, program: c_uint, name: &CStr) -> c_int {
        unsafe { (self.gl.glGetUniformLocation)(program, name.as_ptr()) }
    }

    pub fn egl_vendor(&self) -> String {
        self.egl_string(EGL_VENDOR)
    }
    pub fn egl_version(&self) -> String {
        self.egl_string(EGL_VERSION)
    }
    pub fn egl_apis(&self) -> String {
        self.egl_string(EGL_CLIENT_APIS)
    }
    pub fn egl_extensions(&self) -> Vec<String> {
        self.egl_string(EGL_EXTENSIONS).split_whitespace().map(str::to_string).collect()
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        unsafe {
            (self.egl.eglMakeCurrent)(self.display, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
            (self.egl.eglDestroySurface)(self.display, self.surface);
            (self.egl.eglDestroyContext)(self.display, self.context);
        }
    }
}

unsafe fn text(pointer: *const c_char) -> String {
    if pointer.is_null() {
        String::new()
    } else {
        CStr::from_ptr(pointer).to_string_lossy().into_owned()
    }
}

/// The name of a compressed texture format, where it is one of the well-known families.
pub fn compressed_name(format: u32) -> String {
    let name = match format {
        0x8D64 => "ETC1_RGB8",
        0x9270 => "EAC_R11",
        0x9271 => "EAC_SIGNED_R11",
        0x9272 => "EAC_RG11",
        0x9273 => "EAC_SIGNED_RG11",
        0x9274 => "ETC2_RGB8",
        0x9275 => "ETC2_SRGB8",
        0x9276 => "ETC2_RGB8_PUNCHTHROUGH_ALPHA1",
        0x9277 => "ETC2_SRGB8_PUNCHTHROUGH_ALPHA1",
        0x9278 => "ETC2_RGBA8_EAC",
        0x9279 => "ETC2_SRGB8_ALPHA8_EAC",
        0x83F0 => "S3TC_DXT1_RGB",
        0x83F1 => "S3TC_DXT1_RGBA",
        0x83F2 => "S3TC_DXT3_RGBA",
        0x83F3 => "S3TC_DXT5_RGBA",
        0x8DBB => "RGTC1_RED",
        0x8DBC => "RGTC1_SIGNED_RED",
        0x8DBD => "RGTC2_RG",
        0x8DBE => "RGTC2_SIGNED_RG",
        0x8E8C => "BPTC_RGBA",
        0x8E8D => "BPTC_SRGB_ALPHA",
        0x8E8E => "BPTC_RGB_SIGNED_FLOAT",
        0x8E8F => "BPTC_RGB_UNSIGNED_FLOAT",
        0x8C00 => "PVRTC_RGB_4BPP",
        0x8C01 => "PVRTC_RGB_2BPP",
        0x8C02 => "PVRTC_RGBA_4BPP",
        0x8C03 => "PVRTC_RGBA_2BPP",
        0x8B90..=0x8B99 => "PALETTED (OES_compressed_paletted_texture)",
        0x93B0..=0x93BD => {
            const BLOCKS: [&str; 14] = ["4x4", "5x4", "5x5", "6x5", "6x6", "8x5", "8x6", "8x8", "10x5", "10x6", "10x8", "10x10", "12x10", "12x12"];
            return format!("ASTC_{}", BLOCKS[(format - 0x93B0) as usize]);
        }
        0x93D0..=0x93DD => {
            const BLOCKS: [&str; 14] = ["4x4", "5x4", "5x5", "6x5", "6x6", "8x5", "8x6", "8x8", "10x5", "10x6", "10x8", "10x10", "12x10", "12x12"];
            return format!("ASTC_SRGB8_ALPHA8_{}", BLOCKS[(format - 0x93D0) as usize]);
        }
        _ => return format!("0x{format:04X}"),
    };
    name.to_string()
}
