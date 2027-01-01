//! OpenGL ES 3.0 compositor and presenter for Android TV (MIN_SDK = 28) and
//! headless Mesa EGL/GLES3 parity testing on Linux.
//!
//! Port of `platforms/android/jni/gl_renderer.c` and `platforms/android/jni/gl_renderer.h`.
//! Owns EGL/GLES3 state exclusively on the game worker thread, composites
//! sprites into a top-down RGBA8 scene FBO, caches decoded sprite textures in
//! VRAM with LRU eviction, and presents with hardware scaling + GPU cursor overlay.

#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    clippy::missing_safety_doc,
    clippy::too_many_arguments
)]

use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
use core::mem::{size_of, zeroed};
use core::ptr::{null, null_mut};
use director64_runtime::c_abi::{
    wc_gpu_bitmap_t, wc_gpu_cursor_t, wc_gpu_t, wc_gpu_video_yuv_t,
};

// ---- EGL / GLES3 types & constants ----

pub type EGLBoolean = c_uint;
pub type EGLint = i32;
pub type EGLenum = c_uint;
pub type EGLAttrib = isize;
pub type EGLDisplay = *mut c_void;
pub type EGLConfig = *mut c_void;
pub type EGLContext = *mut c_void;
pub type EGLSurface = *mut c_void;
pub type EGLNativeDisplayType = *mut c_void;
pub type EGLNativeWindowType = *mut c_void;

pub type GLenum = c_uint;
pub type GLboolean = u8;
pub type GLbitfield = c_uint;
pub type GLint = c_int;
pub type GLsizei = c_int;
pub type GLuint = c_uint;
pub type GLfloat = f32;
pub type GLchar = c_char;

#[cfg(any(target_os = "android", feature = "gl-headless"))]
#[repr(C)]
pub struct ANativeWindow {
    _unused: [u8; 0],
}

#[cfg(all(not(target_os = "android"), not(feature = "gl-headless")))]
#[repr(C)]
pub struct ANativeWindow {
    pub refs: c_uint,
}

const EGL_FALSE: EGLBoolean = 0;
const EGL_TRUE: EGLBoolean = 1;
const EGL_DEFAULT_DISPLAY: EGLNativeDisplayType = null_mut();
const EGL_NO_DISPLAY: EGLDisplay = null_mut();
const EGL_NO_CONTEXT: EGLContext = null_mut();
const EGL_NO_SURFACE: EGLSurface = null_mut();

const EGL_SUCCESS: EGLint = 0x3000;
const EGL_BAD_NATIVE_WINDOW: EGLint = 0x300B;
const EGL_BAD_SURFACE: EGLint = 0x300D;
const EGL_CONTEXT_LOST: EGLint = 0x300E;

const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_NONE: EGLint = 0x3038;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_HEIGHT: EGLint = 0x3056;
const EGL_WIDTH: EGLint = 0x3057;
const EGL_PBUFFER_BIT: EGLint = 0x0001;
const EGL_WINDOW_BIT: EGLint = 0x0004;
const EGL_OPENGL_ES3_BIT: EGLint = 0x0040;
const EGL_CONTEXT_CLIENT_VERSION: EGLint = 0x3098;
const EGL_PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;

const GL_FALSE: GLint = 0;
const GL_TRUE: GLint = 1;
const GL_ZERO: GLenum = 0;
const GL_ONE: GLenum = 1;
const GL_TRIANGLES: GLenum = 0x0004;
const GL_SRC_ALPHA: GLenum = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: GLenum = 0x0303;
const GL_CULL_FACE: GLenum = 0x0B44;
const GL_DEPTH_TEST: GLenum = 0x0B71;
const GL_BLEND: GLenum = 0x0BE2;
const GL_SCISSOR_TEST: GLenum = 0x0C11;
const GL_UNPACK_ROW_LENGTH: GLenum = 0x0CF2;
const GL_UNPACK_ALIGNMENT: GLenum = 0x0CF5;
const GL_PACK_ROW_LENGTH: GLenum = 0x0D02;
const GL_PACK_ALIGNMENT: GLenum = 0x0D05;
const GL_MAX_TEXTURE_SIZE: GLenum = 0x0D33;
const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_RED: GLenum = 0x1903;
const GL_RGBA: GLenum = 0x1908;
const GL_R8: GLint = 0x8229;
const GL_NEAREST: GLenum = 0x2600;
const GL_LINEAR: GLenum = 0x2601;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;
const GL_COLOR_BUFFER_BIT: GLbitfield = 0x00004000;
const GL_FUNC_ADD: GLenum = 0x8006;
const GL_RGBA8: GLint = 0x8058;
const GL_CLAMP_TO_EDGE: GLint = 0x812F;
const GL_TEXTURE0: GLenum = 0x84C0;
const GL_TEXTURE1: GLenum = 0x84C1;
const GL_TEXTURE2: GLenum = 0x84C2;
const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;
const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
const GL_FRAMEBUFFER: GLenum = 0x8D40;

const ANDROID_LOG_INFO: c_int = 4;

// ---- EGL / GLES3 platform bindings (Android, Headless Mesa, or Host Mock) ----

#[cfg(any(target_os = "android", feature = "gl-headless"))]
mod gl_sys {
    use super::*;

    #[cfg(target_os = "android")]
    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_print(
            prio: c_int,
            tag: *const c_char,
            fmt: *const c_char,
            ...
        ) -> c_int;
    }

    #[cfg(target_os = "android")]
    #[link(name = "android")]
    unsafe extern "C" {
        pub fn ANativeWindow_acquire(window: *mut ANativeWindow);
        pub fn ANativeWindow_release(window: *mut ANativeWindow);
    }

    #[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
    pub unsafe fn ANativeWindow_acquire(_window: *mut ANativeWindow) {}

    #[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
    pub unsafe fn ANativeWindow_release(_window: *mut ANativeWindow) {}

    #[cfg(target_os = "android")]
    pub fn log_info(msg: &str) {
        let mut buf = [0u8; 640];
        let n = msg.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
        buf[n] = 0;
        unsafe {
            __android_log_print(
                ANDROID_LOG_INFO,
                c"director64".as_ptr(),
                c"%s".as_ptr(),
                buf.as_ptr() as *const c_char,
            );
        }
    }

    #[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
    pub fn log_info(msg: &str) {
        eprintln!("director64-gl: {msg}");
    }

    #[link(name = "EGL")]
    unsafe extern "C" {
        #[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
        pub fn eglGetPlatformDisplay(
            platform: EGLenum,
            native_display: *mut c_void,
            attrib_list: *const EGLAttrib,
        ) -> EGLDisplay;
        pub fn eglGetDisplay(display_id: EGLNativeDisplayType) -> EGLDisplay;
        pub fn eglInitialize(dpy: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
        pub fn eglTerminate(dpy: EGLDisplay) -> EGLBoolean;
        pub fn eglGetError() -> EGLint;
        pub fn eglChooseConfig(
            dpy: EGLDisplay,
            attrib_list: *const EGLint,
            configs: *mut EGLConfig,
            config_size: EGLint,
            num_config: *mut EGLint,
        ) -> EGLBoolean;
        pub fn eglCreateContext(
            dpy: EGLDisplay,
            config: EGLConfig,
            share_context: EGLContext,
            attrib_list: *const EGLint,
        ) -> EGLContext;
        pub fn eglDestroyContext(dpy: EGLDisplay, ctx: EGLContext) -> EGLBoolean;
        pub fn eglCreateWindowSurface(
            dpy: EGLDisplay,
            config: EGLConfig,
            win: EGLNativeWindowType,
            attrib_list: *const EGLint,
        ) -> EGLSurface;
        pub fn eglCreatePbufferSurface(
            dpy: EGLDisplay,
            config: EGLConfig,
            attrib_list: *const EGLint,
        ) -> EGLSurface;
        pub fn eglDestroySurface(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
        pub fn eglMakeCurrent(
            dpy: EGLDisplay,
            draw: EGLSurface,
            read: EGLSurface,
            ctx: EGLContext,
        ) -> EGLBoolean;
        pub fn eglGetCurrentContext() -> EGLContext;
        pub fn eglQuerySurface(
            dpy: EGLDisplay,
            surface: EGLSurface,
            attribute: EGLint,
            value: *mut EGLint,
        ) -> EGLBoolean;
        pub fn eglSwapInterval(dpy: EGLDisplay, interval: EGLint) -> EGLBoolean;
        pub fn eglSwapBuffers(dpy: EGLDisplay, surface: EGLSurface) -> EGLBoolean;
    }

    #[cfg_attr(target_os = "android", link(name = "GLESv3"))]
    #[cfg_attr(
        all(not(target_os = "android"), feature = "gl-headless"),
        link(name = "GLESv2")
    )]
    unsafe extern "C" {
        pub fn glActiveTexture(texture: GLenum);
        pub fn glAttachShader(program: GLuint, shader: GLuint);
        pub fn glBindFramebuffer(target: GLenum, framebuffer: GLuint);
        pub fn glBindTexture(target: GLenum, texture: GLuint);
        pub fn glBindVertexArray(array: GLuint);
        pub fn glBlendEquation(mode: GLenum);
        pub fn glBlendFuncSeparate(
            sfactor_rgb: GLenum,
            dfactor_rgb: GLenum,
            sfactor_alpha: GLenum,
            dfactor_alpha: GLenum,
        );
        pub fn glCheckFramebufferStatus(target: GLenum) -> GLenum;
        pub fn glClear(mask: GLbitfield);
        pub fn glClearColor(red: GLfloat, green: GLfloat, blue: GLfloat, alpha: GLfloat);
        pub fn glCompileShader(shader: GLuint);
        pub fn glCreateProgram() -> GLuint;
        pub fn glCreateShader(r#type: GLenum) -> GLuint;
        pub fn glDeleteFramebuffers(n: GLsizei, framebuffers: *const GLuint);
        pub fn glDeleteProgram(program: GLuint);
        pub fn glDeleteShader(shader: GLuint);
        pub fn glDeleteTextures(n: GLsizei, textures: *const GLuint);
        pub fn glDeleteVertexArrays(n: GLsizei, arrays: *const GLuint);
        pub fn glDisable(cap: GLenum);
        pub fn glDrawArrays(mode: GLenum, first: GLint, count: GLsizei);
        pub fn glEnable(cap: GLenum);
        pub fn glFramebufferTexture2D(
            target: GLenum,
            attachment: GLenum,
            textarget: GLenum,
            texture: GLuint,
            level: GLint,
        );
        pub fn glGenFramebuffers(n: GLsizei, framebuffers: *mut GLuint);
        pub fn glGenTextures(n: GLsizei, textures: *mut GLuint);
        pub fn glGenVertexArrays(n: GLsizei, arrays: *mut GLuint);
        pub fn glGetIntegerv(pname: GLenum, data: *mut GLint);
        pub fn glGetProgramInfoLog(
            program: GLuint,
            buf_size: GLsizei,
            length: *mut GLsizei,
            info_log: *mut GLchar,
        );
        pub fn glGetProgramiv(program: GLuint, pname: GLenum, params: *mut GLint);
        pub fn glGetShaderInfoLog(
            shader: GLuint,
            buf_size: GLsizei,
            length: *mut GLsizei,
            info_log: *mut GLchar,
        );
        pub fn glGetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint);
        pub fn glGetUniformLocation(program: GLuint, name: *const GLchar) -> GLint;
        pub fn glLinkProgram(program: GLuint);
        pub fn glPixelStorei(pname: GLenum, param: GLint);
        pub fn glReadPixels(
            x: GLint,
            y: GLint,
            width: GLsizei,
            height: GLsizei,
            format: GLenum,
            r#type: GLenum,
            pixels: *mut c_void,
        );
        pub fn glScissor(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
        pub fn glShaderSource(
            shader: GLuint,
            count: GLsizei,
            string: *const *const GLchar,
            length: *const GLint,
        );
        pub fn glTexImage2D(
            target: GLenum,
            level: GLint,
            internalformat: GLint,
            width: GLsizei,
            height: GLsizei,
            border: GLint,
            format: GLenum,
            r#type: GLenum,
            pixels: *const c_void,
        );
        pub fn glTexParameteri(target: GLenum, pname: GLenum, param: GLint);
        pub fn glCopyTexSubImage2D(
            target: GLenum, level: GLint, xoffset: GLint, yoffset: GLint,
            x: GLint, y: GLint, width: GLsizei, height: GLsizei,
        );
        pub fn glTexSubImage2D(
            target: GLenum,
            level: GLint,
            xoffset: GLint,
            yoffset: GLint,
            width: GLsizei,
            height: GLsizei,
            format: GLenum,
            r#type: GLenum,
            pixels: *const c_void,
        );
        pub fn glUniform1i(location: GLint, v0: GLint);
        pub fn glUniform1ui(location: GLint, v0: GLuint);
        pub fn glUniform2f(location: GLint, v0: GLfloat, v1: GLfloat);
        pub fn glUniform2fv(location: GLint, count: GLsizei, value: *const GLfloat);
        pub fn glUniform2i(location: GLint, v0: GLint, v1: GLint);
        pub fn glUniform4i(location: GLint, v0: GLint, v1: GLint, v2: GLint, v3: GLint);
        pub fn glUniform3ui(location: GLint, v0: GLuint, v1: GLuint, v2: GLuint);
        pub fn glUseProgram(program: GLuint);
        pub fn glViewport(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
    }
}

#[cfg(all(not(target_os = "android"), not(feature = "gl-headless")))]
mod gl_sys {
    use super::*;
    use std::sync::Mutex;

    pub struct MockGl {
        pub init_fail: c_int,
        pub swap_fail_err: EGLint,
        pub max_tex_size: GLint,
        pub surf_w: EGLint,
        pub surf_h: EGLint,
        pub current_ctx: usize,
        pub current_surf: usize,
        pub ctx_creates: c_uint,
        pub ctx_destroys: c_uint,
        pub win_surf_creates: c_uint,
        pub win_surf_destroys: c_uint,
        pub pbuf_creates: c_uint,
        pub pbuf_destroys: c_uint,
        pub swaps: c_uint,
        pub draw_calls: c_uint,
        pub clear_calls: c_uint,
        pub tex_creates: c_uint,
        pub tex_deletes: c_uint,
        pub tex_image_uploads: c_uint,
        pub tex_sub_uploads: c_uint,
        pub last_sub_x: GLint,
        pub last_sub_y: GLint,
        pub last_sub_w: GLsizei,
        pub last_sub_h: GLsizei,
        pub unpack_row_length: GLint,
        pub pack_row_length: GLint,
        pub next_id: GLuint,
        pub last_err: EGLint,
    }

    impl Default for MockGl {
        fn default() -> Self {
            Self {
                init_fail: 0,
                swap_fail_err: 0,
                max_tex_size: 2048,
                surf_w: 1920,
                surf_h: 1080,
                current_ctx: 0,
                current_surf: 0,
                ctx_creates: 0,
                ctx_destroys: 0,
                win_surf_creates: 0,
                win_surf_destroys: 0,
                pbuf_creates: 0,
                pbuf_destroys: 0,
                swaps: 0,
                draw_calls: 0,
                clear_calls: 0,
                tex_creates: 0,
                tex_deletes: 0,
                tex_image_uploads: 0,
                tex_sub_uploads: 0,
                last_sub_x: 0,
                last_sub_y: 0,
                last_sub_w: 0,
                last_sub_h: 0,
                unpack_row_length: 0,
                pack_row_length: 0,
                next_id: 1,
                last_err: EGL_SUCCESS,
            }
        }
    }

    pub static MOCK: Mutex<Option<MockGl>> = Mutex::new(None);

    pub fn with_mock<R>(f: impl FnOnce(&mut MockGl) -> R) -> R {
        let mut guard = MOCK.lock().unwrap_or_else(|e| e.into_inner());
        let st = guard.get_or_insert_with(MockGl::default);
        f(st)
    }

    pub fn mock_reset() {
        let mut guard = MOCK.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(MockGl::default());
    }

    pub fn log_info(_msg: &str) {}

    pub unsafe fn ANativeWindow_acquire(w: *mut ANativeWindow) {
        unsafe {
            (*w).refs += 1;
        }
    }

    pub unsafe fn ANativeWindow_release(w: *mut ANativeWindow) {
        unsafe {
            assert!((*w).refs > 0);
            (*w).refs -= 1;
        }
    }

    pub unsafe fn eglGetDisplay(_d: EGLNativeDisplayType) -> EGLDisplay {
        with_mock(|m| {
            if m.init_fail != 0 {
                EGL_NO_DISPLAY
            } else {
                0x10usize as EGLDisplay
            }
        })
    }

    pub unsafe fn eglInitialize(
        _d: EGLDisplay,
        maj: *mut EGLint,
        min: *mut EGLint,
    ) -> EGLBoolean {
        with_mock(|m| {
            if m.init_fail != 0 {
                return EGL_FALSE;
            }
            unsafe {
                if !maj.is_null() {
                    *maj = 1;
                }
                if !min.is_null() {
                    *min = 5;
                }
            }
            EGL_TRUE
        })
    }

    pub unsafe fn eglTerminate(_d: EGLDisplay) -> EGLBoolean {
        EGL_TRUE
    }

    pub unsafe fn eglGetError() -> EGLint {
        with_mock(|m| m.last_err)
    }

    pub unsafe fn eglChooseConfig(
        _d: EGLDisplay,
        _a: *const EGLint,
        c: *mut EGLConfig,
        n: EGLint,
        out: *mut EGLint,
    ) -> EGLBoolean {
        if n < 1 {
            return EGL_FALSE;
        }
        unsafe {
            *c = 0x20usize as EGLConfig;
            *out = 1;
        }
        EGL_TRUE
    }

    pub unsafe fn eglCreateContext(
        _d: EGLDisplay,
        _c: EGLConfig,
        _s: EGLContext,
        _a: *const EGLint,
    ) -> EGLContext {
        with_mock(|m| {
            m.ctx_creates += 1;
            (0x100usize + m.ctx_creates as usize) as EGLContext
        })
    }

    pub unsafe fn eglDestroyContext(_d: EGLDisplay, _c: EGLContext) -> EGLBoolean {
        with_mock(|m| {
            m.ctx_destroys += 1;
            EGL_TRUE
        })
    }

    pub unsafe fn eglCreateWindowSurface(
        _d: EGLDisplay,
        _c: EGLConfig,
        _w: EGLNativeWindowType,
        _a: *const EGLint,
    ) -> EGLSurface {
        with_mock(|m| {
            m.win_surf_creates += 1;
            (0x200usize + m.win_surf_creates as usize) as EGLSurface
        })
    }

    pub unsafe fn eglCreatePbufferSurface(
        _d: EGLDisplay,
        _c: EGLConfig,
        _a: *const EGLint,
    ) -> EGLSurface {
        with_mock(|m| {
            m.pbuf_creates += 1;
            (0x300usize + m.pbuf_creates as usize) as EGLSurface
        })
    }

    pub unsafe fn eglDestroySurface(_d: EGLDisplay, s: EGLSurface) -> EGLBoolean {
        with_mock(|m| {
            let v = s as usize;
            if v >= 0x300 {
                m.pbuf_destroys += 1;
            } else {
                m.win_surf_destroys += 1;
            }
            if m.current_surf == v {
                m.current_surf = 0;
            }
            EGL_TRUE
        })
    }

    pub unsafe fn eglMakeCurrent(
        _d: EGLDisplay,
        draw: EGLSurface,
        _read: EGLSurface,
        ctx: EGLContext,
    ) -> EGLBoolean {
        with_mock(|m| {
            m.current_surf = draw as usize;
            m.current_ctx = ctx as usize;
            EGL_TRUE
        })
    }

    pub unsafe fn eglGetCurrentContext() -> EGLContext {
        with_mock(|m| m.current_ctx as EGLContext)
    }

    pub unsafe fn eglQuerySurface(
        _d: EGLDisplay,
        _s: EGLSurface,
        attr: EGLint,
        val: *mut EGLint,
    ) -> EGLBoolean {
        with_mock(|m| unsafe {
            if attr == EGL_WIDTH {
                *val = m.surf_w;
            } else if attr == EGL_HEIGHT {
                *val = m.surf_h;
            } else {
                *val = 0;
            }
        });
        EGL_TRUE
    }

    pub unsafe fn eglSwapInterval(_d: EGLDisplay, _i: EGLint) -> EGLBoolean {
        EGL_TRUE
    }

    pub unsafe fn eglSwapBuffers(_d: EGLDisplay, _s: EGLSurface) -> EGLBoolean {
        with_mock(|m| {
            m.swaps += 1;
            if m.swap_fail_err != 0 {
                m.last_err = m.swap_fail_err;
                m.swap_fail_err = 0;
                return EGL_FALSE;
            }
            m.last_err = EGL_SUCCESS;
            EGL_TRUE
        })
    }

    pub unsafe fn glActiveTexture(_t: GLenum) {}
    pub unsafe fn glAttachShader(_p: GLuint, _s: GLuint) {}
    pub unsafe fn glBindFramebuffer(_t: GLenum, _f: GLuint) {}
    pub unsafe fn glBindTexture(_t: GLenum, _tx: GLuint) {}
    pub unsafe fn glBindVertexArray(_a: GLuint) {}
    pub unsafe fn glBlendEquation(_m: GLenum) {}
    pub unsafe fn glBlendFuncSeparate(_a: GLenum, _b: GLenum, _c: GLenum, _d: GLenum) {}
    pub unsafe fn glCheckFramebufferStatus(_t: GLenum) -> GLenum {
        GL_FRAMEBUFFER_COMPLETE
    }
    pub unsafe fn glClear(_m: GLbitfield) {
        with_mock(|m| m.clear_calls += 1);
    }
    pub unsafe fn glClearColor(_r: GLfloat, _g: GLfloat, _b: GLfloat, _a: GLfloat) {}
    pub unsafe fn glCompileShader(_s: GLuint) {}
    pub unsafe fn glCreateProgram() -> GLuint {
        with_mock(|m| {
            let id = m.next_id;
            m.next_id += 1;
            id
        })
    }
    pub unsafe fn glCreateShader(_t: GLenum) -> GLuint {
        with_mock(|m| {
            let id = m.next_id;
            m.next_id += 1;
            id
        })
    }
    pub unsafe fn glDeleteFramebuffers(_n: GLsizei, _f: *const GLuint) {}
    pub unsafe fn glDeleteProgram(_p: GLuint) {}
    pub unsafe fn glDeleteShader(_s: GLuint) {}
    pub unsafe fn glDeleteTextures(n: GLsizei, _t: *const GLuint) {
        with_mock(|m| m.tex_deletes += n as c_uint);
    }
    pub unsafe fn glDeleteVertexArrays(_n: GLsizei, _a: *const GLuint) {}
    pub unsafe fn glDisable(_c: GLenum) {}
    pub unsafe fn glDrawArrays(_m: GLenum, _f: GLint, _c: GLsizei) {
        with_mock(|m| m.draw_calls += 1);
    }
    pub unsafe fn glEnable(_c: GLenum) {}
    pub unsafe fn glFramebufferTexture2D(
        _a: GLenum,
        _b: GLenum,
        _c: GLenum,
        _d: GLuint,
        _e: GLint,
    ) {
    }
    pub unsafe fn glGenFramebuffers(n: GLsizei, f: *mut GLuint) {
        with_mock(|m| unsafe {
            for i in 0..n as usize {
                *f.add(i) = m.next_id;
                m.next_id += 1;
            }
        });
    }
    pub unsafe fn glGenTextures(n: GLsizei, t: *mut GLuint) {
        with_mock(|m| unsafe {
            for i in 0..n as usize {
                *t.add(i) = m.next_id;
                m.next_id += 1;
                m.tex_creates += 1;
            }
        });
    }
    pub unsafe fn glGenVertexArrays(n: GLsizei, a: *mut GLuint) {
        with_mock(|m| unsafe {
            for i in 0..n as usize {
                *a.add(i) = m.next_id;
                m.next_id += 1;
            }
        });
    }
    pub unsafe fn glGetIntegerv(p: GLenum, v: *mut GLint) {
        with_mock(|m| unsafe {
            if p == GL_MAX_TEXTURE_SIZE {
                *v = m.max_tex_size;
            } else {
                *v = 0;
            }
        });
    }
    pub unsafe fn glGetProgramInfoLog(
        _p: GLuint,
        m_size: GLsizei,
        l: *mut GLsizei,
        b: *mut GLchar,
    ) {
        unsafe {
            if !l.is_null() {
                *l = 0;
            }
            if !b.is_null() && m_size > 0 {
                *b = 0;
            }
        }
    }
    pub unsafe fn glGetProgramiv(_p: GLuint, _n: GLenum, v: *mut GLint) {
        unsafe {
            *v = GL_TRUE;
        }
    }
    pub unsafe fn glGetShaderInfoLog(
        _s: GLuint,
        m_size: GLsizei,
        l: *mut GLsizei,
        b: *mut GLchar,
    ) {
        unsafe {
            if !l.is_null() {
                *l = 0;
            }
            if !b.is_null() && m_size > 0 {
                *b = 0;
            }
        }
    }
    pub unsafe fn glGetShaderiv(_s: GLuint, _n: GLenum, v: *mut GLint) {
        unsafe {
            *v = GL_TRUE;
        }
    }
    pub unsafe fn glGetUniformLocation(_p: GLuint, _n: *const GLchar) -> GLint {
        1
    }
    pub unsafe fn glLinkProgram(_p: GLuint) {}
    pub unsafe fn glPixelStorei(p: GLenum, v: GLint) {
        with_mock(|m| {
            if p == GL_UNPACK_ROW_LENGTH {
                m.unpack_row_length = v;
            } else if p == GL_PACK_ROW_LENGTH {
                m.pack_row_length = v;
            }
        });
    }
    pub unsafe fn glReadPixels(
        _x: GLint,
        _y: GLint,
        _w: GLsizei,
        _h: GLsizei,
        _f: GLenum,
        _t: GLenum,
        _p: *mut c_void,
    ) {
    }
    pub unsafe fn glScissor(_x: GLint, _y: GLint, _w: GLsizei, _h: GLsizei) {}
    pub unsafe fn glShaderSource(
        _s: GLuint,
        _c: GLsizei,
        _src: *const *const GLchar,
        _l: *const GLint,
    ) {
    }
    pub unsafe fn glTexImage2D(
        _t: GLenum,
        _lv: GLint,
        _inf: GLint,
        _w: GLsizei,
        _h: GLsizei,
        _b: GLint,
        _f: GLenum,
        _ty: GLenum,
        _p: *const c_void,
    ) {
        with_mock(|m| m.tex_image_uploads += 1);
    }
    pub unsafe fn glTexParameteri(_t: GLenum, _p: GLenum, _v: GLint) {}
    pub unsafe fn glCopyTexSubImage2D(
        _target: GLenum, _level: GLint, _dx: GLint, _dy: GLint,
        _x: GLint, _y: GLint, _w: GLsizei, _h: GLsizei,
    ) {}
    pub unsafe fn glTexSubImage2D(
        _t: GLenum,
        _lv: GLint,
        x: GLint,
        y: GLint,
        w: GLsizei,
        h: GLsizei,
        _f: GLenum,
        _ty: GLenum,
        _p: *const c_void,
    ) {
        with_mock(|m| {
            m.tex_sub_uploads += 1;
            m.last_sub_x = x;
            m.last_sub_y = y;
            m.last_sub_w = w;
            m.last_sub_h = h;
        });
    }
    pub unsafe fn glUniform1i(_l: GLint, _v: GLint) {}
    pub unsafe fn glUniform1ui(_l: GLint, _v: GLuint) {}
    pub unsafe fn glUniform2f(_l: GLint, _x: GLfloat, _y: GLfloat) {}
    pub unsafe fn glUniform2fv(_l: GLint, _c: GLsizei, _v: *const GLfloat) {}
    pub unsafe fn glUniform2i(_l: GLint, _x: GLint, _y: GLint) {}
    pub unsafe fn glUniform4i(_l: GLint, _x: GLint, _y: GLint, _z: GLint, _w: GLint) {}
    pub unsafe fn glUniform3ui(_l: GLint, _a: GLuint, _b: GLuint, _c: GLuint) {}
    pub unsafe fn glUseProgram(_p: GLuint) {}
    pub unsafe fn glViewport(_x: GLint, _y: GLint, _w: GLsizei, _h: GLsizei) {}
}

// ---- Renderer state ----

const GL_TEX_HASH_SLOTS: usize = 1024;
const GL_TEX_MAX_ENTRIES: usize = 512;
const GL_PENDING_DELETES: usize = 256;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct gl_tex_entry_t {
    id: u32,
    tex: GLuint,
    width: c_uint,
    height: c_uint,
    bytes: usize,
    last_use: u64,
}

#[repr(C)]
pub struct d64_gl_t {
    display: EGLDisplay,
    config: EGLConfig,
    context: EGLContext,
    surface: EGLSurface,
    pbuffer: EGLSurface,
    attached_window: *mut ANativeWindow,
    attached_generation: c_uint,
    surface_w: c_int,
    surface_h: c_int,
    stage_w: c_uint,
    stage_h: c_uint,
    context_ready: bool,
    surface_ready: bool,
    failed: bool,
    scene_bound: bool,
    cpu_stage_valid: bool,

    max_tex_size: GLint,
    vao: GLuint,
    scene_fbo: GLuint,
    scene_tex: GLuint,
    stage_tex: GLuint,
    transient_tex: GLuint,
    transient_w: c_uint,
    transient_h: c_uint,
    bound_prog: GLuint,
    sprite_inv_set: bool,
    yuv_inv_set: bool,
    present_filter_scene: GLenum,
    present_filter_stage: GLenum,
    video_y_tex: GLuint,
    video_u_tex: GLuint,
    video_v_tex: GLuint,
    video_w: c_uint,
    video_h: c_uint,
    video_rev: c_uint,
    cursor_tex: GLuint,
    cursor_key: u64,
    cursor_w: c_uint,
    cursor_h: c_uint,

    sprite_prog: GLuint,
    loc_inv_stage: GLint,
    loc_quad: GLint,
    loc_tex: GLint,
    loc_destination: GLint,
    loc_src_size: GLint,
    loc_src_origin: GLint,
    loc_tex_size: GLint,
    loc_dst_rect: GLint,
    loc_flip: GLint,
    loc_ink: GLint,
    loc_opacity: GLint,
    loc_depth: GLint,
    loc_flags: GLint,
    loc_fore: GLint,
    loc_back: GLint,
    loc_ink36_key: GLint,
    loc_ink36_fore: GLint,

    yuv_prog: GLuint,
    loc_yuv_inv_stage: GLint,
    loc_yuv_quad: GLint,
    loc_yuv_y: GLint,
    loc_yuv_u: GLint,
    loc_yuv_v: GLint,
    loc_yuv_size: GLint,
    loc_yuv_uv_size: GLint,
    loc_yuv_flip: GLint,
    loc_yuv_opacity: GLint,

    present_prog: GLuint,
    loc_present_tex: GLint,

    cursor_prog: GLuint,
    loc_cursor_inv_stage: GLint,
    loc_cursor_quad: GLint,
    loc_cursor_tex: GLint,
    loc_cursor_scene: GLint,
    loc_cursor_size: GLint,
    loc_cursor_stage_size: GLint,

    entries: [gl_tex_entry_t; GL_TEX_MAX_ENTRIES],
    hash: [u16; GL_TEX_HASH_SLOTS], // 0 = empty, else slot + 1
    tex_bytes: usize,
    tex_budget: usize,
    serial: u64,

    pending_deletes: [GLuint; GL_PENDING_DELETES],
    pending_delete_count: c_uint,
}

// ---- Shaders (GLSL ES 3.00) — preserved verbatim from gl_renderer.c ----

const SPRITE_VS: &CStr = c"#version 300 es
uniform vec2 u_inv_stage;
uniform vec2 u_quad[4];
out vec2 v_uv;
void main() {
  const int idx[6] = int[6](0, 1, 2, 0, 2, 3);
  const vec2 uvs[4] = vec2[4](vec2(0.0, 0.0), vec2(1.0, 0.0),
                              vec2(1.0, 1.0), vec2(0.0, 1.0));
  int i = idx[gl_VertexID];
  gl_Position = vec4(u_quad[i] * u_inv_stage - 1.0, 0.0, 1.0);
  v_uv = uvs[i];
}
";

const SPRITE_FS: &CStr = c"#version 300 es
precision highp float;
precision highp int;
in vec2 v_uv;
uniform highp sampler2D u_tex;
uniform highp sampler2D u_destination;
uniform ivec2 u_src_size;
uniform ivec2 u_src_origin;
uniform ivec2 u_tex_size;
uniform ivec4 u_dst_rect;
uniform vec2 u_quad[4];
uniform ivec2 u_flip;
uniform uint u_ink;
uniform uint u_opacity;
uniform uint u_depth;
uniform uint u_flags;
uniform uvec3 u_fore;
uniform uvec3 u_back;
uniform uvec3 u_ink36_key;
uniform uvec3 u_ink36_fore;
out vec4 frag_color;
void main() {
  int sx;
  int sy;
  if ((u_flags & 16u) == 0u && u_dst_rect.z > 0 && u_dst_rect.w > 0) {
    int dx = int(floor(gl_FragCoord.x)) - u_dst_rect.x;
    int dy = int(floor(gl_FragCoord.y)) - u_dst_rect.y;
    sx = clamp(((dx * 2 + 1) * u_src_size.x) / (u_dst_rect.z * 2), 0, u_src_size.x - 1);
    sy = clamp(((dy * 2 + 1) * u_src_size.y) / (u_dst_rect.w * 2), 0, u_src_size.y - 1);
    if (u_flip.x != 0) sx = u_src_size.x - 1 - sx;
    if (u_flip.y != 0) sy = u_src_size.y - 1 - sy;
    sx -= u_src_origin.x;
    sy -= u_src_origin.y;
  } else {
    vec2 b = u_quad[1] - u_quad[0];
    vec2 c = u_quad[3] - u_quad[0];
    float det = b.x * c.y - b.y * c.x;
    vec2 uv;
    if (abs(det) >= 0.0001) {
      vec2 rel = gl_FragCoord.xy - u_quad[0];
      uv = vec2(rel.x * c.y - rel.y * c.x, b.x * rel.y - b.y * rel.x) * (1.0 / det);
      // Match QuadUv::eval when rounding the corners of a rotated
      // rectangle leaves a small bilinear term at a texel boundary.
      vec2 e = u_quad[0] - u_quad[1] + u_quad[2] - u_quad[3];
      if (any(notEqual(e, vec2(0.0)))) {
        for (int i = 0; i < 6; ++i) {
          vec2 p = u_quad[0] + b * uv.x + c * uv.y + e * uv.x * uv.y - gl_FragCoord.xy;
          vec2 du = b + e * uv.y;
          vec2 dv = c + e * uv.x;
          float d = du.x * dv.y - du.y * dv.x;
          if (abs(d) < 0.0001) discard;
          uv -= vec2(p.x * dv.y - p.y * dv.x, du.x * p.y - du.y * p.x) * (1.0 / d);
        }
      }
    } else {
      uv = v_uv;
    }
    if (uv.x < 0.0 || uv.x >= 1.0 || uv.y < 0.0 || uv.y >= 1.0) discard;
    if (u_flip.x != 0) uv.x = 1.0 - uv.x;
    if (u_flip.y != 0) uv.y = 1.0 - uv.y;
    sx = clamp(int(floor(uv.x * float(u_src_size.x))), 0, u_src_size.x - 1) - u_src_origin.x;
    sy = clamp(int(floor(uv.y * float(u_src_size.y))), 0, u_src_size.y - 1) - u_src_origin.y;
  }
  if (sx < 0 || sy < 0 || sx >= u_tex_size.x || sy >= u_tex_size.y) discard;
  uvec4 s = uvec4(round(texelFetch(u_tex, ivec2(sx, sy), 0) * 255.0));
  uint cov = ((u_flags & 2u) != 0u) ? 255u : s.a;
  if (cov == 0u) discard;
  if ((u_flags & 4u) != 0u) {
    if (u_depth == 1u) {
      if ((s.r | s.g | s.b) != 0u) discard;
      s.rgb = u_ink36_fore;
    } else if (s.rgb == u_ink36_key) {
      discard;
    }
  }
  bool d85 = (u_flags & 1u) != 0u;
  bool colorize = (u_flags & 8u) != 0u;
  if (u_opacity >= 100u && u_ink == 40u) {
    uvec3 sc = u_back + uvec3(equal(u_back, uvec3(255u)));
    s.rgb = min(u_fore + ((s.rgb * sc) >> 8u) + 255u - ((255u * sc) >> 8u), uvec3(255u));
  } else if (u_opacity >= 100u && u_ink == 41u) {
    uvec3 sc = u_back + uvec3(equal(u_back, uvec3(255u)));
    s.rgb = min(u_fore + ((s.rgb * sc) >> 8u), uvec3(255u));
  } else if (colorize && !(u_opacity < 100u && (u_ink == 40u || u_ink == 41u))) {
    s.rgb = (s.rgb & u_back) | ((255u - s.rgb) & u_fore);
  }
  float alpha;
  if (d85 && (u_opacity < 100u || u_ink == 9u)) {
    // Director truncates after opacity, then applies coverage separately.
    // Fixed-function alpha blending rounds and combines the two steps.
    uvec3 dst = uvec3(round(texelFetch(u_destination, ivec2(gl_FragCoord.xy), 0).rgb * 255.0));
    if (u_opacity < 100u) {
      uint w = (u_opacity * 255u + 49u) / 100u;
      s.rgb = (s.rgb * w + dst * (256u - w)) >> 8u;
    }
    if (cov < 255u) {
      uint scale = (u_ink == 9u) ? 256u : 255u;
      s.rgb = (s.rgb * cov + dst * (scale - cov)) / scale;
    }
    alpha = 1.0;
  } else {
    uint a = (u_opacity >= 100u) ? cov : ((cov * u_opacity) / 100u);
    if (a == 0u) discard;
    alpha = float(a) / 255.0;
  }
  frag_color = vec4(vec3(s.rgb) / 255.0, alpha);
}
";

const VIDEO_YUV_FS: &CStr = c"#version 300 es
precision highp float;
precision highp int;
in vec2 v_uv;
uniform sampler2D u_tex_y;
uniform sampler2D u_tex_u;
uniform sampler2D u_tex_v;
uniform ivec2 u_vid_size;
uniform ivec2 u_uv_size;
uniform ivec2 u_flip;
uniform uint u_opacity;
out vec4 frag_color;
void main() {
  vec2 uv = v_uv;
  if (u_flip.x != 0) uv.x = 1.0 - uv.x;
  if (u_flip.y != 0) uv.y = 1.0 - uv.y;
  int sx = clamp(int(floor(uv.x * float(u_vid_size.x))), 0, u_vid_size.x - 1);
  int sy = clamp(int(floor(uv.y * float(u_vid_size.y))), 0, u_vid_size.y - 1);
  int cx = clamp(sx >> 1, 0, u_uv_size.x - 1);
  int cy = clamp(sy >> 1, 0, u_uv_size.y - 1);
  int yv = int(round(texelFetch(u_tex_y, ivec2(sx, sy), 0).r * 255.0));
  int d = int(round(texelFetch(u_tex_u, ivec2(cx, cy), 0).r * 255.0)) - 128;
  int e = int(round(texelFetch(u_tex_v, ivec2(cx, cy), 0).r * 255.0)) - 128;
  int c = (yv - 16) * 298;
  int r = clamp((c + 409 * e + 128) >> 8, 0, 255);
  int g = clamp((c - 100 * d - 208 * e + 128) >> 8, 0, 255);
  int b = clamp((c + 516 * d + 128) >> 8, 0, 255);
  float alpha = (u_opacity >= 100u) ? 1.0 : (float((255u * u_opacity) / 100u) / 255.0);
  frag_color = vec4(float(r) / 255.0, float(g) / 255.0, float(b) / 255.0, alpha);
}
";

const PRESENT_VS: &CStr = c"#version 300 es
out vec2 v_uv;
void main() {
  vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0,
                  (gl_VertexID == 2) ? 3.0 : -1.0);
  gl_Position = vec4(pos, 0.0, 1.0);
  vec2 uv = pos * 0.5 + 0.5;
  v_uv = vec2(uv.x, 1.0 - uv.y);
}
";

const PRESENT_FS: &CStr = c"#version 300 es
precision mediump float;
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 frag_color;
void main() {
  frag_color = vec4(texture(u_tex, v_uv).rgb, 1.0);
}
";

const CURSOR_VS: &CStr = c"#version 300 es
uniform vec2 u_inv_stage;
uniform vec2 u_quad[4];
out vec2 v_cuv;
out vec2 v_suv;
void main() {
  const int idx[6] = int[6](0, 1, 2, 0, 2, 3);
  const vec2 uvs[4] = vec2[4](vec2(0.0, 0.0), vec2(1.0, 0.0),
                              vec2(1.0, 1.0), vec2(0.0, 1.0));
  int i = idx[gl_VertexID];
  vec2 pos = u_quad[i];
  vec2 ndc = pos * u_inv_stage - 1.0;
  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);
  v_cuv = uvs[i];
  v_suv = pos * (u_inv_stage * 0.5);
}
";

const CURSOR_FS: &CStr = c"#version 300 es
precision highp float;
precision highp int;
in vec2 v_cuv;
in vec2 v_suv;
uniform sampler2D u_cursor;
uniform sampler2D u_scene;
uniform ivec2 u_cursor_size;
uniform ivec2 u_stage_size;
out vec4 frag_color;
void main() {
  ivec2 cxy = clamp(ivec2(floor(v_cuv * vec2(u_cursor_size))), ivec2(0), u_cursor_size - 1);
  uvec4 c = uvec4(round(texelFetch(u_cursor, cxy, 0) * 255.0));
  if (c.a == 0u) discard;
  if (c.a == 128u) {
    ivec2 sxy = clamp(ivec2(floor(v_suv * vec2(u_stage_size))), ivec2(0), u_stage_size - 1);
    vec3 bg = texelFetch(u_scene, sxy, 0).rgb;
    frag_color = vec4(1.0 - bg, 1.0);
  } else {
    frag_color = vec4(vec3(c.rgb) / 255.0, 1.0);
  }
}
";

// ---- Shader compilation helpers ----

unsafe fn compile_shader(shader_type: GLenum, source: &CStr) -> GLuint {
    unsafe {
        let s = gl_sys::glCreateShader(shader_type);
        if s == 0 {
            return 0;
        }
        let ptr = source.as_ptr();
        gl_sys::glShaderSource(s, 1, &ptr, null());
        gl_sys::glCompileShader(s);
        let mut ok: GLint = 0;
        gl_sys::glGetShaderiv(s, GL_COMPILE_STATUS, &mut ok);
        if ok == 0 {
            let mut log = [0 as GLchar; 512];
            gl_sys::glGetShaderInfoLog(s, log.len() as GLsizei, null_mut(), log.as_mut_ptr());
            let msg = CStr::from_ptr(log.as_ptr()).to_str().unwrap_or("");
            gl_sys::log_info(&format!("GLES shader compile failed: {msg}"));
            gl_sys::glDeleteShader(s);
            return 0;
        }
        s
    }
}

unsafe fn link_program(vs_src: &CStr, fs_src: &CStr) -> GLuint {
    unsafe {
        let vs = compile_shader(GL_VERTEX_SHADER, vs_src);
        if vs == 0 {
            return 0;
        }
        let fs = compile_shader(GL_FRAGMENT_SHADER, fs_src);
        if fs == 0 {
            gl_sys::glDeleteShader(vs);
            return 0;
        }
        let prog = gl_sys::glCreateProgram();
        if prog == 0 {
            gl_sys::glDeleteShader(vs);
            gl_sys::glDeleteShader(fs);
            return 0;
        }
        gl_sys::glAttachShader(prog, vs);
        gl_sys::glAttachShader(prog, fs);
        gl_sys::glLinkProgram(prog);
        gl_sys::glDeleteShader(vs);
        gl_sys::glDeleteShader(fs);
        let mut ok: GLint = 0;
        gl_sys::glGetProgramiv(prog, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            let mut log = [0 as GLchar; 512];
            gl_sys::glGetProgramInfoLog(prog, log.len() as GLsizei, null_mut(), log.as_mut_ptr());
            let msg = CStr::from_ptr(log.as_ptr()).to_str().unwrap_or("");
            gl_sys::log_info(&format!("GLES program link failed: {msg}"));
            gl_sys::glDeleteProgram(prog);
            return 0;
        }
        prog
    }
}

// ---- Texture cache (open addressing with backward-shift deletion) ----

#[inline]
fn tex_hash_slot(id: u32) -> usize {
    let h = id.wrapping_mul(2654435761);
    ((h >> 22) as usize) & (GL_TEX_HASH_SLOTS - 1)
}

unsafe fn tex_find_slot(gl: *mut d64_gl_t, id: u32) -> Option<usize> {
    unsafe {
        let mask = GL_TEX_HASH_SLOTS - 1;
        let mut idx = tex_hash_slot(id);
        while (*gl).hash[idx] != 0 {
            let slot = ((*gl).hash[idx] - 1) as usize;
            if (*gl).entries[slot].id == id {
                return Some(slot);
            }
            idx = (idx + 1) & mask;
        }
        None
    }
}

unsafe fn tex_hash_insert(gl: *mut d64_gl_t, slot: usize) {
    unsafe {
        let mask = GL_TEX_HASH_SLOTS - 1;
        let mut idx = tex_hash_slot((*gl).entries[slot].id);
        while (*gl).hash[idx] != 0 {
            idx = (idx + 1) & mask;
        }
        (*gl).hash[idx] = (slot + 1) as u16;
    }
}

unsafe fn tex_hash_remove(gl: *mut d64_gl_t, slot: usize) {
    unsafe {
        let mask = GL_TEX_HASH_SLOTS - 1;
        let mut idx = tex_hash_slot((*gl).entries[slot].id);
        while (*gl).hash[idx] != 0 {
            if (*gl).hash[idx] == (slot + 1) as u16 {
                let mut hole = idx;
                let mut next = (hole + 1) & mask;
                while (*gl).hash[next] != 0 {
                    let s = ((*gl).hash[next] - 1) as usize;
                    let home = tex_hash_slot((*gl).entries[s].id);
                    if (next.wrapping_sub(home) & mask) >= (next.wrapping_sub(hole) & mask) {
                        (*gl).hash[hole] = (*gl).hash[next];
                        hole = next;
                    }
                    next = (next + 1) & mask;
                }
                (*gl).hash[hole] = 0;
                return;
            }
            idx = (idx + 1) & mask;
        }
    }
}

unsafe fn flush_pending_deletes(gl: *mut d64_gl_t) {
    unsafe {
        if (*gl).pending_delete_count == 0 {
            return;
        }
        gl_sys::glDeleteTextures(
            (*gl).pending_delete_count as GLsizei,
            (*gl).pending_deletes.as_ptr(),
        );
        (*gl).pending_delete_count = 0;
    }
}

unsafe fn tex_evict_slot(gl: *mut d64_gl_t, slot: usize, context_current: bool) {
    unsafe {
        let tex = (*gl).entries[slot].tex;
        if tex == 0 {
            return;
        }
        let bytes = (*gl).entries[slot].bytes;
        tex_hash_remove(gl, slot);
        if context_current {
            gl_sys::glDeleteTextures(1, &tex);
        } else if ((*gl).pending_delete_count as usize) < GL_PENDING_DELETES {
            let idx = (*gl).pending_delete_count as usize;
            (*gl).pending_deletes[idx] = tex;
            (*gl).pending_delete_count += 1;
        }
        (*gl).tex_bytes = (*gl).tex_bytes.saturating_sub(bytes);
        (*gl).entries[slot] = gl_tex_entry_t::default();
    }
}

unsafe fn tex_evict_oldest(gl: *mut d64_gl_t) -> bool {
    unsafe {
        let mut oldest = GL_TEX_MAX_ENTRIES;
        let mut best = u64::MAX;
        for i in 0..GL_TEX_MAX_ENTRIES {
            let e = &(*gl).entries[i];
            if e.tex != 0 && e.last_use < best {
                best = e.last_use;
                oldest = i;
            }
        }
        if oldest >= GL_TEX_MAX_ENTRIES {
            return false;
        }
        tex_evict_slot(gl, oldest, true);
        true
    }
}

unsafe fn upload_texture_pixels(
    tex: GLuint,
    w: c_uint,
    h: c_uint,
    stride: c_uint,
    pixels: *const u32,
    alloc: bool,
) {
    unsafe {
        gl_sys::glBindTexture(GL_TEXTURE_2D, tex);
        gl_sys::glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
        gl_sys::glPixelStorei(
            GL_UNPACK_ROW_LENGTH,
            if stride != 0 && stride != w {
                stride as GLint
            } else {
                0
            },
        );
        if alloc {
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            gl_sys::glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                w as GLsizei,
                h as GLsizei,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.cast(),
            );
        } else {
            gl_sys::glTexSubImage2D(
                GL_TEXTURE_2D,
                0,
                0,
                0,
                w as GLsizei,
                h as GLsizei,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.cast(),
            );
        }
        gl_sys::glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    }
}

unsafe fn tex_acquire(
    gl: *mut d64_gl_t,
    id: u32,
    pixels: *const u32,
    w: c_uint,
    h: c_uint,
    stride: c_uint,
) -> GLuint {
    unsafe {
        if id == 0 {
            if (*gl).transient_tex == 0 {
                gl_sys::glGenTextures(1, &mut (*gl).transient_tex);
            }
            if (*gl).transient_tex == 0 {
                return 0;
            }
            let realloc_tex = (*gl).transient_w != w || (*gl).transient_h != h;
            upload_texture_pixels((*gl).transient_tex, w, h, stride, pixels, realloc_tex);
            (*gl).transient_w = w;
            (*gl).transient_h = h;
            return (*gl).transient_tex;
        }
        if let Some(slot) = tex_find_slot(gl, id) {
            (*gl).serial += 1;
            (*gl).entries[slot].last_use = (*gl).serial;
            return (*gl).entries[slot].tex;
        }
        let bytes = (w as usize) * (h as usize) * 4;
        if bytes <= (*gl).tex_budget {
            while (*gl).tex_bytes + bytes > (*gl).tex_budget && tex_evict_oldest(gl) {}
        }
        let mut slot = GL_TEX_MAX_ENTRIES;
        for i in 0..GL_TEX_MAX_ENTRIES {
            if (*gl).entries[i].tex == 0 {
                slot = i;
                break;
            }
        }
        if slot >= GL_TEX_MAX_ENTRIES {
            if !tex_evict_oldest(gl) {
                return 0;
            }
            for i in 0..GL_TEX_MAX_ENTRIES {
                if (*gl).entries[i].tex == 0 {
                    slot = i;
                    break;
                }
            }
        }
        if slot >= GL_TEX_MAX_ENTRIES {
            return 0;
        }
        let mut tex: GLuint = 0;
        gl_sys::glGenTextures(1, &mut tex);
        if tex == 0 {
            return 0;
        }
        upload_texture_pixels(tex, w, h, stride, pixels, true);
        (*gl).serial += 1;
        (*gl).entries[slot] = gl_tex_entry_t {
            id,
            tex,
            width: w,
            height: h,
            bytes,
            last_use: (*gl).serial,
        };
        tex_hash_insert(gl, slot);
        (*gl).tex_bytes += bytes;
        tex
    }
}

// ---- Stage FBO & resources ----

unsafe fn destroy_stage_resources(gl: *mut d64_gl_t) {
    unsafe {
        if (*gl).scene_fbo != 0 {
            gl_sys::glDeleteFramebuffers(1, &(*gl).scene_fbo);
            (*gl).scene_fbo = 0;
        }
        if (*gl).scene_tex != 0 {
            gl_sys::glDeleteTextures(1, &(*gl).scene_tex);
            (*gl).scene_tex = 0;
        }
        if (*gl).stage_tex != 0 {
            gl_sys::glDeleteTextures(1, &(*gl).stage_tex);
            (*gl).stage_tex = 0;
        }
        (*gl).stage_w = 0;
        (*gl).stage_h = 0;
        (*gl).cpu_stage_valid = false;
    }
}

unsafe fn ensure_stage_resources(gl: *mut d64_gl_t, w: c_uint, h: c_uint) -> bool {
    unsafe {
        if (*gl).stage_w == w
            && (*gl).stage_h == h
            && (*gl).scene_fbo != 0
            && (*gl).scene_tex != 0
            && (*gl).stage_tex != 0
        {
            return true;
        }
        destroy_stage_resources(gl);
        gl_sys::glGenTextures(1, &mut (*gl).scene_tex);
        gl_sys::glGenTextures(1, &mut (*gl).stage_tex);
        gl_sys::glGenFramebuffers(1, &mut (*gl).scene_fbo);
        if (*gl).scene_tex == 0 || (*gl).stage_tex == 0 || (*gl).scene_fbo == 0 {
            destroy_stage_resources(gl);
            return false;
        }
        let textures = [(*gl).scene_tex, (*gl).stage_tex];
        for &tex in &textures {
            gl_sys::glBindTexture(GL_TEXTURE_2D, tex);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            gl_sys::glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8,
                w as GLsizei,
                h as GLsizei,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                null(),
            );
        }
        gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, (*gl).scene_fbo);
        gl_sys::glFramebufferTexture2D(
            GL_FRAMEBUFFER,
            GL_COLOR_ATTACHMENT0,
            GL_TEXTURE_2D,
            (*gl).scene_tex,
            0,
        );
        let status = gl_sys::glCheckFramebufferStatus(GL_FRAMEBUFFER);
        gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, 0);
        if status != GL_FRAMEBUFFER_COMPLETE {
            gl_sys::log_info(&format!("GLES scene FBO incomplete (0x{status:x})"));
            destroy_stage_resources(gl);
            return false;
        }
        (*gl).stage_w = w;
        (*gl).stage_h = h;
        (*gl).cpu_stage_valid = false;
        true
    }
}

unsafe fn init_gl_programs(gl: *mut d64_gl_t) -> bool {
    unsafe {
        gl_sys::glGetIntegerv(GL_MAX_TEXTURE_SIZE, &mut (*gl).max_tex_size);
        if (*gl).max_tex_size < 1024 {
            (*gl).max_tex_size = 2048;
        }

        (*gl).sprite_prog = link_program(SPRITE_VS, SPRITE_FS);
        (*gl).yuv_prog = link_program(SPRITE_VS, VIDEO_YUV_FS);
        (*gl).present_prog = link_program(PRESENT_VS, PRESENT_FS);
        (*gl).cursor_prog = link_program(CURSOR_VS, CURSOR_FS);
        if (*gl).sprite_prog == 0
            || (*gl).yuv_prog == 0
            || (*gl).present_prog == 0
            || (*gl).cursor_prog == 0
        {
            return false;
        }

        let sp = (*gl).sprite_prog;
        (*gl).loc_inv_stage = gl_sys::glGetUniformLocation(sp, c"u_inv_stage".as_ptr());
        (*gl).loc_quad = gl_sys::glGetUniformLocation(sp, c"u_quad".as_ptr());
        (*gl).loc_tex = gl_sys::glGetUniformLocation(sp, c"u_tex".as_ptr());
        (*gl).loc_destination = gl_sys::glGetUniformLocation(sp, c"u_destination".as_ptr());
        (*gl).loc_src_size = gl_sys::glGetUniformLocation(sp, c"u_src_size".as_ptr());
        (*gl).loc_src_origin = gl_sys::glGetUniformLocation(sp, c"u_src_origin".as_ptr());
        (*gl).loc_tex_size = gl_sys::glGetUniformLocation(sp, c"u_tex_size".as_ptr());
        (*gl).loc_dst_rect = gl_sys::glGetUniformLocation(sp, c"u_dst_rect".as_ptr());
        (*gl).loc_flip = gl_sys::glGetUniformLocation(sp, c"u_flip".as_ptr());
        (*gl).loc_ink = gl_sys::glGetUniformLocation(sp, c"u_ink".as_ptr());
        (*gl).loc_opacity = gl_sys::glGetUniformLocation(sp, c"u_opacity".as_ptr());
        (*gl).loc_depth = gl_sys::glGetUniformLocation(sp, c"u_depth".as_ptr());
        (*gl).loc_flags = gl_sys::glGetUniformLocation(sp, c"u_flags".as_ptr());
        (*gl).loc_fore = gl_sys::glGetUniformLocation(sp, c"u_fore".as_ptr());
        (*gl).loc_back = gl_sys::glGetUniformLocation(sp, c"u_back".as_ptr());
        (*gl).loc_ink36_key = gl_sys::glGetUniformLocation(sp, c"u_ink36_key".as_ptr());
        (*gl).loc_ink36_fore = gl_sys::glGetUniformLocation(sp, c"u_ink36_fore".as_ptr());

        let yp = (*gl).yuv_prog;
        (*gl).loc_yuv_inv_stage = gl_sys::glGetUniformLocation(yp, c"u_inv_stage".as_ptr());
        (*gl).loc_yuv_quad = gl_sys::glGetUniformLocation(yp, c"u_quad".as_ptr());
        (*gl).loc_yuv_y = gl_sys::glGetUniformLocation(yp, c"u_tex_y".as_ptr());
        (*gl).loc_yuv_u = gl_sys::glGetUniformLocation(yp, c"u_tex_u".as_ptr());
        (*gl).loc_yuv_v = gl_sys::glGetUniformLocation(yp, c"u_tex_v".as_ptr());
        (*gl).loc_yuv_size = gl_sys::glGetUniformLocation(yp, c"u_vid_size".as_ptr());
        (*gl).loc_yuv_uv_size = gl_sys::glGetUniformLocation(yp, c"u_uv_size".as_ptr());
        (*gl).loc_yuv_flip = gl_sys::glGetUniformLocation(yp, c"u_flip".as_ptr());
        (*gl).loc_yuv_opacity = gl_sys::glGetUniformLocation(yp, c"u_opacity".as_ptr());

        (*gl).loc_present_tex =
            gl_sys::glGetUniformLocation((*gl).present_prog, c"u_tex".as_ptr());

        let cp = (*gl).cursor_prog;
        (*gl).loc_cursor_inv_stage = gl_sys::glGetUniformLocation(cp, c"u_inv_stage".as_ptr());
        (*gl).loc_cursor_quad = gl_sys::glGetUniformLocation(cp, c"u_quad".as_ptr());
        (*gl).loc_cursor_tex = gl_sys::glGetUniformLocation(cp, c"u_cursor".as_ptr());
        (*gl).loc_cursor_scene = gl_sys::glGetUniformLocation(cp, c"u_scene".as_ptr());
        (*gl).loc_cursor_size = gl_sys::glGetUniformLocation(cp, c"u_cursor_size".as_ptr());
        (*gl).loc_cursor_stage_size = gl_sys::glGetUniformLocation(cp, c"u_stage_size".as_ptr());

        gl_sys::glGenVertexArrays(1, &mut (*gl).vao);
        (*gl).vao != 0
    }
}

unsafe fn destroy_gl_objects(gl: *mut d64_gl_t) {
    unsafe {
        flush_pending_deletes(gl);
        for i in 0..GL_TEX_MAX_ENTRIES {
            let tex = (*gl).entries[i].tex;
            if tex != 0 {
                gl_sys::glDeleteTextures(1, &tex);
            }
        }
        (*gl).entries = [gl_tex_entry_t::default(); GL_TEX_MAX_ENTRIES];
        (*gl).hash = [0; GL_TEX_HASH_SLOTS];
        (*gl).tex_bytes = 0;
        if (*gl).transient_tex != 0 {
            gl_sys::glDeleteTextures(1, &(*gl).transient_tex);
            (*gl).transient_tex = 0;
            (*gl).transient_w = 0;
            (*gl).transient_h = 0;
        }
        (*gl).bound_prog = 0;
        (*gl).sprite_inv_set = false;
        (*gl).yuv_inv_set = false;
        (*gl).present_filter_scene = 0;
        (*gl).present_filter_stage = 0;
        let vtex = [(*gl).video_y_tex, (*gl).video_u_tex, (*gl).video_v_tex];
        for &t in &vtex {
            if t != 0 {
                gl_sys::glDeleteTextures(1, &t);
            }
        }
        (*gl).video_y_tex = 0;
        (*gl).video_u_tex = 0;
        (*gl).video_v_tex = 0;
        (*gl).video_w = 0;
        (*gl).video_h = 0;
        (*gl).video_rev = 0;
        if (*gl).cursor_tex != 0 {
            gl_sys::glDeleteTextures(1, &(*gl).cursor_tex);
            (*gl).cursor_tex = 0;
            (*gl).cursor_key = 0;
            (*gl).cursor_w = 0;
            (*gl).cursor_h = 0;
        }
        destroy_stage_resources(gl);
        if (*gl).vao != 0 {
            gl_sys::glDeleteVertexArrays(1, &(*gl).vao);
            (*gl).vao = 0;
        }
        if (*gl).sprite_prog != 0 {
            gl_sys::glDeleteProgram((*gl).sprite_prog);
            (*gl).sprite_prog = 0;
        }
        if (*gl).yuv_prog != 0 {
            gl_sys::glDeleteProgram((*gl).yuv_prog);
            (*gl).yuv_prog = 0;
        }
        if (*gl).present_prog != 0 {
            gl_sys::glDeleteProgram((*gl).present_prog);
            (*gl).present_prog = 0;
        }
        if (*gl).cursor_prog != 0 {
            gl_sys::glDeleteProgram((*gl).cursor_prog);
            (*gl).cursor_prog = 0;
        }
    }
}

unsafe fn teardown_egl(gl: *mut d64_gl_t) {
    unsafe {
        if (*gl).display != EGL_NO_DISPLAY {
            if (*gl).context != EGL_NO_CONTEXT {
                let cur = if (*gl).surface != EGL_NO_SURFACE {
                    (*gl).surface
                } else {
                    (*gl).pbuffer
                };
                if cur != EGL_NO_SURFACE
                    && gl_sys::eglMakeCurrent((*gl).display, cur, cur, (*gl).context) == EGL_TRUE
                {
                    destroy_gl_objects(gl);
                }
                gl_sys::eglMakeCurrent(
                    (*gl).display,
                    EGL_NO_SURFACE,
                    EGL_NO_SURFACE,
                    EGL_NO_CONTEXT,
                );
            }
            if (*gl).surface != EGL_NO_SURFACE {
                gl_sys::eglDestroySurface((*gl).display, (*gl).surface);
            }
            if (*gl).pbuffer != EGL_NO_SURFACE {
                gl_sys::eglDestroySurface((*gl).display, (*gl).pbuffer);
            }
            if (*gl).context != EGL_NO_CONTEXT {
                gl_sys::eglDestroyContext((*gl).display, (*gl).context);
            }
            gl_sys::eglTerminate((*gl).display);
        }
        (*gl).display = EGL_NO_DISPLAY;
        (*gl).context = EGL_NO_CONTEXT;
        (*gl).surface = EGL_NO_SURFACE;
        (*gl).pbuffer = EGL_NO_SURFACE;
        if !(*gl).attached_window.is_null() {
            gl_sys::ANativeWindow_release((*gl).attached_window);
            (*gl).attached_window = null_mut();
        }
        (*gl).attached_generation = 0;
        (*gl).context_ready = false;
        (*gl).surface_ready = false;
        (*gl).scene_bound = false;
        (*gl).cpu_stage_valid = false;
        (*gl).pending_delete_count = 0;
        (*gl).entries = [gl_tex_entry_t::default(); GL_TEX_MAX_ENTRIES];
        (*gl).hash = [0; GL_TEX_HASH_SLOTS];
        (*gl).tex_bytes = 0;
    }
}

#[cfg(any(target_os = "android", not(feature = "gl-headless")))]
unsafe fn init_egl_context(gl: *mut d64_gl_t) -> bool {
    unsafe {
        if (*gl).context_ready {
            return true;
        }
        if (*gl).failed {
            return false;
        }
        (*gl).display = gl_sys::eglGetDisplay(EGL_DEFAULT_DISPLAY);
        if (*gl).display == EGL_NO_DISPLAY
            || gl_sys::eglInitialize((*gl).display, null_mut(), null_mut()) != EGL_TRUE
        {
            gl_sys::log_info("EGL display init failed; falling back to CPU presentation");
            (*gl).failed = true;
            teardown_egl(gl);
            return false;
        }
        const ATTRIBS_PBUF: [EGLint; 13] = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT | EGL_PBUFFER_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES3_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            8,
            EGL_NONE,
        ];
        const ATTRIBS_WIN: [EGLint; 13] = [
            EGL_SURFACE_TYPE,
            EGL_WINDOW_BIT,
            EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES3_BIT,
            EGL_RED_SIZE,
            8,
            EGL_GREEN_SIZE,
            8,
            EGL_BLUE_SIZE,
            8,
            EGL_ALPHA_SIZE,
            8,
            EGL_NONE,
        ];
        let mut count: EGLint = 0;
        let mut have_pbuf = true;
        if gl_sys::eglChooseConfig(
            (*gl).display,
            ATTRIBS_PBUF.as_ptr(),
            &mut (*gl).config,
            1,
            &mut count,
        ) != EGL_TRUE
            || count < 1
        {
            have_pbuf = false;
            if gl_sys::eglChooseConfig(
                (*gl).display,
                ATTRIBS_WIN.as_ptr(),
                &mut (*gl).config,
                1,
                &mut count,
            ) != EGL_TRUE
                || count < 1
            {
                gl_sys::log_info("EGL ES3 config unavailable; falling back to CPU presentation");
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
        }
        const CTX_ATTRIBS: [EGLint; 3] = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
        (*gl).context = gl_sys::eglCreateContext(
            (*gl).display,
            (*gl).config,
            EGL_NO_CONTEXT,
            CTX_ATTRIBS.as_ptr(),
        );
        if (*gl).context == EGL_NO_CONTEXT {
            gl_sys::log_info("EGL ES3 context creation failed; falling back to CPU presentation");
            (*gl).failed = true;
            teardown_egl(gl);
            return false;
        }
        if have_pbuf {
            const PB_ATTRIBS: [EGLint; 5] = [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE];
            (*gl).pbuffer =
                gl_sys::eglCreatePbufferSurface((*gl).display, (*gl).config, PB_ATTRIBS.as_ptr());
        }
        (*gl).context_ready = true;
        true
    }
}

// ---- wc_gpu_t callbacks ----

unsafe extern "C" fn gl_begin_scene(ctx: *mut c_void, width: c_uint, height: c_uint) -> bool {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() {
        return false;
    }
    unsafe {
        if !(*gl).surface_ready || !(*gl).context_ready {
            return false;
        }
        if !ensure_stage_resources(gl, width, height) {
            return false;
        }
        flush_pending_deletes(gl);
        gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, (*gl).scene_fbo);
        gl_sys::glViewport(0, 0, width as GLsizei, height as GLsizei);
        gl_sys::glEnable(GL_SCISSOR_TEST);
        gl_sys::glDisable(GL_DEPTH_TEST);
        gl_sys::glDisable(GL_CULL_FACE);
        gl_sys::glEnable(GL_BLEND);
        gl_sys::glBlendEquation(GL_FUNC_ADD);
        gl_sys::glBlendFuncSeparate(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ZERO, GL_ONE);
        gl_sys::glBindVertexArray((*gl).vao);
        gl_sys::glActiveTexture(GL_TEXTURE0);
        (*gl).bound_prog = 0;
        (*gl).sprite_inv_set = false;
        (*gl).yuv_inv_set = false;
        (*gl).scene_bound = true;
        true
    }
}

unsafe extern "C" fn gl_clear_rect(
    ctx: *mut c_void,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
    color: u32,
) {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() {
        return;
    }
    unsafe {
        if !(*gl).scene_bound || r <= l || b <= t {
            return;
        }
        gl_sys::glScissor(l, t, r - l, b - t);
        gl_sys::glClearColor(
            (color & 255) as f32 / 255.0,
            ((color >> 8) & 255) as f32 / 255.0,
            ((color >> 16) & 255) as f32 / 255.0,
            1.0,
        );
        gl_sys::glClear(GL_COLOR_BUFFER_BIT);
    }
}

unsafe extern "C" fn gl_draw_bitmap(ctx: *mut c_void, cmd: *const wc_gpu_bitmap_t) -> bool {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() || cmd.is_null() {
        return false;
    }
    unsafe {
        if !(*gl).scene_bound
            || (*cmd).pixels.is_null()
            || (*cmd).width == 0
            || (*cmd).height == 0
        {
            return false;
        }
        if (*cmd).width as GLint > (*gl).max_tex_size || (*cmd).height as GLint > (*gl).max_tex_size
        {
            return false;
        }
        let tex = tex_acquire(
            gl,
            (*cmd).tex_id,
            (*cmd).pixels,
            (*cmd).width,
            (*cmd).height,
            (*cmd).stride,
        );
        if tex == 0 {
            return false;
        }
        gl_sys::glScissor(
            (*cmd).clip_l,
            (*cmd).clip_t,
            (*cmd).clip_r - (*cmd).clip_l,
            (*cmd).clip_b - (*cmd).clip_t,
        );
        if (*gl).bound_prog != (*gl).sprite_prog {
            gl_sys::glUseProgram((*gl).sprite_prog);
            (*gl).bound_prog = (*gl).sprite_prog;
            // Presentation and YUV draws also use unit 1. Never leave the
            // active scene attachment bound as a sampler on a sprite draw.
            gl_sys::glActiveTexture(GL_TEXTURE1);
            gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).stage_tex);
            gl_sys::glActiveTexture(GL_TEXTURE0);
            if !(*gl).sprite_inv_set {
                gl_sys::glUniform2f(
                    (*gl).loc_inv_stage,
                    2.0 / (*gl).stage_w as f32,
                    2.0 / (*gl).stage_h as f32,
                );
                gl_sys::glUniform1i((*gl).loc_tex, 0);
                gl_sys::glUniform1i((*gl).loc_destination, 1);
                (*gl).sprite_inv_set = true;
            }
        }
        if (*cmd).d85 && ((*cmd).opacity < 100 || (*cmd).ink == 9) {
            // The CPU presentation texture is idle during scene composition.
            // Copy only the affected stage rectangle, entirely on the GPU.
            let l = (*cmd).clip_l.max(0);
            let t = (*cmd).clip_t.max(0);
            let r = (*cmd).clip_r.min((*gl).stage_w as GLint);
            let b = (*cmd).clip_b.min((*gl).stage_h as GLint);
            if l >= r || t >= b {
                return true;
            }
            gl_sys::glActiveTexture(GL_TEXTURE1);
            gl_sys::glCopyTexSubImage2D(GL_TEXTURE_2D, 0, l, t, l, t, r - l, b - t);
            (*gl).cpu_stage_valid = false;
            gl_sys::glActiveTexture(GL_TEXTURE0);
        }
        gl_sys::glBindTexture(GL_TEXTURE_2D, tex);
        gl_sys::glUniform2i(
            (*gl).loc_src_size,
            (*cmd).source_width as GLint,
            (*cmd).source_height as GLint,
        );
        gl_sys::glUniform2i((*gl).loc_src_origin, (*cmd).source_x, (*cmd).source_y);
        gl_sys::glUniform2i(
            (*gl).loc_tex_size,
            (*cmd).width as GLint,
            (*cmd).height as GLint,
        );
        gl_sys::glUniform4i(
            (*gl).loc_dst_rect,
            (*cmd).dst_l,
            (*cmd).dst_t,
            (*cmd).dst_r - (*cmd).dst_l,
            (*cmd).dst_b - (*cmd).dst_t,
        );
        gl_sys::glUniform2i(
            (*gl).loc_flip,
            if (*cmd).flip_h { 1 } else { 0 },
            if (*cmd).flip_v { 1 } else { 0 },
        );
        gl_sys::glUniform1ui((*gl).loc_ink, (*cmd).ink);
        gl_sys::glUniform1ui((*gl).loc_opacity, (*cmd).opacity);
        gl_sys::glUniform1ui((*gl).loc_depth, (*cmd).depth);
        let flags: GLuint = (if (*cmd).d85 { 1 } else { 0 })
            | (if (*cmd).force_opaque { 2 } else { 0 })
            | (if (*cmd).is_ink36 { 4 } else { 0 })
            | (if (*cmd).colorize { 8 } else { 0 })
            | (if (*cmd).has_quad { 16 } else { 0 });
        gl_sys::glUniform1ui((*gl).loc_flags, flags);
        gl_sys::glUniform3ui(
            (*gl).loc_fore,
            (*cmd).fore_rgb & 255,
            ((*cmd).fore_rgb >> 8) & 255,
            ((*cmd).fore_rgb >> 16) & 255,
        );
        gl_sys::glUniform3ui(
            (*gl).loc_back,
            (*cmd).back_rgb & 255,
            ((*cmd).back_rgb >> 8) & 255,
            ((*cmd).back_rgb >> 16) & 255,
        );
        gl_sys::glUniform3ui(
            (*gl).loc_ink36_key,
            (*cmd).ink36_key_rgb & 255,
            ((*cmd).ink36_key_rgb >> 8) & 255,
            ((*cmd).ink36_key_rgb >> 16) & 255,
        );
        gl_sys::glUniform3ui(
            (*gl).loc_ink36_fore,
            (*cmd).ink36_fore_rgb & 255,
            ((*cmd).ink36_fore_rgb >> 8) & 255,
            ((*cmd).ink36_fore_rgb >> 16) & 255,
        );

        let quad: [f32; 8] = if (*cmd).has_quad {
            (*cmd).quad
        } else {
            [
                (*cmd).dst_l as f32,
                (*cmd).dst_t as f32,
                (*cmd).dst_r as f32,
                (*cmd).dst_t as f32,
                (*cmd).dst_r as f32,
                (*cmd).dst_b as f32,
                (*cmd).dst_l as f32,
                (*cmd).dst_b as f32,
            ]
        };
        gl_sys::glUniform2fv((*gl).loc_quad, 4, quad.as_ptr());
        gl_sys::glDrawArrays(GL_TRIANGLES, 0, 6);
        true
    }
}

unsafe fn upload_r8_plane(
    tex: GLuint,
    w: c_uint,
    h: c_uint,
    stride: c_uint,
    plane: *const u8,
    alloc: bool,
) {
    unsafe {
        gl_sys::glBindTexture(GL_TEXTURE_2D, tex);
        gl_sys::glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
        gl_sys::glPixelStorei(
            GL_UNPACK_ROW_LENGTH,
            if stride != 0 && stride != w {
                stride as GLint
            } else {
                0
            },
        );
        if alloc {
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            gl_sys::glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_R8,
                w as GLsizei,
                h as GLsizei,
                0,
                GL_RED,
                GL_UNSIGNED_BYTE,
                plane.cast(),
            );
        } else {
            gl_sys::glTexSubImage2D(
                GL_TEXTURE_2D,
                0,
                0,
                0,
                w as GLsizei,
                h as GLsizei,
                GL_RED,
                GL_UNSIGNED_BYTE,
                plane.cast(),
            );
        }
        gl_sys::glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
        gl_sys::glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
    }
}

unsafe extern "C" fn gl_draw_video_yuv(ctx: *mut c_void, cmd: *const wc_gpu_video_yuv_t) -> bool {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() || cmd.is_null() {
        return false;
    }
    unsafe {
        if !(*gl).scene_bound
            || (*cmd).y.is_null()
            || (*cmd).u.is_null()
            || (*cmd).v.is_null()
            || (*cmd).width == 0
            || (*cmd).height == 0
        {
            return false;
        }
        if (*cmd).width as GLint > (*gl).max_tex_size || (*cmd).height as GLint > (*gl).max_tex_size
        {
            return false;
        }
        let uv_w = ((*cmd).width + 1) / 2;
        let uv_h = ((*cmd).height + 1) / 2;
        if (*gl).video_y_tex == 0 {
            let mut t = [0 as GLuint; 3];
            gl_sys::glGenTextures(3, t.as_mut_ptr());
            (*gl).video_y_tex = t[0];
            (*gl).video_u_tex = t[1];
            (*gl).video_v_tex = t[2];
            if (*gl).video_y_tex == 0 || (*gl).video_u_tex == 0 || (*gl).video_v_tex == 0 {
                return false;
            }
        }
        let realloc_tex = (*gl).video_w != (*cmd).width || (*gl).video_h != (*cmd).height;
        if realloc_tex || (*gl).video_rev != (*cmd).revision || (*cmd).revision == 0 {
            upload_r8_plane(
                (*gl).video_y_tex,
                (*cmd).width,
                (*cmd).height,
                (*cmd).y_stride,
                (*cmd).y,
                realloc_tex,
            );
            upload_r8_plane(
                (*gl).video_u_tex,
                uv_w,
                uv_h,
                (*cmd).u_stride,
                (*cmd).u,
                realloc_tex,
            );
            upload_r8_plane(
                (*gl).video_v_tex,
                uv_w,
                uv_h,
                (*cmd).v_stride,
                (*cmd).v,
                realloc_tex,
            );
            (*gl).video_w = (*cmd).width;
            (*gl).video_h = (*cmd).height;
            (*gl).video_rev = (*cmd).revision;
        }
        gl_sys::glScissor(
            (*cmd).clip_l,
            (*cmd).clip_t,
            (*cmd).clip_r - (*cmd).clip_l,
            (*cmd).clip_b - (*cmd).clip_t,
        );
        if (*gl).bound_prog != (*gl).yuv_prog {
            gl_sys::glUseProgram((*gl).yuv_prog);
            (*gl).bound_prog = (*gl).yuv_prog;
            if !(*gl).yuv_inv_set {
                gl_sys::glUniform2f(
                    (*gl).loc_yuv_inv_stage,
                    2.0 / (*gl).stage_w as f32,
                    2.0 / (*gl).stage_h as f32,
                );
                gl_sys::glUniform1i((*gl).loc_yuv_y, 0);
                gl_sys::glUniform1i((*gl).loc_yuv_u, 1);
                gl_sys::glUniform1i((*gl).loc_yuv_v, 2);
                (*gl).yuv_inv_set = true;
            }
        }
        let quad: [f32; 8] = if (*cmd).has_quad {
            (*cmd).quad
        } else {
            [
                (*cmd).dst_l as f32,
                (*cmd).dst_t as f32,
                (*cmd).dst_r as f32,
                (*cmd).dst_t as f32,
                (*cmd).dst_r as f32,
                (*cmd).dst_b as f32,
                (*cmd).dst_l as f32,
                (*cmd).dst_b as f32,
            ]
        };
        gl_sys::glUniform2fv((*gl).loc_yuv_quad, 4, quad.as_ptr());
        gl_sys::glActiveTexture(GL_TEXTURE0);
        gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).video_y_tex);
        gl_sys::glActiveTexture(GL_TEXTURE1);
        gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).video_u_tex);
        gl_sys::glActiveTexture(GL_TEXTURE2);
        gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).video_v_tex);
        gl_sys::glUniform2i(
            (*gl).loc_yuv_size,
            (*cmd).width as GLint,
            (*cmd).height as GLint,
        );
        gl_sys::glUniform2i((*gl).loc_yuv_uv_size, uv_w as GLint, uv_h as GLint);
        gl_sys::glUniform2i(
            (*gl).loc_yuv_flip,
            if (*cmd).flip_h { 1 } else { 0 },
            if (*cmd).flip_v { 1 } else { 0 },
        );
        gl_sys::glUniform1ui((*gl).loc_yuv_opacity, (*cmd).opacity);
        gl_sys::glDrawArrays(GL_TRIANGLES, 0, 6);
        gl_sys::glActiveTexture(GL_TEXTURE0);
        true
    }
}

unsafe extern "C" fn gl_upload_rect(
    ctx: *mut c_void,
    stage_pixels: *const u32,
    stage_w: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
) {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() {
        return;
    }
    unsafe {
        if (*gl).scene_tex == 0 || r <= l || b <= t {
            return;
        }
        gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).scene_tex);
        gl_sys::glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
        gl_sys::glPixelStorei(GL_UNPACK_ROW_LENGTH, stage_w as GLint);
        gl_sys::glTexSubImage2D(
            GL_TEXTURE_2D,
            0,
            l,
            t,
            r - l,
            b - t,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            stage_pixels
                .add((t as usize) * (stage_w as usize) + (l as usize))
                .cast(),
        );
        gl_sys::glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    }
}

unsafe extern "C" fn gl_readback_rect(
    ctx: *mut c_void,
    stage_pixels: *mut u32,
    stage_w: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
) -> bool {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() {
        return false;
    }
    unsafe {
        if (*gl).scene_fbo == 0 || !(*gl).context_ready || r <= l || b <= t {
            return false;
        }
        let was_bound = (*gl).scene_bound;
        if !was_bound {
            gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, (*gl).scene_fbo);
        }
        gl_sys::glPixelStorei(GL_PACK_ALIGNMENT, 4);
        gl_sys::glPixelStorei(GL_PACK_ROW_LENGTH, stage_w as GLint);
        gl_sys::glReadPixels(
            l,
            t,
            r - l,
            b - t,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            stage_pixels
                .add((t as usize) * (stage_w as usize) + (l as usize))
                .cast(),
        );
        gl_sys::glPixelStorei(GL_PACK_ROW_LENGTH, 0);
        if !was_bound {
            gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, 0);
        }
        true
    }
}

unsafe extern "C" fn gl_evict_texture(ctx: *mut c_void, tex_id: u32) {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() || tex_id == 0 {
        return;
    }
    unsafe {
        let Some(slot) = tex_find_slot(gl, tex_id) else {
            return;
        };
        let current = (*gl).context_ready
            && ((*gl).surface_ready || (*gl).pbuffer != EGL_NO_SURFACE)
            && gl_sys::eglGetCurrentContext() == (*gl).context;
        tex_evict_slot(gl, slot, current);
    }
}

unsafe extern "C" fn gl_end_scene(ctx: *mut c_void) {
    let gl = ctx as *mut d64_gl_t;
    if gl.is_null() {
        return;
    }
    unsafe {
        if !(*gl).scene_bound {
            return;
        }
        gl_sys::glBindVertexArray(0);
        gl_sys::glDisable(GL_SCISSOR_TEST);
        gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, 0);
        (*gl).bound_prog = 0;
        (*gl).scene_bound = false;
    }
}

// ---- Presentation & cursor overlay ----

unsafe fn draw_cursor_overlay(gl: *mut d64_gl_t, cursor: *const wc_gpu_cursor_t) {
    unsafe {
        if cursor.is_null() || !(*cursor).active || (*cursor).width == 0 || (*cursor).height == 0 {
            return;
        }
        if (*gl).cursor_tex == 0 {
            gl_sys::glGenTextures(1, &mut (*gl).cursor_tex);
        }
        if (*gl).cursor_tex == 0 {
            return;
        }
        if (*gl).cursor_key != (*cursor).key
            || (*gl).cursor_w != (*cursor).width
            || (*gl).cursor_h != (*cursor).height
        {
            let realloc_tex = (*gl).cursor_w != (*cursor).width || (*gl).cursor_h != (*cursor).height;
            upload_texture_pixels(
                (*gl).cursor_tex,
                (*cursor).width,
                (*cursor).height,
                (*cursor).width,
                (*cursor).pixels.as_ptr(),
                realloc_tex,
            );
            (*gl).cursor_key = (*cursor).key;
            (*gl).cursor_w = (*cursor).width;
            (*gl).cursor_h = (*cursor).height;
        }
        gl_sys::glDisable(GL_BLEND);
        gl_sys::glUseProgram((*gl).cursor_prog);
        gl_sys::glUniform2f(
            (*gl).loc_cursor_inv_stage,
            2.0 / (*gl).stage_w as f32,
            2.0 / (*gl).stage_h as f32,
        );
        gl_sys::glActiveTexture(GL_TEXTURE0);
        gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).cursor_tex);
        gl_sys::glUniform1i((*gl).loc_cursor_tex, 0);
        gl_sys::glActiveTexture(GL_TEXTURE1);
        gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).scene_tex);
        gl_sys::glUniform1i((*gl).loc_cursor_scene, 1);
        gl_sys::glUniform2i(
            (*gl).loc_cursor_size,
            (*cursor).width as GLint,
            (*cursor).height as GLint,
        );
        gl_sys::glUniform2i(
            (*gl).loc_cursor_stage_size,
            (*gl).stage_w as GLint,
            (*gl).stage_h as GLint,
        );

        let x0 = (*cursor).x as f32;
        let y0 = (*cursor).y as f32;
        let x1 = ((*cursor).x + (*cursor).width as c_int) as f32;
        let y1 = ((*cursor).y + (*cursor).height as c_int) as f32;
        let quad: [f32; 8] = [x0, y0, x1, y0, x1, y1, x0, y1];
        gl_sys::glUniform2fv((*gl).loc_cursor_quad, 4, quad.as_ptr());
        gl_sys::glBindVertexArray((*gl).vao);
        gl_sys::glDrawArrays(GL_TRIANGLES, 0, 6);
        gl_sys::glBindVertexArray(0);
        gl_sys::glActiveTexture(GL_TEXTURE0);
    }
}

unsafe fn present_to_default_fb(
    gl: *mut d64_gl_t,
    gpu_rendered: bool,
    cpu_pixels: *const u32,
    dirty_rect: *const c_int,
    cursor: *const wc_gpu_cursor_t,
) -> bool {
    if gl.is_null() {
        return false;
    }
    unsafe {
        if !(*gl).surface_ready
            || !(*gl).context_ready
            || (*gl).stage_w == 0
            || (*gl).stage_h == 0
        {
            return false;
        }
        flush_pending_deletes(gl);
        let source_tex: GLuint;
        if !gpu_rendered {
            if cpu_pixels.is_null() {
                return false;
            }
            let mut l: c_int = 0;
            let mut t: c_int = 0;
            let mut r: c_int = (*gl).stage_w as c_int;
            let mut b: c_int = (*gl).stage_h as c_int;
            if (*gl).cpu_stage_valid && !dirty_rect.is_null() {
                let d0 = *dirty_rect;
                let d1 = *dirty_rect.add(1);
                let d2 = *dirty_rect.add(2);
                let d3 = *dirty_rect.add(3);
                l = if d0 < 0 { 0 } else { d0 };
                t = if d1 < 0 { 0 } else { d1 };
                r = if d2 > (*gl).stage_w as c_int {
                    (*gl).stage_w as c_int
                } else {
                    d2
                };
                b = if d3 > (*gl).stage_h as c_int {
                    (*gl).stage_h as c_int
                } else {
                    d3
                };
            }
            if r > l && b > t {
                gl_sys::glBindTexture(GL_TEXTURE_2D, (*gl).stage_tex);
                gl_sys::glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
                gl_sys::glPixelStorei(GL_UNPACK_ROW_LENGTH, (*gl).stage_w as GLint);
                gl_sys::glTexSubImage2D(
                    GL_TEXTURE_2D,
                    0,
                    l,
                    t,
                    r - l,
                    b - t,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    cpu_pixels
                        .add((t as usize) * ((*gl).stage_w as usize) + (l as usize))
                        .cast(),
                );
                gl_sys::glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
            }
            (*gl).cpu_stage_valid = true;
            source_tex = (*gl).stage_tex;
        } else {
            (*gl).cpu_stage_valid = false;
            source_tex = (*gl).scene_tex;
        }

        gl_sys::glBindFramebuffer(GL_FRAMEBUFFER, 0);
        gl_sys::glDisable(GL_SCISSOR_TEST);
        gl_sys::glDisable(GL_DEPTH_TEST);
        gl_sys::glDisable(GL_CULL_FACE);
        gl_sys::glDisable(GL_BLEND);
        gl_sys::glViewport(0, 0, (*gl).surface_w, (*gl).surface_h);
        gl_sys::glUseProgram((*gl).present_prog);
        gl_sys::glActiveTexture(GL_TEXTURE0);
        gl_sys::glBindTexture(GL_TEXTURE_2D, source_tex);
        let filter = if (*gl).surface_w == (*gl).stage_w as c_int
            && (*gl).surface_h == (*gl).stage_h as c_int
        {
            GL_NEAREST
        } else {
            GL_LINEAR
        };
        let cached_filter = if gpu_rendered {
            &mut (*gl).present_filter_scene
        } else {
            &mut (*gl).present_filter_stage
        };
        if *cached_filter != filter {
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, filter as GLint);
            gl_sys::glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, filter as GLint);
            *cached_filter = filter;
        }
        (*gl).bound_prog = 0;
        gl_sys::glUniform1i((*gl).loc_present_tex, 0);
        gl_sys::glBindVertexArray((*gl).vao);
        gl_sys::glDrawArrays(GL_TRIANGLES, 0, 3);
        gl_sys::glBindVertexArray(0);

        if gpu_rendered && !cursor.is_null() && (*cursor).active {
            draw_cursor_overlay(gl, cursor);
        }
        true
    }
}

// ---- Public C API (gl_renderer.h) ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_create(texture_budget: usize) -> *mut d64_gl_t {
    unsafe {
        let gl = libc::calloc(1, size_of::<d64_gl_t>()) as *mut d64_gl_t;
        if gl.is_null() {
            return null_mut();
        }
        (*gl).display = EGL_NO_DISPLAY;
        (*gl).context = EGL_NO_CONTEXT;
        (*gl).surface = EGL_NO_SURFACE;
        (*gl).pbuffer = EGL_NO_SURFACE;
        (*gl).tex_budget = if texture_budget != 0 {
            texture_budget
        } else {
            64 * 1024 * 1024
        };
        gl
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_destroy(gl: *mut d64_gl_t) {
    if gl.is_null() {
        return;
    }
    unsafe {
        teardown_egl(gl);
        libc::free(gl.cast());
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_gpu(gl: *mut d64_gl_t) -> wc_gpu_t {
    if gl.is_null() {
        return unsafe { zeroed() };
    }
    wc_gpu_t {
        ctx: gl.cast(),
        begin_scene: Some(gl_begin_scene),
        clear_rect: Some(gl_clear_rect),
        draw_bitmap: Some(gl_draw_bitmap),
        draw_video_yuv: Some(gl_draw_video_yuv),
        upload_rect: Some(gl_upload_rect),
        readback_rect: Some(gl_readback_rect),
        evict_texture: Some(gl_evict_texture),
        end_scene: Some(gl_end_scene),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_detach(gl: *mut d64_gl_t) {
    if gl.is_null() {
        return;
    }
    unsafe {
        if (*gl).display != EGL_NO_DISPLAY && (*gl).surface != EGL_NO_SURFACE {
            if (*gl).pbuffer != EGL_NO_SURFACE && (*gl).context != EGL_NO_CONTEXT {
                gl_sys::eglMakeCurrent((*gl).display, (*gl).pbuffer, (*gl).pbuffer, (*gl).context);
            } else {
                gl_sys::eglMakeCurrent(
                    (*gl).display,
                    EGL_NO_SURFACE,
                    EGL_NO_SURFACE,
                    EGL_NO_CONTEXT,
                );
            }
            gl_sys::eglDestroySurface((*gl).display, (*gl).surface);
            (*gl).surface = EGL_NO_SURFACE;
        }
        if !(*gl).attached_window.is_null() {
            gl_sys::ANativeWindow_release((*gl).attached_window);
            (*gl).attached_window = null_mut();
        }
        (*gl).attached_generation = 0;
        (*gl).surface_ready = false;
        (*gl).surface_w = 0;
        (*gl).surface_h = 0;
        (*gl).scene_bound = false;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_ready(gl: *const d64_gl_t) -> bool {
    if gl.is_null() {
        return false;
    }
    unsafe { (*gl).context_ready && (*gl).surface_ready }
}

#[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_prepare_headless(
    gl: *mut d64_gl_t,
    stage_w: c_uint,
    stage_h: c_uint,
) -> bool {
    if gl.is_null() || stage_w == 0 || stage_h == 0 {
        return false;
    }
    unsafe {
        if (*gl).failed {
            return false;
        }
        if !(*gl).context_ready {
            (*gl).display = gl_sys::eglGetPlatformDisplay(
                EGL_PLATFORM_SURFACELESS_MESA,
                EGL_DEFAULT_DISPLAY,
                null(),
            );
            if (*gl).display == EGL_NO_DISPLAY {
                (*gl).display = gl_sys::eglGetDisplay(EGL_DEFAULT_DISPLAY);
            }
            if (*gl).display == EGL_NO_DISPLAY
                || gl_sys::eglInitialize((*gl).display, null_mut(), null_mut()) != EGL_TRUE
            {
                let err = gl_sys::eglGetError();
                gl_sys::log_info(&format!("headless EGL display init failed (0x{err:x})"));
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            const ATTRIBS: [EGLint; 13] = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES3_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_NONE,
            ];
            let mut count: EGLint = 0;
            if gl_sys::eglChooseConfig(
                (*gl).display,
                ATTRIBS.as_ptr(),
                &mut (*gl).config,
                1,
                &mut count,
            ) != EGL_TRUE
                || count < 1
            {
                gl_sys::log_info("headless EGL ES3 pbuffer config unavailable");
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            const CTX_ATTRIBS: [EGLint; 3] = [EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE];
            (*gl).context = gl_sys::eglCreateContext(
                (*gl).display,
                (*gl).config,
                EGL_NO_CONTEXT,
                CTX_ATTRIBS.as_ptr(),
            );
            if (*gl).context == EGL_NO_CONTEXT {
                let err = gl_sys::eglGetError();
                gl_sys::log_info(&format!(
                    "headless EGL ES3 context creation failed (0x{err:x})"
                ));
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            (*gl).context_ready = true;
        }
        if !(*gl).surface_ready
            || (*gl).surface_w != stage_w as c_int
            || (*gl).surface_h != stage_h as c_int
        {
            if (*gl).surface != EGL_NO_SURFACE {
                gl_sys::eglMakeCurrent(
                    (*gl).display,
                    EGL_NO_SURFACE,
                    EGL_NO_SURFACE,
                    EGL_NO_CONTEXT,
                );
                gl_sys::eglDestroySurface((*gl).display, (*gl).surface);
                (*gl).surface = EGL_NO_SURFACE;
            }
            let pb_attribs: [EGLint; 5] = [
                EGL_WIDTH,
                stage_w as EGLint,
                EGL_HEIGHT,
                stage_h as EGLint,
                EGL_NONE,
            ];
            (*gl).surface =
                gl_sys::eglCreatePbufferSurface((*gl).display, (*gl).config, pb_attribs.as_ptr());
            if (*gl).surface == EGL_NO_SURFACE {
                let err = gl_sys::eglGetError();
                gl_sys::log_info(&format!("headless EGL pbuffer creation failed (0x{err:x})"));
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            if gl_sys::eglMakeCurrent((*gl).display, (*gl).surface, (*gl).surface, (*gl).context)
                != EGL_TRUE
            {
                let err = gl_sys::eglGetError();
                gl_sys::log_info(&format!("headless eglMakeCurrent failed (0x{err:x})"));
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            if (*gl).sprite_prog == 0 && !init_gl_programs(gl) {
                gl_sys::log_info("headless GLES program init failed");
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            (*gl).surface_w = stage_w as c_int;
            (*gl).surface_h = stage_h as c_int;
            (*gl).surface_ready = true;
            (*gl).cpu_stage_valid = false;
        }
        ensure_stage_resources(gl, stage_w, stage_h)
    }
}

#[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_prepare(
    _gl: *mut d64_gl_t,
    _window: *mut ANativeWindow,
    _generation: c_uint,
    _stage_w: c_uint,
    _stage_h: c_uint,
) -> bool {
    false
}

#[cfg(any(target_os = "android", not(feature = "gl-headless")))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_prepare(
    gl: *mut d64_gl_t,
    window: *mut ANativeWindow,
    generation: c_uint,
    stage_w: c_uint,
    stage_h: c_uint,
) -> bool {
    if gl.is_null() || window.is_null() {
        return false;
    }
    unsafe {
        if (*gl).failed {
            return false;
        }
        if !init_egl_context(gl) {
            return false;
        }
        if !(*gl).surface_ready
            || (*gl).attached_window != window
            || (*gl).attached_generation != generation
        {
            d64_gl_detach(gl);
            gl_sys::ANativeWindow_acquire(window);
            let surf = gl_sys::eglCreateWindowSurface(
                (*gl).display,
                (*gl).config,
                window.cast(),
                null(),
            );
            if surf == EGL_NO_SURFACE {
                let err = gl_sys::eglGetError();
                gl_sys::log_info(&format!("EGL window surface creation failed (0x{err:x})"));
                gl_sys::ANativeWindow_release(window);
                return false;
            }
            if gl_sys::eglMakeCurrent((*gl).display, surf, surf, (*gl).context) != EGL_TRUE {
                let err = gl_sys::eglGetError();
                gl_sys::log_info(&format!("eglMakeCurrent failed (0x{err:x})"));
                gl_sys::eglDestroySurface((*gl).display, surf);
                gl_sys::ANativeWindow_release(window);
                if err == EGL_CONTEXT_LOST {
                    teardown_egl(gl);
                }
                return false;
            }
            (*gl).surface = surf;
            (*gl).attached_window = window;
            (*gl).attached_generation = generation;
            gl_sys::eglSwapInterval((*gl).display, 0);
            if (*gl).sprite_prog == 0 && !init_gl_programs(gl) {
                gl_sys::log_info("GLES program init failed; falling back to CPU presentation");
                (*gl).failed = true;
                teardown_egl(gl);
                return false;
            }
            (*gl).surface_ready = true;
            (*gl).cpu_stage_valid = false;
        }
        let mut sw: EGLint = 0;
        let mut sh: EGLint = 0;
        gl_sys::eglQuerySurface((*gl).display, (*gl).surface, EGL_WIDTH, &mut sw);
        gl_sys::eglQuerySurface((*gl).display, (*gl).surface, EGL_HEIGHT, &mut sh);
        if sw > 0 && sh > 0 {
            (*gl).surface_w = sw as c_int;
            (*gl).surface_h = sh as c_int;
        } else {
            (*gl).surface_w = stage_w as c_int;
            (*gl).surface_h = stage_h as c_int;
        }
        ensure_stage_resources(gl, stage_w, stage_h)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_present(
    gl: *mut d64_gl_t,
    gpu_rendered: bool,
    cpu_pixels: *const u32,
    dirty_rect: *const c_int,
    cursor: *const wc_gpu_cursor_t,
) -> bool {
    unsafe {
        if !present_to_default_fb(gl, gpu_rendered, cpu_pixels, dirty_rect, cursor) {
            return false;
        }
        if gl_sys::eglSwapBuffers((*gl).display, (*gl).surface) != EGL_TRUE {
            let err = gl_sys::eglGetError();
            gl_sys::log_info(&format!("eglSwapBuffers failed (0x{err:x})"));
            if err == EGL_CONTEXT_LOST {
                teardown_egl(gl);
            } else {
                d64_gl_detach(gl);
            }
            return false;
        }
        true
    }
}

#[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gl_present_readback(
    gl: *mut d64_gl_t,
    gpu_rendered: bool,
    cpu_pixels: *const u32,
    dirty_rect: *const c_int,
    cursor: *const wc_gpu_cursor_t,
    out_rgba: *mut u32,
) -> bool {
    if out_rgba.is_null() {
        return false;
    }
    unsafe {
        if !present_to_default_fb(gl, gpu_rendered, cpu_pixels, dirty_rect, cursor) {
            return false;
        }
        let w = (*gl).surface_w as usize;
        let h = (*gl).surface_h as usize;
        let tmp = libc::malloc(w * h * size_of::<u32>()) as *mut u32;
        if tmp.is_null() {
            return false;
        }
        gl_sys::glPixelStorei(GL_PACK_ALIGNMENT, 4);
        gl_sys::glPixelStorei(GL_PACK_ROW_LENGTH, 0);
        gl_sys::glReadPixels(
            0,
            0,
            w as GLsizei,
            h as GLsizei,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            tmp.cast(),
        );
        for y in 0..h {
            core::ptr::copy_nonoverlapping(tmp.add((h - 1 - y) * w), out_rgba.add(y * w), w);
        }
        libc::free(tmp.cast());
        true
    }
}

// ---- Unit tests (ported from tests/native/test_android_gl.c) ----

#[cfg(all(test, not(target_os = "android"), not(feature = "gl-headless")))]
mod tests {
    use super::*;
    use core::ptr;
    use director64_runtime::c_abi::{
        WC_MAX_HEIGHT, WC_MAX_WIDTH, dg_cast_t, dg_enter, dg_films_dispose, dg_frame_t,
        dg_images_dispose, dg_init_profile, dg_member_t, dg_movie_t, dg_platform_t, dg_profile_t,
        dg_runtime_t, dg_sprite_changed, dg_sprite_t, lv_init_profile, lv_movie_t, lv_runtime_t,
        lv_services_t, wc_capture_stage, wc_gpu_rendered, wc_host_t, wc_init_stage, wc_release,
        wc_render, wc_set_gpu, wc_t, wc_text_style_t,
    };
    use std::sync::Mutex;

    fn sw_rgba_blend(destination: u32, source: u32, alpha: u32) -> u32 {
        if alpha == 0 {
            return destination;
        }
        if alpha == 255 {
            return source | 0xff00_0000;
        }
        if (destination >> 24) == 255 {
            let inv = 255 - alpha;
            let rb = (source & 0x00ff_00ff) * alpha
                + (destination & 0x00ff_00ff) * inv
                + 0x007f_007f;
            let rb = ((rb + 0x0001_0001 + ((rb >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff;
            let g = ((source >> 8) & 0xff) * alpha + ((destination >> 8) & 0xff) * inv + 127;
            let g = (g + 1 + (g >> 8)) & 0xff00;
            return 0xff00_0000 | rb | g;
        }
        let remaining = (destination >> 24) * (255 - alpha);
        let output_alpha = alpha + (remaining + 127) / 255;
        if output_alpha == 0 {
            return destination;
        }
        let mut result = output_alpha << 24;
        for shift in [0u32, 8, 16] {
            let sc = (source >> shift) & 255;
            let dc = (destination >> shift) & 255;
            result |= ((sc * alpha + (dc * remaining + 127) / 255 + output_alpha / 2)
                / output_alpha)
                << shift;
        }
        result
    }

    fn sw_rgba_ink_v(
        d85: bool,
        destination: u32,
        source: u32,
        ink: u32,
        coverage: u32,
        opacity: u32,
        foreground: u32,
        background: u32,
    ) -> u32 {
        if coverage == 0 || opacity == 0 {
            return destination;
        }
        let mut result = 0xff00_0000u32;
        for shift in [0u32, 8, 16] {
            let mut sc = (source >> shift) & 255;
            let dc = (destination >> shift) & 255;
            let fc = (foreground >> shift) & 255;
            let bc = (background >> shift) & 255;
            if d85 && ink != 40 && ink != 41 {
                sc = (sc & bc) | ((255 - sc) & fc);
            }
            let val = if opacity < 100 {
                if d85 {
                    let w = (opacity * 255 + 49) / 100;
                    (sc * w + dc * (256 - w)) >> 8
                } else {
                    (sc * opacity + dc * (100 - opacity)) / 100
                }
            } else {
                sc
            };
            let cov_val = if d85 && ink == 9 {
                let w = coverage + u32::from(coverage == 255);
                (val * w + dc * (256 - w)) >> 8
            } else {
                (val * coverage + dc * (255 - coverage)) / 255
            };
            result |= cov_val << shift;
        }
        result
    }

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    const fn dg_id(file: u32, cast: u32, num: u32) -> u32 {
        (file << 21) | (cast << 16) | num
    }

    fn d85_profile() -> dg_profile_t {
        dg_profile_t {
            version: 10,
            extended_d6: true,
            full_engine: true,
            d85: true,
            stage_width: 800,
            stage_height: 600,
            source_cursor_mask: 0,
            color_depth: 32,
            stream_paths: false,
            save_slot_bytes: 0,
            media_root: null(),
        }
    }

    #[test]
    fn gl_lifecycle_and_cache() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        gl_sys::mock_reset();

        unsafe {
            let mut win1 = ANativeWindow { refs: 1 };
            let mut win2 = ANativeWindow { refs: 1 };
            // Budget for 4 16x16 RGBA textures (4 * 1024 = 4096 bytes).
            let gl = d64_gl_create(4096);
            assert!(!gl.is_null());
            let gpu = d64_gl_gpu(gl);

            // Attach first surface.
            assert!(d64_gl_prepare(gl, &mut win1, 1, 800, 600));
            assert!(d64_gl_ready(gl));
            assert_eq!(win1.refs, 2);
            gl_sys::with_mock(|m| {
                assert_eq!(m.ctx_creates, 1);
                assert_eq!(m.win_surf_creates, 1);
            });

            // Draw cached bitmap twice: second draw must reuse VRAM texture (0 new uploads).
            let tex_pixels = [0xffff_ffffu32; 16 * 16];
            assert!((gpu.begin_scene.unwrap())(gpu.ctx, 800, 600));
            (gpu.clear_rect.unwrap())(gpu.ctx, 0, 0, 800, 600, 0xff10_2030);
            let mut cmd = wc_gpu_bitmap_t {
                tex_id: 10,
                pixels: tex_pixels.as_ptr(),
                width: 16,
                height: 16,
                stride: 16,
                source_width: 16,
                source_height: 16,
                source_x: 0,
                source_y: 0,
                dst_l: 0,
                dst_t: 0,
                dst_r: 16,
                dst_b: 16,
                clip_l: 0,
                clip_t: 0,
                clip_r: 800,
                clip_b: 600,
                ink: 0,
                opacity: 100,
                fore_rgb: 0,
                back_rgb: 0x00ff_ffff,
                ink36_key_rgb: 0,
                ink36_fore_rgb: 0,
                depth: 0,
                d85: false,
                force_opaque: false,
                is_ink36: false,
                colorize: false,
                flip_h: false,
                flip_v: false,
                has_quad: false,
                quad: [0.0; 8],
            };
            let uploads_before = gl_sys::with_mock(|m| m.tex_image_uploads);
            assert!((gpu.draw_bitmap.unwrap())(gpu.ctx, &cmd));
            assert_eq!(
                gl_sys::with_mock(|m| m.tex_image_uploads),
                uploads_before + 1
            );
            assert!((gpu.draw_bitmap.unwrap())(gpu.ctx, &cmd));
            assert_eq!(
                gl_sys::with_mock(|m| m.tex_image_uploads),
                uploads_before + 1
            );

            // Oversized texture exceeding GL_MAX_TEXTURE_SIZE must reject cleanly for CPU fallback.
            let mut huge = cmd;
            huge.width = 4096;
            assert!(!(gpu.draw_bitmap.unwrap())(gpu.ctx, &huge));

            // Transient texture (tex_id == 0) reuses single GL texture via sub-image on same size.
            let mut video = cmd;
            video.tex_id = 0;
            let creates_before = gl_sys::with_mock(|m| m.tex_creates);
            let subs_before = gl_sys::with_mock(|m| m.tex_sub_uploads);
            assert!((gpu.draw_bitmap.unwrap())(gpu.ctx, &video));
            assert_eq!(gl_sys::with_mock(|m| m.tex_creates), creates_before + 1);
            assert!((gpu.draw_bitmap.unwrap())(gpu.ctx, &video));
            assert_eq!(gl_sys::with_mock(|m| m.tex_creates), creates_before + 1);
            assert_eq!(gl_sys::with_mock(|m| m.tex_sub_uploads), subs_before + 1);

            // Push 8 cached textures through a 4-texture budget: LRU eviction keeps tex_bytes <= budget.
            for id in 1..=8u32 {
                cmd.tex_id = id;
                assert!((gpu.draw_bitmap.unwrap())(gpu.ctx, &cmd));
            }
            assert!((*gl).tex_bytes <= 4096);

            // GPU YUV420 video upload: uploads 3 R8 planes once per revision, skips upload on same revision!
            let y_plane = [128u8; 16 * 16];
            let u_plane = [128u8; 8 * 8];
            let v_plane = [128u8; 8 * 8];
            let mut yuv = wc_gpu_video_yuv_t {
                y: y_plane.as_ptr(),
                u: u_plane.as_ptr(),
                v: v_plane.as_ptr(),
                width: 16,
                height: 16,
                y_stride: 16,
                u_stride: 8,
                v_stride: 8,
                revision: 1,
                dst_l: 0,
                dst_t: 0,
                dst_r: 32,
                dst_b: 32,
                clip_l: 0,
                clip_t: 0,
                clip_r: 800,
                clip_b: 600,
                opacity: 100,
                flip_h: false,
                flip_v: false,
                has_quad: false,
                quad: [0.0; 8],
            };
            let (img_up, sub_up) = gl_sys::with_mock(|m| (m.tex_image_uploads, m.tex_sub_uploads));
            assert!((gpu.draw_video_yuv.unwrap())(gpu.ctx, &yuv));
            assert_eq!(gl_sys::with_mock(|m| m.tex_image_uploads), img_up + 3);
            assert!((gpu.draw_video_yuv.unwrap())(gpu.ctx, &yuv));
            assert_eq!(
                gl_sys::with_mock(|m| (m.tex_image_uploads, m.tex_sub_uploads)),
                (img_up + 3, sub_up)
            );
            yuv.revision = 2;
            assert!((gpu.draw_video_yuv.unwrap())(gpu.ctx, &yuv));
            assert_eq!(gl_sys::with_mock(|m| m.tex_sub_uploads), sub_up + 3);
            (gpu.end_scene.unwrap())(gpu.ctx);

            // Present GPU scene with cursor overlay; second frame with same cursor key skips re-upload.
            let mut cur = wc_gpu_cursor_t {
                active: true,
                x: 100,
                y: 100,
                width: 16,
                height: 16,
                key: 77,
                pixels: [0; 4096],
            };
            let cur_uploads = gl_sys::with_mock(|m| m.tex_image_uploads + m.tex_sub_uploads);
            assert!(d64_gl_present(gl, true, null(), null(), &cur));
            assert_eq!(
                gl_sys::with_mock(|m| m.tex_image_uploads + m.tex_sub_uploads),
                cur_uploads + 1
            );
            cur.x = 120;
            assert!(d64_gl_present(gl, true, null(), null(), &cur));
            assert_eq!(
                gl_sys::with_mock(|m| m.tex_image_uploads + m.tex_sub_uploads),
                cur_uploads + 1
            );

            // CPU-mode present: first frame uploads full stage, second frame uploads only dirty_rect.
            let cpu_stage = vec![0u32; 800 * 600];
            let dirty: [c_int; 4] = [40, 50, 90, 110];
            assert!(d64_gl_present(
                gl,
                false,
                cpu_stage.as_ptr(),
                dirty.as_ptr(),
                null()
            ));
            gl_sys::with_mock(|m| {
                assert_eq!((m.last_sub_x, m.last_sub_y, m.last_sub_w, m.last_sub_h), (0, 0, 800, 600));
            });
            assert!(d64_gl_present(
                gl,
                false,
                cpu_stage.as_ptr(),
                dirty.as_ptr(),
                null()
            ));
            gl_sys::with_mock(|m| {
                assert_eq!(
                    (m.last_sub_x, m.last_sub_y, m.last_sub_w, m.last_sub_h),
                    (40, 50, 50, 60)
                );
                assert_eq!(m.unpack_row_length, 0);
            });

            // Replace surface: must release win1 ref, acquire win2 ref, and keep EGLContext alive!
            assert!(d64_gl_prepare(gl, &mut win2, 2, 800, 600));
            assert_eq!((win1.refs, win2.refs), (1, 2));
            gl_sys::with_mock(|m| {
                assert_eq!((m.ctx_creates, m.win_surf_creates, m.win_surf_destroys), (1, 2, 1));
            });

            // Evicting while detached queues pending_deletes and flushes on next begin_scene.
            d64_gl_detach(gl);
            assert_eq!(win2.refs, 1);
            assert!(!d64_gl_ready(gl));
            gl_sys::with_mock(|m| m.current_ctx = 0);
            let del_before = gl_sys::with_mock(|m| m.tex_deletes);
            (gpu.evict_texture.unwrap())(gpu.ctx, 8);
            assert_eq!(gl_sys::with_mock(|m| m.tex_deletes), del_before);
            assert_eq!((*gl).pending_delete_count, 1);
            assert!(d64_gl_prepare(gl, &mut win2, 3, 800, 600));
            assert!((gpu.begin_scene.unwrap())(gpu.ctx, 800, 600));
            assert_eq!(gl_sys::with_mock(|m| m.tex_deletes), del_before + 1);
            assert_eq!((*gl).pending_delete_count, 0);
            (gpu.end_scene.unwrap())(gpu.ctx);

            // EGL_BAD_SURFACE detaches surface without destroying EGLContext.
            gl_sys::with_mock(|m| m.swap_fail_err = EGL_BAD_SURFACE);
            assert!(!d64_gl_present(gl, true, null(), null(), null()));
            assert!(!d64_gl_ready(gl));
            assert_eq!(win2.refs, 1);
            assert_eq!(gl_sys::with_mock(|m| m.ctx_destroys), 0);

            // EGL_CONTEXT_LOST tears down EGL cleanly so caller can recover or fall back.
            assert!(d64_gl_prepare(gl, &mut win2, 4, 800, 600));
            gl_sys::with_mock(|m| m.swap_fail_err = EGL_CONTEXT_LOST);
            assert!(!d64_gl_present(gl, true, null(), null(), null()));
            assert!(!d64_gl_ready(gl));
            assert_eq!(win2.refs, 1);
            assert_eq!(gl_sys::with_mock(|m| m.ctx_destroys), 1);

            d64_gl_destroy(gl);
            assert_eq!((win1.refs, win2.refs), (1, 1));
        }
    }

    #[test]
    fn gl_init_failure_fallback() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        gl_sys::mock_reset();
        gl_sys::with_mock(|m| m.init_fail = 1);

        unsafe {
            let mut win = ANativeWindow { refs: 1 };
            let gl = d64_gl_create(4096);
            assert!(!gl.is_null());
            assert!(!d64_gl_prepare(gl, &mut win, 1, 640, 480));
            assert!(!d64_gl_ready(gl));
            assert_eq!(win.refs, 1);
            assert!(!d64_gl_present(gl, false, null(), null(), null()));
            d64_gl_destroy(gl);
            assert_eq!(win.refs, 1);
        }
    }

    // ---- Software GPU mock for compositor hybrid equivalence tests ----

    struct SwGpu {
        fbo: Vec<u32>,
        w: usize,
        h: usize,
        begin_calls: u32,
        clear_calls: u32,
        bitmap_calls: u32,
        upload_calls: u32,
        readback_calls: u32,
        evict_calls: u32,
    }

    impl SwGpu {
        fn new() -> Self {
            Self {
                fbo: vec![0; (WC_MAX_WIDTH as usize) * (WC_MAX_HEIGHT as usize)],
                w: 0,
                h: 0,
                begin_calls: 0,
                clear_calls: 0,
                bitmap_calls: 0,
                upload_calls: 0,
                readback_calls: 0,
                evict_calls: 0,
            }
        }
    }

    unsafe extern "C" fn sw_begin(ctx: *mut c_void, w: c_uint, h: c_uint) -> bool {
        let g = unsafe { &mut *(ctx as *mut SwGpu) };
        g.w = w as usize;
        g.h = h as usize;
        g.begin_calls += 1;
        true
    }

    unsafe extern "C" fn sw_clear(
        ctx: *mut c_void,
        l: c_int,
        t: c_int,
        r: c_int,
        b: c_int,
        rgba: u32,
    ) {
        let g = unsafe { &mut *(ctx as *mut SwGpu) };
        g.clear_calls += 1;
        for y in t..b {
            for x in l..r {
                g.fbo[(y as usize) * g.w + (x as usize)] = rgba;
            }
        }
    }

    unsafe extern "C" fn sw_draw_bitmap(ctx: *mut c_void, cmd: *const wc_gpu_bitmap_t) -> bool {
        let g = unsafe { &mut *(ctx as *mut SwGpu) };
        let cmd = unsafe { &*cmd };
        if cmd.has_quad {
            return false;
        }
        g.bitmap_calls += 1;
        for y in cmd.clip_t..cmd.clip_b {
            let mut sy = ((((y - cmd.dst_t) as i64 * 2 + 1) * cmd.source_height as i64)
                / ((cmd.dst_b - cmd.dst_t) as i64 * 2)) as c_uint;
            if sy >= cmd.source_height {
                sy = cmd.source_height - 1;
            }
            let ty = sy as c_int - cmd.source_y;
            if ty < 0 || ty >= cmd.height as c_int {
                continue;
            }
            for x in cmd.clip_l..cmd.clip_r {
                let mut sx = ((((x - cmd.dst_l) as i64 * 2 + 1) * cmd.source_width as i64)
                    / ((cmd.dst_r - cmd.dst_l) as i64 * 2)) as c_uint;
                if sx >= cmd.source_width {
                    sx = cmd.source_width - 1;
                }
                let tx = sx as c_int - cmd.source_x;
                if tx < 0 || tx >= cmd.width as c_int {
                    continue;
                }
                let px = unsafe {
                    *cmd.pixels
                        .add((ty as usize) * (cmd.stride as usize) + (tx as usize))
                };
                let cov = if cmd.force_opaque { 255 } else { px >> 24 };
                if cov == 0 {
                    continue;
                }
                if cmd.is_ink36 && (px & 0x00ff_ffff) == cmd.ink36_key_rgb {
                    continue;
                }
                let dst = &mut g.fbo[(y as usize) * g.w + (x as usize)];
                if cmd.d85 && (cmd.ink == 9 || cmd.opacity < 100 || cmd.colorize) {
                    *dst = sw_rgba_ink_v(
                        true,
                        *dst,
                        px,
                        cmd.ink,
                        cov,
                        cmd.opacity,
                        if cmd.colorize { cmd.fore_rgb } else { 0 },
                        if cmd.colorize { cmd.back_rgb } else { 0x00ff_ffff },
                    );
                } else {
                    let a = if cmd.opacity >= 100 {
                        cov
                    } else {
                        (cov * cmd.opacity) / 100
                    };
                    *dst = sw_rgba_blend(*dst, px & 0x00ff_ffff, a);
                }
            }
        }
        true
    }

    unsafe extern "C" fn sw_upload(
        ctx: *mut c_void,
        px: *const u32,
        sw: c_uint,
        l: c_int,
        t: c_int,
        r: c_int,
        b: c_int,
    ) {
        let g = unsafe { &mut *(ctx as *mut SwGpu) };
        g.upload_calls += 1;
        let len = (r - l) as usize;
        for y in t..b {
            unsafe {
                ptr::copy_nonoverlapping(
                    px.add((y as usize) * (sw as usize) + (l as usize)),
                    g.fbo.as_mut_ptr().add((y as usize) * g.w + (l as usize)),
                    len,
                );
            }
        }
    }

    unsafe extern "C" fn sw_readback(
        ctx: *mut c_void,
        px: *mut u32,
        sw: c_uint,
        l: c_int,
        t: c_int,
        r: c_int,
        b: c_int,
    ) -> bool {
        let g = unsafe { &mut *(ctx as *mut SwGpu) };
        g.readback_calls += 1;
        let len = (r - l) as usize;
        for y in t..b {
            unsafe {
                ptr::copy_nonoverlapping(
                    g.fbo.as_ptr().add((y as usize) * g.w + (l as usize)),
                    px.add((y as usize) * (sw as usize) + (l as usize)),
                    len,
                );
            }
        }
        true
    }

    unsafe extern "C" fn sw_evict(ctx: *mut c_void, _id: u32) {
        let g = unsafe { &mut *(ctx as *mut SwGpu) };
        g.evict_calls += 1;
    }

    unsafe extern "C" fn sw_end(_ctx: *mut c_void) {}

    unsafe extern "C" fn hybrid_asset(
        _ctx: *mut c_void,
        name: *const c_char,
        out: *mut u8,
        cap: u32,
    ) -> u32 {
        let w: u32 = 16;
        let h: u32 = 12;
        let bytes = 32 + w * h * 4;
        if out.is_null() {
            return bytes;
        }
        assert!(cap >= bytes);
        unsafe {
            ptr::write_bytes(out, 0, bytes as usize);
            ptr::copy_nonoverlapping(b"FDI2".as_ptr(), out, 4);
            *out.add(4) = (bytes >> 24) as u8;
            *out.add(5) = (bytes >> 16) as u8;
            *out.add(6) = (bytes >> 8) as u8;
            *out.add(7) = bytes as u8;
            *out.add(8) = (w >> 8) as u8;
            *out.add(9) = w as u8;
            *out.add(10) = (h >> 8) as u8;
            *out.add(11) = h as u8;
            *out.add(16) = 1;
            *out.add(19) = 32;
            let alt = CStr::from_ptr(name) == c"fg.fdi";
            for y in 0..h {
                for x in 0..w {
                    let p = out.add((32 + (y * w + x) * 4) as usize);
                    *p = if alt { 220 } else { 40 };
                    *p.add(1) = if alt { 60 } else { 120 };
                    *p.add(2) = if alt { 30 } else { 200 };
                    *p.add(3) = if alt && x == 0 {
                        0
                    } else if alt && x == 1 {
                        128
                    } else {
                        255
                    };
                }
            }
        }
        bytes
    }

    unsafe extern "C" fn mock_text_raster(
        _ctx: *mut c_void,
        _text: *const c_char,
        w: c_int,
        h: c_int,
        _style: *const wc_text_style_t,
        cov: *mut u8,
    ) -> bool {
        unsafe {
            ptr::write_bytes(cov, 0, (w as usize) * (h as usize));
            for y in 1..(h - 1) {
                for x in 1..(w - 1) {
                    *cov.add((y as usize) * (w as usize) + (x as usize)) =
                        if (x & 1) != 0 { 255 } else { 128 };
                }
            }
        }
        true
    }

    #[test]
    fn compositor_hybrid_equivalence() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let gpu_wc = libc::calloc(1, size_of::<wc_t>()) as *mut wc_t;
            let cpu_wc = libc::calloc(1, size_of::<wc_t>()) as *mut wc_t;
            let dir = libc::calloc(1, size_of::<dg_runtime_t>()) as *mut dg_runtime_t;
            let vals = libc::calloc(1, size_of::<lv_runtime_t>()) as *mut lv_runtime_t;
            let mut sw_gpu = Box::new(SwGpu::new());

            let mut pal = [0u32; 256];
            pal[0] = 0x00ff_ffff;
            pal[1] = 0x0000_0000;
            pal[2] = 0x0020_8040;

            let mut code: lv_movie_t = zeroed();
            code.name = c"GLTEST.DXR".as_ptr();
            let mut cast: dg_cast_t = zeroed();
            cast.name = c"Internal".as_ptr();
            cast.file = 1;
            cast.cast = 1;
            let score = [zeroed::<dg_frame_t>()];
            let mut members = [zeroed::<dg_member_t>(); 3];
            members[0].id = dg_id(1, 1, 1);
            members[0].number = 1;
            members[0].cast = 1;
            members[0].type_ = 1;
            members[0].width = 16;
            members[0].height = 12;
            members[0].asset = c"bg.fdi".as_ptr();

            members[1].id = dg_id(1, 1, 2);
            members[1].number = 2;
            members[1].cast = 1;
            members[1].type_ = 8;
            members[1].shape = 2;
            members[1].filled = 1;
            members[1].pattern = 1;

            members[2].id = dg_id(1, 1, 3);
            members[2].number = 3;
            members[2].cast = 1;
            members[2].type_ = 1;
            members[2].width = 16;
            members[2].height = 12;
            members[2].asset = c"fg.fdi".as_ptr();

            let mut movie: dg_movie_t = zeroed();
            movie.id = 1;
            movie.code = &code;
            movie.casts = &cast;
            movie.cast_count = 1;
            movie.members = members.as_ptr();
            movie.member_count = 3;
            movie.frames = score.as_ptr();
            movie.frame_count = 1;
            movie.palette = pal.as_ptr();
            movie.stage_color = 0x174c9a;

            let profile = d85_profile();
            lv_init_profile(vals, profile, zeroed::<lv_services_t>(), null_mut(), null(), 0, 1);
            dg_init_profile(dir, vals, profile, zeroed::<dg_platform_t>(), null_mut(), null(), 0, 1);
            assert!(dg_enter(dir, &movie, 1, null(), 0));

            let mut host: wc_host_t = zeroed();
            host.read = Some(hybrid_asset);
            wc_init_stage(gpu_wc, host, 4 * 1024 * 1024, 64, 48);
            wc_init_stage(cpu_wc, host, 4 * 1024 * 1024, 64, 48);
            wc_set_gpu(
                gpu_wc,
                wc_gpu_t {
                    ctx: (&mut *sw_gpu as *mut SwGpu).cast(),
                    begin_scene: Some(sw_begin),
                    clear_rect: Some(sw_clear),
                    draw_bitmap: Some(sw_draw_bitmap),
                    draw_video_yuv: None,
                    upload_rect: Some(sw_upload),
                    readback_rect: Some(sw_readback),
                    evict_texture: Some(sw_evict),
                    end_scene: Some(sw_end),
                },
            );

            // Scene with bitmap (GPU) -> oval shape (CPU sync) -> bitmap (GPU) in exact z-order!
            let set_sprite = |s: &mut dg_sprite_t, mem: u32, x: i16, y: i16, w: i16, h: i16, ink: u8, fore: u8| {
                *s = zeroed();
                s.value.member = mem;
                s.value.type_ = 16;
                s.value.x = x;
                s.value.y = y;
                s.value.width = w;
                s.value.height = h;
                s.value.stretch = 1;
                s.value.blend = 100;
                s.value.ink = ink;
                s.value.fore = fore;
                s.value.back = 0;
                s.visible = true;
                s.stretch = true;
            };
            set_sprite(&mut (*dir).sprites[1], dg_id(1, 1, 1), 12, 10, 16, 12, 0, 1);
            set_sprite(&mut (*dir).sprites[2], dg_id(1, 1, 2), 18, 14, 14, 10, 0, 2);
            set_sprite(&mut (*dir).sprites[3], dg_id(1, 1, 3), 20, 12, 16, 12, 8, 1);
            dg_sprite_changed(dir, 1);
            dg_sprite_changed(dir, 2);
            dg_sprite_changed(dir, 3);

            assert!(wc_render(gpu_wc, dir, 0, 0, false, 0));
            assert!(wc_render(cpu_wc, dir, 0, 0, false, 0));
            assert!(wc_gpu_rendered(gpu_wc));
            assert_eq!((sw_gpu.bitmap_calls, sw_gpu.readback_calls, sw_gpu.upload_calls), (2, 1, 1));
            assert_eq!(
                &sw_gpu.fbo[..64 * 48],
                core::slice::from_raw_parts(ptr::addr_of!((*cpu_wc).scene).cast::<u32>(), 64 * 48)
            );

            // Move bitmap sprite 3: exercises GPU incremental damage-rect path!
            (*dir).sprites[3].value.x += 6;
            dg_sprite_changed(dir, 3);
            assert!(wc_render(gpu_wc, dir, 0, 0, false, 0));
            assert!(wc_render(cpu_wc, dir, 0, 0, false, 0));
            assert_eq!(
                &sw_gpu.fbo[..64 * 48],
                core::slice::from_raw_parts(ptr::addr_of!((*cpu_wc).scene).cast::<u32>(), 64 * 48)
            );

            // Cursor-only frame: zero scene renders, GPU cursor descriptor updated.
            let begins = sw_gpu.begin_calls;
            assert!(wc_render(gpu_wc, dir, 30, 20, true, 0));
            assert_eq!(sw_gpu.begin_calls, begins);
            assert!((*gpu_wc).gpu_cursor.active);
            assert_eq!(((*gpu_wc).gpu_cursor.width, (*gpu_wc).gpu_cursor.height), (16, 16));

            // wc_capture_stage() must materialize GPU scene on demand and match CPU scene bit-for-bit.
            let reads_before = sw_gpu.readback_calls;
            wc_capture_stage(gpu_wc, dg_id(1, 1, 1));
            assert_eq!(sw_gpu.readback_calls, reads_before + 1);
            let snap = core::slice::from_raw_parts((*gpu_wc).stage_snapshot.pixels, 64 * 48);
            assert_eq!(
                snap,
                core::slice::from_raw_parts(ptr::addr_of!((*cpu_wc).scene).cast::<u32>(), 64 * 48)
            );

            wc_release(gpu_wc);
            assert!(sw_gpu.evict_calls >= 2);
            wc_release(cpu_wc);
            dg_films_dispose(dir);
            dg_images_dispose(dir);
            libc::free(gpu_wc.cast());
            libc::free(cpu_wc.cast());
            libc::free(dir.cast());
            libc::free(vals.cast());
        }
    }

    #[test]
    fn gpu_shapes_and_text_zero_readback() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        unsafe {
            let gpu_wc = libc::calloc(1, size_of::<wc_t>()) as *mut wc_t;
            let cpu_wc = libc::calloc(1, size_of::<wc_t>()) as *mut wc_t;
            let dir = libc::calloc(1, size_of::<dg_runtime_t>()) as *mut dg_runtime_t;
            let vals = libc::calloc(1, size_of::<lv_runtime_t>()) as *mut lv_runtime_t;
            let mut sw_gpu = Box::new(SwGpu::new());

            let mut pal = [0u32; 256];
            pal[0] = 0x00ff_ffff;
            pal[1] = 0x0000_0000;
            pal[2] = 0x0020_8040;
            pal[3] = 0x00c0_3010;

            let mut code: lv_movie_t = zeroed();
            code.name = c"RECTTEST.DXR".as_ptr();
            let mut cast: dg_cast_t = zeroed();
            cast.name = c"Internal".as_ptr();
            cast.file = 1;
            cast.cast = 1;
            let score = [zeroed::<dg_frame_t>()];
            let mut members = [zeroed::<dg_member_t>(); 3];
            members[0].id = dg_id(1, 1, 1);
            members[0].number = 1;
            members[0].cast = 1;
            members[0].type_ = 8;
            members[0].shape = 1;
            members[0].filled = 1;
            members[0].pattern = 1;

            members[1].id = dg_id(1, 1, 2);
            members[1].number = 2;
            members[1].cast = 1;
            members[1].type_ = 8;
            members[1].shape = 1;
            members[1].filled = 0;
            members[1].pattern = 1;

            members[2].id = dg_id(1, 1, 3);
            members[2].number = 3;
            members[2].cast = 1;
            members[2].type_ = 3;
            members[2].width = 24;
            members[2].height = 10;
            members[2].text = c"HI".as_ptr();

            let mut movie: dg_movie_t = zeroed();
            movie.id = 1;
            movie.code = &code;
            movie.casts = &cast;
            movie.cast_count = 1;
            movie.members = members.as_ptr();
            movie.member_count = 3;
            movie.frames = score.as_ptr();
            movie.frame_count = 1;
            movie.palette = pal.as_ptr();
            movie.stage_color = 0x174c9a;

            let profile = d85_profile();
            lv_init_profile(vals, profile, zeroed::<lv_services_t>(), null_mut(), null(), 0, 1);
            dg_init_profile(dir, vals, profile, zeroed::<dg_platform_t>(), null_mut(), null(), 0, 1);
            assert!(dg_enter(dir, &movie, 1, null(), 0));

            let mut host: wc_host_t = zeroed();
            host.text = Some(mock_text_raster);
            wc_init_stage(gpu_wc, host, 4 * 1024 * 1024, 64, 48);
            wc_init_stage(cpu_wc, host, 4 * 1024 * 1024, 64, 48);
            wc_set_gpu(
                gpu_wc,
                wc_gpu_t {
                    ctx: (&mut *sw_gpu as *mut SwGpu).cast(),
                    begin_scene: Some(sw_begin),
                    clear_rect: Some(sw_clear),
                    draw_bitmap: Some(sw_draw_bitmap),
                    draw_video_yuv: None,
                    upload_rect: Some(sw_upload),
                    readback_rect: Some(sw_readback),
                    evict_texture: Some(sw_evict),
                    end_scene: Some(sw_end),
                },
            );

            let set_sp = |s: &mut dg_sprite_t, mem: u32, x: i16, y: i16, w: i16, h: i16, blend: u8, ink: u8, fore: u8, thick: u8| {
                *s = zeroed();
                s.value.member = mem;
                s.value.type_ = 16;
                s.value.x = x;
                s.value.y = y;
                s.value.width = w;
                s.value.height = h;
                s.value.stretch = 1;
                s.value.blend = blend;
                s.value.ink = ink;
                s.value.fore = fore;
                s.value.back = 0;
                s.value.thickness = thick;
                s.visible = true;
                s.stretch = true;
            };
            set_sp(&mut (*dir).sprites[1], dg_id(1, 1, 1), 16, 12, 20, 14, 100, 0, 2, 2);
            set_sp(&mut (*dir).sprites[2], dg_id(1, 1, 1), 28, 20, 24, 16, 40, 0, 3, 2);
            set_sp(&mut (*dir).sprites[3], dg_id(1, 1, 2), 32, 24, 20, 16, 50, 0, 1, 3);
            set_sp(&mut (*dir).sprites[4], dg_id(1, 1, 3), 20, 32, 24, 10, 100, 8, 1, 0);
            for i in 1..=4 {
                dg_sprite_changed(dir, i);
            }

            assert!(wc_render(gpu_wc, dir, 0, 0, false, 0));
            assert!(wc_render(cpu_wc, dir, 0, 0, false, 0));
            assert!(wc_gpu_rendered(gpu_wc));
            assert_eq!((sw_gpu.readback_calls, sw_gpu.upload_calls), (0, 0));
            assert_eq!(
                &sw_gpu.fbo[..64 * 48],
                core::slice::from_raw_parts(ptr::addr_of!((*cpu_wc).scene).cast::<u32>(), 64 * 48)
            );

            wc_release(gpu_wc);
            wc_release(cpu_wc);
            dg_films_dispose(dir);
            dg_images_dispose(dir);
            libc::free(gpu_wc.cast());
            libc::free(cpu_wc.cast());
            libc::free(dir.cast());
            libc::free(vals.cast());
        }
    }
}

#[cfg(all(test, not(target_os = "android"), feature = "gl-headless"))]
mod headless_tests {
    use super::*;

    #[test]
    fn headless_mesa_clear_and_readback_smoke() {
        unsafe {
            let gl = d64_gl_create(4 * 1024 * 1024);
            assert!(!gl.is_null());
            assert!(d64_gl_prepare_headless(gl, 32, 24));
            assert!(d64_gl_ready(gl));

            let gpu = d64_gl_gpu(gl);
            assert!((gpu.begin_scene.unwrap())(gpu.ctx, 32, 24));
            (gpu.clear_rect.unwrap())(gpu.ctx, 0, 0, 32, 24, 0xff33_6699);
            (gpu.end_scene.unwrap())(gpu.ctx);

            let mut out = [0u32; 32 * 24];
            assert!(d64_gl_present_readback(
                gl,
                true,
                null(),
                null(),
                null(),
                out.as_mut_ptr()
            ));
            assert_eq!(out[0], 0xff33_6699);
            assert_eq!(out[32 * 24 - 1], 0xff33_6699);
            d64_gl_destroy(gl);
        }
    }
}
