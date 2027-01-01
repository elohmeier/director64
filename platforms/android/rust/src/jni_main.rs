//! Android TV JNI host entry points, input queues, cursor policy, and game worker loop.
//!
//! Ported from `platforms/android/jni/main.c`, `platforms/android/jni/host_input.h`,
//! and `platforms/android/jni/cursor_policy.h`.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::cell::UnsafeCell;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::io::Write;
use std::mem::zeroed;
use std::ptr;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use director64_runtime::c_abi::{
    dg_flash_audio_t, dg_text_format_t, wc_text_style_t, web_host_t,
};
#[cfg(feature = "android-gl")]
use director64_runtime::c_abi::{WEB_IMAGE_BUDGET, wc_gpu_cursor_t, wc_gpu_t, wc_video_yuv_t};

use jni_sys::{
    JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6, JNIEnv, JavaVM, jarray, jboolean, jbyte, jbyteArray,
    jclass, jfloat, jint, jintArray, jmethodID, jobject, jshort, jshortArray, jsize, jstring,
    jvalue,
};

// ============================================================================
// host_input.h — bounded queues for UI producers and the game worker
// ============================================================================

pub const HOST_EDGES: usize = 64;
pub const HOST_COMMANDS: usize = 128;

#[repr(C)]
#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
pub struct host_pointer_sample_t {
    pub x: c_int,
    pub y: c_int,
    pub buttons: c_uint,
    pub inside: bool,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct host_pointer_t {
    pub current: host_pointer_sample_t,
    pub edges: [host_pointer_sample_t; HOST_EDGES],
    pub head: c_uint,
    pub count: c_uint,
    pub delivered: c_uint,
    pub masked: c_uint,
    pub moved: bool,
}

impl Default for host_pointer_t {
    fn default() -> Self {
        Self {
            current: host_pointer_sample_t::default(),
            edges: [host_pointer_sample_t::default(); HOST_EDGES],
            head: 0,
            count: 0,
            delivered: 0,
            masked: 0,
            moved: false,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct host_pad_t {
    pub connected: bool,
    pub buttons: c_uint,
    pub masked: c_uint,
    pub delivered: c_uint,
    pub head: c_uint,
    pub count: c_uint,
    pub edges: [c_uint; HOST_EDGES],
    pub stick_x: c_int,
    pub stick_y: c_int,
}

impl Default for host_pad_t {
    fn default() -> Self {
        Self {
            connected: false,
            buttons: 0,
            masked: 0,
            delivered: 0,
            head: 0,
            count: 0,
            edges: [0; HOST_EDGES],
            stick_x: 0,
            stick_y: 0,
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum host_command_kind_t {
    #[default]
    HOST_KEY = 0,
    HOST_TYPE = 1,
    HOST_COMMIT = 2,
    HOST_CANCEL = 3,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct host_command_t {
    pub kind: host_command_kind_t,
    pub code: c_uint,
    pub character: c_uint,
    pub down: bool,
    pub text: [u8; 64],
}

impl Default for host_command_t {
    fn default() -> Self {
        Self {
            kind: host_command_kind_t::HOST_KEY,
            code: 0,
            character: 0,
            down: false,
            text: [0; 64],
        }
    }
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct host_commands_t {
    pub items: [host_command_t; HOST_COMMANDS],
    pub head: c_uint,
    pub count: c_uint,
}

impl Default for host_commands_t {
    fn default() -> Self {
        Self {
            items: [host_command_t::default(); HOST_COMMANDS],
            head: 0,
            count: 0,
        }
    }
}

#[inline]
pub fn host_command_push(q: &mut host_commands_t, command: host_command_t) -> bool {
    if q.count as usize == HOST_COMMANDS {
        return false;
    }
    let idx = (q.head as usize + q.count as usize) % HOST_COMMANDS;
    q.count += 1;
    q.items[idx] = command;
    true
}

#[inline]
pub fn host_command_pop(q: &mut host_commands_t, command: &mut host_command_t) -> bool {
    if q.count == 0 {
        return false;
    }
    *command = q.items[q.head as usize];
    q.head = ((q.head as usize + 1) % HOST_COMMANDS) as c_uint;
    q.count -= 1;
    true
}

/// Keyboard transitions keep FIFO order and a typed character reserves both
/// down/up slots. Closing an active key entry follows its preceding characters.
/// Editable-field controls may bypass blocked keys while HOLD_TEXT stops ticks.
#[inline]
pub fn host_command_index(
    q: &host_commands_t,
    slots: c_uint,
    token: c_uint,
    typing: bool,
) -> c_int {
    let mut blocked = false;
    for i in 0..q.count {
        let c = &q.items[(q.head as usize + i as usize) % HOST_COMMANDS];
        let need: c_uint = if c.kind == host_command_kind_t::HOST_KEY {
            1
        } else if c.kind == host_command_kind_t::HOST_TYPE && c.code == token && typing {
            2
        } else {
            0
        };
        if need != 0 && (blocked || need > slots) {
            blocked = true;
            continue;
        }
        if blocked && typing && c.kind == host_command_kind_t::HOST_CANCEL && c.code == token {
            continue;
        }
        return i as c_int;
    }
    -1
}

#[inline]
pub fn host_command_ready(
    q: &mut host_commands_t,
    slots: c_uint,
    token: c_uint,
    typing: bool,
    out: &mut host_command_t,
) -> bool {
    let index = host_command_index(q, slots, token, typing);
    if index < 0 {
        return false;
    }
    let at = index as usize;
    *out = q.items[(q.head as usize + at) % HOST_COMMANDS];
    let count = q.count as usize;
    for i in at..(count - 1) {
        q.items[(q.head as usize + i) % HOST_COMMANDS] =
            q.items[(q.head as usize + i + 1) % HOST_COMMANDS];
    }
    q.count -= 1;
    true
}

#[inline]
pub fn host_pad_update(
    p: &mut host_pad_t,
    connected: bool,
    buttons: c_uint,
    x: c_int,
    y: c_int,
    held: bool,
) -> bool {
    if !connected {
        *p = host_pad_t::default();
        return true;
    }
    let changed = buttons != p.buttons;
    p.connected = true;
    p.masked &= buttons;
    p.stick_x = x;
    p.stick_y = y;
    p.buttons = buttons;
    if held {
        p.count = 0;
        p.head = 0;
        p.masked = buttons;
        return true;
    }
    if !changed {
        return true;
    }
    if p.count as usize == HOST_EDGES {
        return false;
    }
    let idx = (p.head as usize + p.count as usize) % HOST_EDGES;
    p.count += 1;
    p.edges[idx] = buttons;
    true
}

#[inline]
pub fn host_pad_sample(p: &mut host_pad_t, pressed: &mut c_uint) -> c_uint {
    let mut buttons = p.buttons;
    if p.count != 0 {
        buttons = p.edges[p.head as usize];
        p.head = ((p.head as usize + 1) % HOST_EDGES) as c_uint;
        p.count -= 1;
    }
    buttons &= !p.masked;
    *pressed = buttons & !p.delivered;
    p.delivered = buttons;
    buttons
}

#[inline]
pub fn host_pointer_update(
    p: &mut host_pointer_t,
    sample: host_pointer_sample_t,
    held: bool,
) -> bool {
    let changed = p.current.buttons != sample.buttons;
    p.moved |= p.current.x != sample.x || p.current.y != sample.y || changed;
    p.current = sample;
    p.masked &= sample.buttons;
    if held {
        p.count = 0;
        p.head = 0;
        p.masked = sample.buttons;
        return true;
    }
    if !changed {
        return true;
    }
    if p.count as usize == HOST_EDGES {
        return false;
    }
    let idx = (p.head as usize + p.count as usize) % HOST_EDGES;
    p.count += 1;
    p.edges[idx] = sample;
    true
}

#[inline]
pub fn host_pointer_sample(
    p: &mut host_pointer_t,
    pressed: &mut c_uint,
) -> host_pointer_sample_t {
    let mut sample = p.current;
    if p.count != 0 {
        sample = p.edges[p.head as usize];
        p.head = ((p.head as usize + 1) % HOST_EDGES) as c_uint;
        p.count -= 1;
    }
    sample.buttons &= !p.masked;
    *pressed = sample.buttons & !p.delivered;
    p.delivered = sample.buttons;
    sample
}

#[inline]
pub fn host_input_resume(pad: &mut host_pad_t, pointer: &mut host_pointer_t) {
    pad.masked = pad.buttons;
    pad.count = 0;
    pad.head = 0;
    pointer.masked = pointer.current.buttons;
    pointer.count = 0;
    pointer.head = 0;
}

// ============================================================================
// cursor_policy.h — native vs software cursor exclusion state machine
// ============================================================================

pub const HOST_CURSOR_SOFTWARE: c_int = -1;
pub const HOST_CURSOR_HIDDEN: c_int = 200;

#[repr(C)]
#[derive(Copy, Clone, Debug, Default)]
pub struct host_cursor_t {
    pub sequence: c_uint,
    pub acknowledged_sequence: c_uint,
    pub requested: c_int,
    pub acknowledged: c_int,
    pub changed: bool,
}

#[inline]
pub fn host_cursor_init(c: &mut host_cursor_t) {
    *c = host_cursor_t {
        sequence: 0,
        acknowledged_sequence: 0,
        requested: HOST_CURSOR_SOFTWARE,
        acknowledged: HOST_CURSOR_SOFTWARE,
        changed: false,
    };
}

#[inline]
pub fn host_cursor_request(c: &mut host_cursor_t, kind: c_int) {
    if c.requested == kind {
        return;
    }
    c.requested = kind;
    c.sequence = c.sequence.wrapping_add(1);
    c.changed = true;
}

#[inline]
pub fn host_cursor_ready(c: &mut host_cursor_t, sequence: c_uint, kind: c_int) -> bool {
    if sequence != c.sequence || kind != c.requested {
        return false;
    }
    c.acknowledged = kind;
    c.acknowledged_sequence = sequence;
    true
}

#[inline]
pub fn host_cursor_software(c: &host_cursor_t) -> bool {
    c.requested == HOST_CURSOR_SOFTWARE
        && c.acknowledged == HOST_CURSOR_SOFTWARE
        && c.acknowledged_sequence == c.sequence
}

// ============================================================================
// C-ABI types matching packs.h, gl_renderer.h, and Android NDK headers
// ============================================================================

#[repr(C)]
pub struct AAssetManager {
    _private: [u8; 0],
}

#[repr(C)]
pub struct AAsset {
    _private: [u8; 0],
}

#[repr(C)]
pub struct ANativeWindow {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct ANativeWindow_Buffer {
    pub width: i32,
    pub height: i32,
    pub stride: i32,
    pub format: i32,
    pub bits: *mut c_void,
    pub reserved: [u32; 6],
}

pub const WINDOW_FORMAT_RGBX_8888: i32 = 2;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct pack_entry_t {
    pub name: *const c_char,
    pub offset: u64,
    pub length: u32,
    pub extra: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct pack_t {
    pub asset: *mut AAsset,
    pub fd: c_int,
    pub base: u64,
    pub blob: *const u8,
    pub bytes: usize,
    pub entries: *mut pack_entry_t,
    pub count: c_uint,
    pub names: *mut c_char,
}

impl pack_t {
    const fn empty() -> Self {
        Self {
            asset: ptr::null_mut(),
            fd: -1,
            base: 0,
            blob: ptr::null(),
            bytes: 0,
            entries: ptr::null_mut(),
            count: 0,
            names: ptr::null_mut(),
        }
    }
}

#[inline]
unsafe fn pack_data(pack: *const pack_t, entry: *const pack_entry_t) -> *const u8 {
    unsafe { (*pack).blob.add((*entry).offset as usize) }
}

#[repr(C)]
pub struct d64_gl_t {
    _private: [u8; 0],
}

// ============================================================================
// Android NDK bindings (real on target_os = "android", mockable shims on host)
// ============================================================================

#[cfg(target_os = "android")]
mod ndk {
    use super::*;

    const ANDROID_LOG_INFO: c_int = 4;

    #[link(name = "android")]
    unsafe extern "C" {
        fn AAssetManager_fromJava(env: *mut JNIEnv, asset_manager: jobject) -> *mut AAssetManager;
        fn ANativeWindow_fromSurface(env: *mut JNIEnv, surface: jobject) -> *mut ANativeWindow;
        fn ANativeWindow_acquire(window: *mut ANativeWindow);
        fn ANativeWindow_release(window: *mut ANativeWindow);
        fn ANativeWindow_setBuffersGeometry(
            window: *mut ANativeWindow,
            width: i32,
            height: i32,
            format: i32,
        ) -> i32;
        fn ANativeWindow_lock(
            window: *mut ANativeWindow,
            out_buffer: *mut ANativeWindow_Buffer,
            in_out_dirty_bounds: *mut c_void,
        ) -> i32;
        fn ANativeWindow_unlockAndPost(window: *mut ANativeWindow) -> i32;
        fn ATrace_beginSection(section_name: *const c_char);
        fn ATrace_endSection();
    }

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_print(prio: c_int, tag: *const c_char, fmt: *const c_char, ...) -> c_int;
    }

    pub unsafe fn asset_manager_from_java(
        env: *mut JNIEnv,
        asset_manager: jobject,
    ) -> *mut AAssetManager {
        unsafe { AAssetManager_fromJava(env, asset_manager) }
    }

    pub unsafe fn window_from_surface(env: *mut JNIEnv, surface: jobject) -> *mut ANativeWindow {
        unsafe { ANativeWindow_fromSurface(env, surface) }
    }

    pub unsafe fn window_acquire(window: *mut ANativeWindow) {
        unsafe { ANativeWindow_acquire(window) }
    }

    pub unsafe fn window_release(window: *mut ANativeWindow) {
        unsafe { ANativeWindow_release(window) }
    }

    pub unsafe fn window_set_buffers_geometry(
        window: *mut ANativeWindow,
        width: i32,
        height: i32,
        format: i32,
    ) -> i32 {
        unsafe { ANativeWindow_setBuffersGeometry(window, width, height, format) }
    }

    pub unsafe fn window_lock(
        window: *mut ANativeWindow,
        out_buffer: *mut ANativeWindow_Buffer,
        dirty: *mut c_void,
    ) -> i32 {
        unsafe { ANativeWindow_lock(window, out_buffer, dirty) }
    }

    pub unsafe fn window_unlock_and_post(window: *mut ANativeWindow) -> i32 {
        unsafe { ANativeWindow_unlockAndPost(window) }
    }

    pub unsafe fn trace_begin(name: &CStr) {
        unsafe { ATrace_beginSection(name.as_ptr()) }
    }

    pub unsafe fn trace_end() {
        unsafe { ATrace_endSection() }
    }

    pub fn log_info_cstr(text: *const c_char) {
        if text.is_null() {
            return;
        }
        unsafe {
            __android_log_print(
                ANDROID_LOG_INFO,
                c"director64".as_ptr(),
                c"%s".as_ptr(),
                text,
            );
        }
    }

    pub fn log_info(msg: &str) {
        let mut buf = Vec::with_capacity(msg.len() + 1);
        for &b in msg.as_bytes() {
            buf.push(if b == 0 { b' ' } else { b });
        }
        buf.push(0);
        log_info_cstr(buf.as_ptr().cast());
    }
}

#[cfg(not(target_os = "android"))]
mod ndk {
    use super::*;

    #[cfg(test)]
    #[derive(Copy, Clone, Default)]
    pub struct MockNdk {
        pub from_surface: Option<unsafe fn(*mut JNIEnv, jobject) -> *mut ANativeWindow>,
        pub acquire: Option<unsafe fn(*mut ANativeWindow)>,
        pub release: Option<unsafe fn(*mut ANativeWindow)>,
        pub set_buffers_geometry: Option<unsafe fn(*mut ANativeWindow, i32, i32, i32) -> i32>,
        pub lock: Option<unsafe fn(*mut ANativeWindow, *mut ANativeWindow_Buffer, *mut c_void) -> i32>,
        pub unlock_and_post: Option<unsafe fn(*mut ANativeWindow) -> i32>,
    }

    #[cfg(test)]
    pub static MOCK: Mutex<MockNdk> = Mutex::new(MockNdk {
        from_surface: None,
        acquire: None,
        release: None,
        set_buffers_geometry: None,
        lock: None,
        unlock_and_post: None,
    });

    #[cfg(test)]
    fn mock() -> MockNdk {
        *MOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub unsafe fn asset_manager_from_java(
        _env: *mut JNIEnv,
        _asset_manager: jobject,
    ) -> *mut AAssetManager {
        ptr::null_mut()
    }

    pub unsafe fn window_from_surface(env: *mut JNIEnv, surface: jobject) -> *mut ANativeWindow {
        #[cfg(test)]
        if let Some(f) = mock().from_surface {
            return unsafe { f(env, surface) };
        }
        let _ = (env, surface);
        ptr::null_mut()
    }

    pub unsafe fn window_acquire(window: *mut ANativeWindow) {
        #[cfg(test)]
        if let Some(f) = mock().acquire {
            unsafe { f(window) };
            return;
        }
        let _ = window;
    }

    pub unsafe fn window_release(window: *mut ANativeWindow) {
        #[cfg(test)]
        if let Some(f) = mock().release {
            unsafe { f(window) };
            return;
        }
        let _ = window;
    }

    pub unsafe fn window_set_buffers_geometry(
        window: *mut ANativeWindow,
        width: i32,
        height: i32,
        format: i32,
    ) -> i32 {
        #[cfg(test)]
        if let Some(f) = mock().set_buffers_geometry {
            return unsafe { f(window, width, height, format) };
        }
        let _ = (window, width, height, format);
        0
    }

    pub unsafe fn window_lock(
        window: *mut ANativeWindow,
        out_buffer: *mut ANativeWindow_Buffer,
        dirty: *mut c_void,
    ) -> i32 {
        #[cfg(test)]
        if let Some(f) = mock().lock {
            return unsafe { f(window, out_buffer, dirty) };
        }
        let _ = (window, out_buffer, dirty);
        -1
    }

    pub unsafe fn window_unlock_and_post(window: *mut ANativeWindow) -> i32 {
        #[cfg(test)]
        if let Some(f) = mock().unlock_and_post {
            return unsafe { f(window) };
        }
        let _ = window;
        0
    }

    pub unsafe fn trace_begin(_name: &CStr) {}
    pub unsafe fn trace_end() {}
    pub fn log_info_cstr(_text: *const c_char) {}
    pub fn log_info(_msg: &str) {}
}

// ============================================================================
// Runtime & sibling service FFI (real extern "C" in non-test builds,
// mockable hooks in #[cfg(test)] so test_android_main assertions run directly)
// ============================================================================

#[cfg(not(test))]
mod services {
    use super::*;
    pub use director64_runtime::web_runtime::{
        d64_boot, d64_edit_text, d64_error, d64_flash, d64_flash_bytes, d64_flash_import,
        d64_frame, d64_image_bytes, d64_key, d64_key_capacity, d64_key_field, d64_load_package,
        d64_movie, d64_native_cursor, d64_package_error, d64_pad, d64_pixels, d64_pointer_warp,
        d64_pointer_x, d64_pointer_y, d64_print_request, d64_render, d64_script_errors,
        d64_shutdown, d64_stage_height, d64_stage_width, d64_step, d64_step_pad, d64_text_field,
        d64_text_field_rect, d64_text_value, d64_type_key, d64_user_cancel, d64_user_complete,
        d64_user_data, d64_user_filter, d64_user_name, d64_user_reply, d64_user_request_id,
        d64_user_request_kind, d64_user_size, d64_user_title, web_runtime_host,
    };
    #[cfg(feature = "android-gl")]
    pub use director64_runtime::web_runtime::{
        d64_dirty_rect, d64_gpu_cursor, d64_gpu_rendered, d64_set_gpu,
    };
    #[cfg(feature = "android-validation")]
    pub use director64_runtime::web_runtime::d64_rpc;

    unsafe extern "C" {
        // packs.h
        pub fn packs_use(manager: *mut AAssetManager);
        pub fn pack_open(
            pack: *mut pack_t,
            kind: *const c_char,
            error: *mut c_char,
            error_cap: usize,
        ) -> bool;
        pub fn pack_close(pack: *mut pack_t);
        pub fn pack_find(pack: *const pack_t, name: *const c_char) -> *const pack_entry_t;
        pub fn pack_read(
            pack: *const pack_t,
            name: *const c_char,
            out: *mut u8,
            cap: u32,
        ) -> u32;
        pub fn pack_view(
            pack: *const pack_t,
            name: *const c_char,
            length: *mut u32,
        ) -> *const u8;
        pub fn game_asset(name: *const c_char, length: *mut usize) -> *mut c_char;
        pub fn read_file(path: *const c_char, length: *mut usize) -> *mut c_char;

        // mixer.h
        pub fn audio_init(sounds: *const pack_t, streams: *const pack_t);
        pub fn audio_shutdown();
        pub fn audio_play(
            channel: c_uint,
            name: *const c_char,
            looping: bool,
            loop_start: u32,
            loop_end: u32,
        );
        pub fn audio_play_stream(channel: c_uint, name: *const c_char) -> u32;
        pub fn audio_stop(channel: c_uint);
        pub fn audio_pause(channel: c_uint, paused: bool);
        pub fn audio_break_loop(channel: c_uint);
        pub fn audio_position_ms(channel: c_uint) -> i32;
        pub fn audio_gain(channel: c_uint, gain: f32);
        pub fn audio_volume(volume: f32);
        pub fn audio_suspend(suspended: bool);
        pub fn audio_flash_update(id: u32, sound: *const dg_flash_audio_t);
        pub fn audio_poll();
        pub fn audio_error(out: *mut c_char, capacity: usize) -> bool;
        #[cfg(feature = "android-validation")]
        pub fn audio_validation_report(out: *mut c_char, capacity: usize);

        // video.h
        pub fn video_init(videos: *const pack_t);
        pub fn video_update(
            sprite: c_uint,
            asset: *const c_char,
            sound: *const c_char,
            time600: f64,
            rate: f64,
            serial: c_uint,
            gain: f32,
        );
        pub fn video_frame(
            sprite: c_uint,
            out: *mut u32,
            cap: u32,
            width: *mut c_uint,
            height: *mut c_uint,
        ) -> bool;
        #[cfg(feature = "android-gl")]
        pub fn video_yuv(sprite: c_uint, out: *mut wc_video_yuv_t) -> bool;
        pub fn video_revision() -> c_uint;
        pub fn video_close_all();
        pub fn video_error() -> *const c_char;
        #[cfg(feature = "android-validation")]
        pub fn video_validation_report(out: *mut c_char, cap: usize);

        // gl_renderer.h
        #[cfg(feature = "android-gl")]
        pub fn d64_gl_create(texture_budget: usize) -> *mut d64_gl_t;
        #[cfg(feature = "android-gl")]
        pub fn d64_gl_destroy(gl: *mut d64_gl_t);
        #[cfg(feature = "android-gl")]
        pub fn d64_gl_gpu(gl: *mut d64_gl_t) -> wc_gpu_t;
        #[cfg(all(feature = "android-gl", not(feature = "gl-headless")))]
        fn d64_gl_prepare(
            gl: *mut d64_gl_t,
            window: *mut ANativeWindow,
            generation: c_uint,
            stage_w: c_uint,
            stage_h: c_uint,
        ) -> bool;
        #[cfg(feature = "android-gl")]
        pub fn d64_gl_detach(gl: *mut d64_gl_t);
        #[cfg(feature = "android-gl")]
        pub fn d64_gl_ready(gl: *const d64_gl_t) -> bool;
        #[cfg(feature = "android-gl")]
        pub fn d64_gl_present(
            gl: *mut d64_gl_t,
            gpu_rendered: bool,
            cpu_pixels: *const u32,
            dirty_rect: *const c_int,
            cursor: *const wc_gpu_cursor_t,
        ) -> bool;
    }

    #[cfg(feature = "android-gl")]
    pub unsafe fn gl_prepare(
        gl: *mut d64_gl_t,
        window: *mut ANativeWindow,
        generation: c_uint,
        stage_w: c_uint,
        stage_h: c_uint,
    ) -> bool {
        #[cfg(not(feature = "gl-headless"))]
        {
            unsafe { d64_gl_prepare(gl, window, generation, stage_w, stage_h) }
        }
        #[cfg(feature = "gl-headless")]
        {
            let _ = (gl, window, generation, stage_w, stage_h);
            false
        }
    }
}

#[cfg(test)]
mod services {
    use super::*;
    use director64_runtime::c_abi::{WC_HEIGHT, WC_WIDTH};

    #[derive(Copy, Clone, Default)]
    pub struct MockServices {
        pub d64_key: Option<unsafe fn(c_uint, c_uint, c_int)>,
        pub d64_type_key: Option<unsafe fn(c_uint, c_int)>,
        pub d64_edit_text: Option<unsafe fn(c_uint, *const c_char) -> c_int>,
        pub d64_key_capacity: Option<unsafe fn() -> c_uint>,
        pub d64_stage_width: Option<unsafe fn() -> c_uint>,
        pub d64_stage_height: Option<unsafe fn() -> c_uint>,
        pub d64_user_request_id: Option<unsafe fn() -> c_uint>,
        pub d64_user_request_kind: Option<unsafe fn() -> c_uint>,
        pub d64_user_size: Option<unsafe fn() -> c_uint>,
        pub d64_user_data: Option<unsafe fn() -> *const u8>,
        pub d64_user_title: Option<unsafe fn() -> *const c_char>,
        pub d64_user_name: Option<unsafe fn() -> *const c_char>,
        pub d64_user_filter: Option<unsafe fn() -> *const c_char>,
        pub d64_user_reply: Option<
            unsafe fn(c_uint, *const c_char, *const u8, c_uint, *const u32, c_uint, c_uint) -> c_int,
        >,
        pub d64_user_cancel: Option<unsafe fn(c_uint) -> c_int>,
        pub d64_user_complete: Option<unsafe fn(c_uint, c_int) -> c_int>,
        pub audio_suspend: Option<unsafe fn(bool)>,
        #[cfg(feature = "android-validation")]
        pub d64_rpc: Option<unsafe fn(*const c_char) -> *const c_char>,
    }

    pub static MOCK: Mutex<MockServices> = Mutex::new(MockServices {
        d64_key: None,
        d64_type_key: None,
        d64_edit_text: None,
        d64_key_capacity: None,
        d64_stage_width: None,
        d64_stage_height: None,
        d64_user_request_id: None,
        d64_user_request_kind: None,
        d64_user_size: None,
        d64_user_data: None,
        d64_user_title: None,
        d64_user_name: None,
        d64_user_filter: None,
        d64_user_reply: None,
        d64_user_cancel: None,
        d64_user_complete: None,
        audio_suspend: None,
        #[cfg(feature = "android-validation")]
        d64_rpc: None,
    });

    fn mock() -> MockServices {
        *MOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub unsafe fn web_runtime_host(_h: web_host_t) {}
    pub unsafe fn d64_flash() -> *mut u8 { ptr::null_mut() }
    pub unsafe fn d64_flash_bytes() -> c_uint { 0 }
    pub unsafe fn d64_flash_import(_data: *const u8, _len: c_uint) -> c_int { 0 }
    pub unsafe fn d64_load_package(_data: *const u8, _len: usize) -> c_int { 0 }
    pub unsafe fn d64_package_error() -> *const c_char { c"".as_ptr() }
    pub unsafe fn d64_boot(_seed: c_uint) -> c_int { 0 }
    pub unsafe fn d64_shutdown() {}
    pub unsafe fn d64_step(_x: c_int, _y: c_int, _buttons: c_int) -> c_int { 0 }
    pub unsafe fn d64_pad(_connected: c_int, _buttons: c_uint, _sx: c_int, _sy: c_int) {}
    pub unsafe fn d64_pointer_warp(_x: c_int, _y: c_int) {}
    pub unsafe fn d64_pointer_x() -> c_int { 0 }
    pub unsafe fn d64_pointer_y() -> c_int { 0 }
    pub unsafe fn d64_step_pad() -> c_int { 0 }
    pub unsafe fn d64_native_cursor() -> c_int { HOST_CURSOR_SOFTWARE }
    pub unsafe fn d64_render(_x: c_int, _y: c_int, _shown: c_int) -> *mut u32 { ptr::null_mut() }
    pub unsafe fn d64_pixels() -> *mut u32 { ptr::null_mut() }
    pub unsafe fn d64_text_field(_x: c_int, _y: c_int) -> c_uint { 0 }
    pub unsafe fn d64_text_field_rect() -> *const c_int {
        static RECT: [c_int; 4] = [0; 4];
        RECT.as_ptr()
    }
    pub unsafe fn d64_text_value(_sprite: c_uint) -> *const c_char { c"".as_ptr() }
    pub unsafe fn d64_key_field(_x: c_int, _y: c_int, _anywhere: c_int) -> c_uint { 0 }
    pub unsafe fn d64_type_key(character: c_uint, down: c_int) {
        if let Some(f) = mock().d64_type_key {
            unsafe { f(character, down) };
        }
    }
    pub unsafe fn d64_edit_text(sprite: c_uint, text: *const c_char) -> c_int {
        if let Some(f) = mock().d64_edit_text {
            return unsafe { f(sprite, text) };
        }
        0
    }
    pub unsafe fn d64_key(code: c_uint, character: c_uint, down: c_int) {
        if let Some(f) = mock().d64_key {
            unsafe { f(code, character, down) };
        }
    }
    pub unsafe fn d64_key_capacity() -> c_uint {
        if let Some(f) = mock().d64_key_capacity {
            return unsafe { f() };
        }
        32
    }
    pub unsafe fn d64_print_request() -> c_uint { 0 }
    pub unsafe fn d64_error() -> *const c_char { c"".as_ptr() }
    pub unsafe fn d64_movie() -> *const c_char { c"".as_ptr() }
    pub unsafe fn d64_frame() -> c_uint { 0 }
    pub unsafe fn d64_script_errors() -> c_uint { 0 }
    pub unsafe fn d64_image_bytes() -> c_uint { 0 }
    pub unsafe fn d64_stage_width() -> c_uint {
        if let Some(f) = mock().d64_stage_width {
            return unsafe { f() };
        }
        WC_WIDTH
    }
    pub unsafe fn d64_stage_height() -> c_uint {
        if let Some(f) = mock().d64_stage_height {
            return unsafe { f() };
        }
        WC_HEIGHT
    }
    pub unsafe fn d64_user_request_id() -> c_uint {
        if let Some(f) = mock().d64_user_request_id {
            return unsafe { f() };
        }
        0
    }
    pub unsafe fn d64_user_request_kind() -> c_uint {
        if let Some(f) = mock().d64_user_request_kind {
            return unsafe { f() };
        }
        0
    }
    pub unsafe fn d64_user_size() -> c_uint {
        if let Some(f) = mock().d64_user_size {
            return unsafe { f() };
        }
        0
    }
    pub unsafe fn d64_user_data() -> *const u8 {
        if let Some(f) = mock().d64_user_data {
            return unsafe { f() };
        }
        ptr::null()
    }
    pub unsafe fn d64_user_title() -> *const c_char {
        if let Some(f) = mock().d64_user_title {
            return unsafe { f() };
        }
        c"".as_ptr()
    }
    pub unsafe fn d64_user_name() -> *const c_char {
        if let Some(f) = mock().d64_user_name {
            return unsafe { f() };
        }
        c"".as_ptr()
    }
    pub unsafe fn d64_user_filter() -> *const c_char {
        if let Some(f) = mock().d64_user_filter {
            return unsafe { f() };
        }
        c"".as_ptr()
    }
    pub unsafe fn d64_user_reply(
        id: c_uint,
        name: *const c_char,
        data: *const u8,
        size: c_uint,
        pixels: *const u32,
        width: c_uint,
        height: c_uint,
    ) -> c_int {
        if let Some(f) = mock().d64_user_reply {
            return unsafe { f(id, name, data, size, pixels, width, height) };
        }
        0
    }
    pub unsafe fn d64_user_cancel(id: c_uint) -> c_int {
        if let Some(f) = mock().d64_user_cancel {
            return unsafe { f(id) };
        }
        0
    }
    pub unsafe fn d64_user_complete(id: c_uint, success: c_int) -> c_int {
        if let Some(f) = mock().d64_user_complete {
            return unsafe { f(id, success) };
        }
        0
    }
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_set_gpu(_gpu: wc_gpu_t) {}
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gpu_rendered() -> bool { false }
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_dirty_rect(_rect: *mut c_int) -> bool { false }
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gpu_cursor() -> *const wc_gpu_cursor_t { ptr::null() }
    #[cfg(feature = "android-validation")]
    pub unsafe fn d64_rpc(cmd: *const c_char) -> *const c_char {
        if let Some(f) = mock().d64_rpc {
            return unsafe { f(cmd) };
        }
        ptr::null()
    }

    // packs.h stubs
    pub unsafe fn packs_use(_manager: *mut AAssetManager) {}
    pub unsafe fn pack_open(
        _pack: *mut pack_t,
        _kind: *const c_char,
        _error: *mut c_char,
        _error_cap: usize,
    ) -> bool {
        false
    }
    pub unsafe fn pack_close(_pack: *mut pack_t) {}
    pub unsafe fn pack_find(_pack: *const pack_t, _name: *const c_char) -> *const pack_entry_t {
        ptr::null()
    }
    pub unsafe fn pack_read(
        _pack: *const pack_t,
        _name: *const c_char,
        _out: *mut u8,
        _cap: u32,
    ) -> u32 {
        0
    }
    pub unsafe fn pack_view(
        _pack: *const pack_t,
        _name: *const c_char,
        _length: *mut u32,
    ) -> *const u8 {
        ptr::null()
    }
    pub unsafe fn game_asset(_name: *const c_char, _length: *mut usize) -> *mut c_char {
        ptr::null_mut()
    }
    pub unsafe fn read_file(_path: *const c_char, _length: *mut usize) -> *mut c_char {
        ptr::null_mut()
    }

    // mixer.h stubs
    pub unsafe fn audio_init(_sounds: *const pack_t, _streams: *const pack_t) {}
    pub unsafe fn audio_shutdown() {}
    pub unsafe fn audio_play(
        _channel: c_uint,
        _name: *const c_char,
        _looping: bool,
        _loop_start: u32,
        _loop_end: u32,
    ) {
    }
    pub unsafe fn audio_play_stream(_channel: c_uint, _name: *const c_char) -> u32 { 0 }
    pub unsafe fn audio_stop(_channel: c_uint) {}
    pub unsafe fn audio_pause(_channel: c_uint, _paused: bool) {}
    pub unsafe fn audio_break_loop(_channel: c_uint) {}
    pub unsafe fn audio_position_ms(_channel: c_uint) -> i32 { -1 }
    pub unsafe fn audio_gain(_channel: c_uint, _gain: f32) {}
    pub unsafe fn audio_volume(_volume: f32) {}
    pub unsafe fn audio_suspend(suspended: bool) {
        if let Some(f) = mock().audio_suspend {
            unsafe { f(suspended) };
        }
    }
    pub unsafe fn audio_flash_update(_id: u32, _sound: *const dg_flash_audio_t) {}
    pub unsafe fn audio_poll() {}
    pub unsafe fn audio_error(_out: *mut c_char, _capacity: usize) -> bool { false }
    #[cfg(feature = "android-validation")]
    pub unsafe fn audio_validation_report(out: *mut c_char, capacity: usize) {
        if !out.is_null() && capacity > 0 {
            unsafe { *out = 0 };
        }
    }

    // video.h stubs
    pub unsafe fn video_init(_videos: *const pack_t) {}
    pub unsafe fn video_update(
        _sprite: c_uint,
        _asset: *const c_char,
        _sound: *const c_char,
        _time600: f64,
        _rate: f64,
        _serial: c_uint,
        _gain: f32,
    ) {
    }
    pub unsafe fn video_frame(
        _sprite: c_uint,
        _out: *mut u32,
        _cap: u32,
        _width: *mut c_uint,
        _height: *mut c_uint,
    ) -> bool {
        false
    }
    #[cfg(feature = "android-gl")]
    pub unsafe fn video_yuv(_sprite: c_uint, _out: *mut wc_video_yuv_t) -> bool { false }
    pub unsafe fn video_revision() -> c_uint { 0 }
    pub unsafe fn video_close_all() {}
    pub unsafe fn video_error() -> *const c_char { c"".as_ptr() }
    #[cfg(feature = "android-validation")]
    pub unsafe fn video_validation_report(out: *mut c_char, cap: usize) {
        if !out.is_null() && cap > 0 {
            unsafe { *out = 0 };
        }
    }

    // gl_renderer.h stubs
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gl_create(_texture_budget: usize) -> *mut d64_gl_t { ptr::null_mut() }
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gl_destroy(_gl: *mut d64_gl_t) {}
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gl_gpu(_gl: *mut d64_gl_t) -> wc_gpu_t { unsafe { zeroed() } }
    #[cfg(feature = "android-gl")]
    pub unsafe fn gl_prepare(
        _gl: *mut d64_gl_t,
        _window: *mut ANativeWindow,
        _generation: c_uint,
        _stage_w: c_uint,
        _stage_h: c_uint,
    ) -> bool {
        false
    }
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gl_detach(_gl: *mut d64_gl_t) {}
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gl_ready(_gl: *const d64_gl_t) -> bool { false }
    #[cfg(feature = "android-gl")]
    pub unsafe fn d64_gl_present(
        _gl: *mut d64_gl_t,
        _gpu_rendered: bool,
        _cpu_pixels: *const u32,
        _dirty_rect: *const c_int,
        _cursor: *const wc_gpu_cursor_t,
    ) -> bool {
        false
    }
}

// ============================================================================
// Constants & host state
// ============================================================================

/// The catch-up rule: at most four ticks per pass and twelve ticks of
/// backlog; time beyond that is dropped rather than rushed through.
const MAX_STEPS: c_uint = 4;
const BACKLOG_TICKS: f64 = 12.0;

/// What holds the game: the activity paused, its menu, text entry, a print/file
/// request, or a missing surface. Game time and audio stop together while
/// anything holds them.
pub const HOLD_PAUSED: c_uint = 1;
pub const HOLD_MENU: c_uint = 2;
pub const HOLD_TEXT: c_uint = 4;
pub const HOLD_USER: c_uint = 8;
pub const HOLD_SURFACE: c_uint = 16;

const USER_REPLY: c_uint = 1;
const USER_CANCEL: c_uint = 2;
const USER_COMPLETE: c_uint = 3;

const USER_RAW_LIMIT: c_uint = 16 * 1024 * 1024;
const USER_RGBA_LIMIT: c_uint = 32 * 1024 * 1024;

struct UserMessage {
    action: c_uint,
    id: c_uint,
    kind: c_uint,
    size: c_uint,
    width: c_uint,
    height: c_uint,
    success: bool,
    name: [u8; 128],
    data: Vec<u8>,
    pixels: Vec<u32>,
}

impl Default for UserMessage {
    fn default() -> Self {
        Self {
            action: 0,
            id: 0,
            kind: 0,
            size: 0,
            width: 0,
            height: 0,
            success: false,
            name: [0; 128],
            data: Vec::new(),
            pixels: Vec::new(),
        }
    }
}

impl UserMessage {
    fn clear(&mut self) {
        *self = Self::default();
    }
}

struct SharedState {
    holds: c_uint,
    quitting: bool,
    fresh_surface: bool,
    reset_clock: bool,
    window: *mut ANativeWindow,
    pad: host_pad_t,
    cursor_policy: host_cursor_t,
    physical_pointer: bool,
    cursor_dirty: bool,
    cursor_drawn: bool,
    input_from_pad: bool,
    displayed_generation: c_uint,
    mouse: host_pointer_t,
    commands: host_commands_t,
    user_message: UserMessage,
    user_id: c_uint,
    user_kind: c_uint,
    legacy_print: bool,
    input_failure: String,
    diagnostics: String,
    #[cfg(feature = "android-validation")]
    validation_snapshot: Option<CString>,
    surface_generation: c_uint,
    save_path: String,
}

// Raw pointer `window` is exclusively synchronized under `STATE` mutex and
// Android ANativeWindow ref-counting.
unsafe impl Send for SharedState {}

impl SharedState {
    const fn new() -> Self {
        Self {
            holds: HOLD_PAUSED | HOLD_SURFACE,
            quitting: false,
            fresh_surface: false,
            reset_clock: false,
            window: ptr::null_mut(),
            pad: host_pad_t {
                connected: false,
                buttons: 0,
                masked: 0,
                delivered: 0,
                head: 0,
                count: 0,
                edges: [0; HOST_EDGES],
                stick_x: 0,
                stick_y: 0,
            },
            cursor_policy: host_cursor_t {
                sequence: 0,
                acknowledged_sequence: 0,
                requested: 0,
                acknowledged: 0,
                changed: false,
            },
            physical_pointer: false,
            cursor_dirty: false,
            cursor_drawn: false,
            input_from_pad: false,
            displayed_generation: 0,
            mouse: host_pointer_t {
                current: host_pointer_sample_t {
                    x: 0,
                    y: 0,
                    buttons: 0,
                    inside: false,
                },
                edges: [host_pointer_sample_t {
                    x: 0,
                    y: 0,
                    buttons: 0,
                    inside: false,
                }; HOST_EDGES],
                head: 0,
                count: 0,
                delivered: 0,
                masked: 0,
                moved: false,
            },
            commands: host_commands_t {
                items: [host_command_t {
                    kind: host_command_kind_t::HOST_KEY,
                    code: 0,
                    character: 0,
                    down: false,
                    text: [0; 64],
                }; HOST_COMMANDS],
                head: 0,
                count: 0,
            },
            user_message: UserMessage {
                action: 0,
                id: 0,
                kind: 0,
                size: 0,
                width: 0,
                height: 0,
                success: false,
                name: [0; 128],
                data: Vec::new(),
                pixels: Vec::new(),
            },
            user_id: 0,
            user_kind: 0,
            legacy_print: false,
            input_failure: String::new(),
            diagnostics: String::new(),
            #[cfg(feature = "android-validation")]
            validation_snapshot: None,
            surface_generation: 0,
            save_path: String::new(),
        }
    }
}

static STATE: Mutex<SharedState> = Mutex::new(SharedState::new());
static CHANGED: Condvar = Condvar::new();

fn lock_state() -> MutexGuard<'static, SharedState> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Sync wrapper for data owned exclusively by the game worker thread
/// (initialized before spawn in `start` and torn down before join in `stop`).
struct SyncCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for SyncCell<T> {}

impl<T> SyncCell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }
    #[inline]
    fn get(&self) -> *mut T {
        self.0.get()
    }
}

struct Packs {
    images: pack_t,
    sounds: pack_t,
    streams: pack_t,
    data: pack_t,
    videos: pack_t,
}

static PACKS: SyncCell<Packs> = SyncCell::new(Packs {
    images: pack_t::empty(),
    sounds: pack_t::empty(),
    streams: pack_t::empty(),
    data: pack_t::empty(),
    videos: pack_t::empty(),
});

struct WorkerOwn {
    save_migrated: bool,
    using_pads: bool,
    entry_sprite: c_uint,
    entry_token: c_uint,
    next_entry_token: c_uint,
    key_entry: bool,
    was_taking: bool,
    #[cfg(feature = "android-gl")]
    gl_ctx: *mut d64_gl_t,
}

static WORKER: SyncCell<WorkerOwn> = SyncCell::new(WorkerOwn {
    save_migrated: false,
    using_pads: false,
    entry_sprite: 0,
    entry_token: 0,
    next_entry_token: 0,
    key_entry: false,
    was_taking: false,
    #[cfg(feature = "android-gl")]
    gl_ctx: ptr::null_mut(),
});

static CONFIGURED_GENERATION: AtomicU32 = AtomicU32::new(0);
static VOLUME_BITS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());

static GAME_THREAD: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

// JNI handles & method IDs (written on UI thread in JNI_OnLoad/start/stop,
// read by game thread while running).
static JVM: AtomicPtr<JavaVM> = AtomicPtr::new(ptr::null_mut());
static ACTIVITY: AtomicPtr<jni_sys::_jobject> = AtomicPtr::new(ptr::null_mut());
static ASSET_MANAGER: AtomicPtr<jni_sys::_jobject> = AtomicPtr::new(ptr::null_mut());

static ON_TEXT: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_LAYOUT: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_TEXT_RICH: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_LAYOUT_RICH: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_ENTRY: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_ENTRY_CLOSED: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_COMMITTED: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_STOPPED: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_PRINT: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_SAVED: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_USER: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_USER_REPLY: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());
static ON_POINTER: AtomicPtr<jni_sys::_jmethodID> = AtomicPtr::new(ptr::null_mut());

#[inline]
unsafe fn stage_w() -> c_int {
    unsafe { services::d64_stage_width() as c_int }
}

#[inline]
unsafe fn stage_h() -> c_int {
    unsafe { services::d64_stage_height() as c_int }
}

fn now() -> f64 {
    unsafe {
        let mut t: libc::timespec = zeroed();
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t);
        t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
    }
}

// ============================================================================
// JNI helper functions
// ============================================================================

#[inline]
unsafe fn env_of_thread() -> *mut JNIEnv {
    let vm = JVM.load(Ordering::Acquire);
    if vm.is_null() {
        return ptr::null_mut();
    }
    let mut env: *mut c_void = ptr::null_mut();
    unsafe {
        if let Some(get_env) = (**vm).GetEnv {
            get_env(vm, &mut env, JNI_VERSION_1_6);
        }
    }
    env as *mut JNIEnv
}

#[inline]
fn jval_i(v: jint) -> jvalue {
    jvalue { i: v }
}

#[inline]
fn jval_z(v: bool) -> jvalue {
    jvalue {
        z: if v { JNI_TRUE } else { JNI_FALSE },
    }
}

#[inline]
fn jval_l(v: jobject) -> jvalue {
    jvalue { l: v }
}

#[inline]
unsafe fn jni_call_void(env: *mut JNIEnv, obj: jobject, method: jmethodID, args: &[jvalue]) {
    if env.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).CallVoidMethodA {
            f(env, obj, method, args.as_ptr());
        }
    }
}

#[inline]
unsafe fn jni_call_object(
    env: *mut JNIEnv,
    obj: jobject,
    method: jmethodID,
    args: &[jvalue],
) -> jobject {
    if env.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        if let Some(f) = (**env).CallObjectMethodA {
            return f(env, obj, method, args.as_ptr());
        }
    }
    ptr::null_mut()
}

#[inline]
unsafe fn jni_delete_local_ref(env: *mut JNIEnv, obj: jobject) {
    if env.is_null() || obj.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).DeleteLocalRef {
            f(env, obj);
        }
    }
}

#[inline]
unsafe fn jni_exception_check(env: *mut JNIEnv) -> bool {
    if env.is_null() {
        return false;
    }
    unsafe {
        if let Some(f) = (**env).ExceptionCheck {
            return f(env) != 0;
        }
    }
    false
}

#[inline]
unsafe fn jni_exception_describe(env: *mut JNIEnv) {
    if env.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).ExceptionDescribe {
            f(env);
        }
    }
}

#[inline]
unsafe fn jni_exception_clear(env: *mut JNIEnv) {
    if env.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).ExceptionClear {
            f(env);
        }
    }
}

#[inline]
unsafe fn jni_get_array_length(env: *mut JNIEnv, array: jarray) -> jsize {
    if env.is_null() || array.is_null() {
        return 0;
    }
    unsafe {
        if let Some(f) = (**env).GetArrayLength {
            return f(env, array);
        }
    }
    0
}

#[inline]
unsafe fn jni_get_byte_array_region(
    env: *mut JNIEnv,
    array: jbyteArray,
    start: jsize,
    len: jsize,
    buf: *mut jbyte,
) {
    if env.is_null() || array.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).GetByteArrayRegion {
            f(env, array, start, len, buf);
        }
    }
}

#[inline]
unsafe fn jni_get_short_array_region(
    env: *mut JNIEnv,
    array: jshortArray,
    start: jsize,
    len: jsize,
    buf: *mut jshort,
) {
    if env.is_null() || array.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).GetShortArrayRegion {
            f(env, array, start, len, buf);
        }
    }
}

#[inline]
unsafe fn jni_new_byte_array(env: *mut JNIEnv, len: jsize) -> jbyteArray {
    if env.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        if let Some(f) = (**env).NewByteArray {
            return f(env, len);
        }
    }
    ptr::null_mut()
}

#[inline]
unsafe fn jni_set_byte_array_region(
    env: *mut JNIEnv,
    array: jbyteArray,
    start: jsize,
    len: jsize,
    buf: *const jbyte,
) {
    if env.is_null() || array.is_null() {
        return;
    }
    unsafe {
        if let Some(f) = (**env).SetByteArrayRegion {
            f(env, array, start, len, buf);
        }
    }
}

unsafe fn bytes_of_slice(env: *mut JNIEnv, bytes: &[u8]) -> jbyteArray {
    let length = bytes.len() as jsize;
    let array = unsafe { jni_new_byte_array(env, length) };
    if !array.is_null() && length > 0 {
        unsafe { jni_set_byte_array_region(env, array, 0, length, bytes.as_ptr().cast()) };
    }
    array
}

unsafe fn bytes_of(env: *mut JNIEnv, text: *const c_char) -> jbyteArray {
    if text.is_null() {
        return unsafe { bytes_of_slice(env, &[]) };
    }
    let slice = unsafe { CStr::from_ptr(text).to_bytes() };
    unsafe { bytes_of_slice(env, slice) }
}

unsafe fn jni_new_string_utf(env: *mut JNIEnv, text: *const c_char) -> jstring {
    if env.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        if let Some(f) = (**env).NewStringUTF {
            return f(env, text);
        }
    }
    ptr::null_mut()
}

unsafe fn copy_jstring(env: *mut JNIEnv, from: jstring) -> String {
    if env.is_null() || from.is_null() {
        return String::new();
    }
    unsafe {
        let Some(get_chars) = (**env).GetStringUTFChars else {
            return String::new();
        };
        let text = get_chars(env, from, ptr::null_mut());
        if text.is_null() {
            return String::new();
        }
        let result = CStr::from_ptr(text).to_string_lossy().into_owned();
        if let Some(release_chars) = (**env).ReleaseStringUTFChars {
            release_chars(env, from, text);
        }
        result
    }
}

unsafe fn get_method_id(env: *mut JNIEnv, cls: jclass, name: &CStr, sig: &CStr) -> jmethodID {
    unsafe {
        if let Some(f) = (**env).GetMethodID {
            return f(env, cls, name.as_ptr(), sig.as_ptr());
        }
    }
    ptr::null_mut()
}

// ============================================================================
// Validation observation snapshot (feature = "android-validation")
// ============================================================================

#[cfg(feature = "android-validation")]
static RECORD_MODE: AtomicU32 = AtomicU32::new(0);
#[cfg(feature = "android-validation")]
static RECORD_RESULT: std::sync::Mutex<Option<CString>> = std::sync::Mutex::new(None);

// Production still satisfies the Java ABI, without a recorder or export state.
#[cfg(not(feature = "android-validation"))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_validationRecord(
    _env: *mut JNIEnv,
    _cls: jclass,
    _action: c_int,
) -> jstring {
    ptr::null_mut()
}

// Keep the runtime and recorder on their owning thread. The UI only requests
// an export and polls for the completed copy.
#[cfg(feature = "android-validation")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_validationRecord(
    env: *mut JNIEnv,
    _cls: jclass,
    action: c_int,
) -> jstring {
    let mut result = RECORD_RESULT.lock().unwrap();
    match action {
        0 | 1 => {
            *result = None;
            RECORD_MODE.store(action as u32, Ordering::Release);
        }
        2 => {
            *result = None;
            let _ = RECORD_MODE.compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire);
        }
        3 => {
            if let Some(text) = result.take() {
                return unsafe { jni_new_string_utf(env, text.as_ptr()) };
            }
        }
        _ => {}
    }
    ptr::null_mut()
}

#[cfg(feature = "android-validation")]
unsafe fn validation_publish() {
    let export = RECORD_MODE.load(Ordering::Acquire) == 2;
    let snapshot = unsafe { services::d64_rpc(c"state".as_ptr()) };
    if snapshot.is_null() {
        return;
    }
    let raw_bytes = unsafe { CStr::from_ptr(snapshot).to_bytes() };
    let mut len = raw_bytes.len();
    while len > 0 && raw_bytes[len - 1].is_ascii_whitespace() {
        len -= 1;
    }
    let mut id = unsafe { services::d64_user_request_id() };
    let mut kind = unsafe { services::d64_user_request_kind() };
    let (requested, acknowledged, drawn, physical) = {
        let st = lock_state();
        if st.legacy_print {
            id = st.user_id;
            kind = 4;
        }
        (
            st.cursor_policy.requested,
            st.cursor_policy.acknowledged,
            st.cursor_drawn,
            st.physical_pointer,
        )
    };
    let size = unsafe { services::d64_user_size() };
    let out = if len > 0 && raw_bytes[len - 1] == b'}' {
        let prefix = String::from_utf8_lossy(&raw_bytes[..len - 1]);
        format!(
            "{prefix},\"user_request\":{{\"id\":{id},\"kind\":{kind},\"size\":{size}}},\
\"pointer_presentation\":{{\"requested\":{requested},\"acknowledged\":{acknowledged},\
\"software\":{},\"physical\":{}}}}}",
            if drawn { "true" } else { "false" },
            if physical { "true" } else { "false" },
        )
    } else {
        String::from_utf8_lossy(raw_bytes).into_owned()
    };
    // Pair the inputs and state on this worker tick. A Java-side poll can
    // arrive several ticks later, when the live validation state has moved on.
    if export {
        let p = unsafe { services::d64_rpc(c"diagnostics".as_ptr()) };
        if !p.is_null() {
            let recording = unsafe { CStr::from_ptr(p) }.to_string_lossy();
            let pair = format!(r#"{{"recording":{},"state":{out}}}"#, recording.trim());
            let mut result = RECORD_RESULT.lock().unwrap();
            if RECORD_MODE.compare_exchange(2, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                *result = CString::new(pair).ok();
            }
        }
    }
    let cstr = CString::new(out.replace('\0', " ")).ok();
    let mut st = lock_state();
    st.validation_snapshot = cstr;
}

// ============================================================================
// Runtime host service callbacks
// ============================================================================

unsafe extern "C" fn host_asset(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut u8,
    cap: u32,
) -> u32 {
    let length = unsafe { services::pack_read(&raw const (*PACKS.get()).images, name, out, cap) };
    if length == 0 && !name.is_null() {
        let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
        ndk::log_info(&format!("missing image {s}"));
    }
    length
}

unsafe extern "C" fn host_asset_view(
    _ctx: *mut c_void,
    name: *const c_char,
    length: *mut u32,
) -> *const u8 {
    unsafe { services::pack_view(&raw const (*PACKS.get()).images, name, length) }
}

unsafe extern "C" fn host_text(
    _ctx: *mut c_void,
    utf8: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
    coverage: *mut u8,
) -> bool {
    let env = unsafe { env_of_thread() };
    if env.is_null() || width <= 0 || height <= 0 {
        return false;
    }
    let text = unsafe { bytes_of(env, utf8) };
    let (font, size, align, ascent, line_height, face) = if !style.is_null() {
        let s = unsafe { &*style };
        (
            s.font as jint,
            s.size as jint,
            s.align as jint,
            s.ascent as jint,
            s.line_height as jint,
            s.face as jint,
        )
    } else {
        (0, 0, 0, 0, 0, 0)
    };
    let args = [
        jval_l(text),
        jval_i(width),
        jval_i(height),
        jval_i(font),
        jval_i(size),
        jval_i(align),
        jval_i(ascent),
        jval_i(line_height),
        jval_i(face),
    ];
    let plane = unsafe {
        jni_call_object(
            env,
            ACTIVITY.load(Ordering::Acquire),
            ON_TEXT.load(Ordering::Acquire),
            &args,
        ) as jbyteArray
    };
    unsafe { jni_delete_local_ref(env, text) };
    if unsafe { jni_exception_check(env) } {
        unsafe {
            jni_exception_describe(env);
            jni_exception_clear(env);
        }
        return false;
    }
    let expected = width.saturating_mul(height);
    let ok = !plane.is_null() && unsafe { jni_get_array_length(env, plane) } == expected;
    if ok {
        unsafe { jni_get_byte_array_region(env, plane, 0, expected, coverage.cast()) };
    }
    unsafe { jni_delete_local_ref(env, plane) };
    ok
}

unsafe fn formats_of(
    env: *mut JNIEnv,
    formats: *const dg_text_format_t,
    count: c_uint,
) -> jintArray {
    if count == 0 || count > 4096 || formats.is_null() {
        return ptr::null_mut();
    }
    let total = (count as usize) * 10;
    let mut packed: Vec<jint> = Vec::with_capacity(total);
    for i in 0..count as usize {
        let f = unsafe { &*formats.add(i) };
        packed.extend_from_slice(&[
            f.offset as jint,
            f.font as jint,
            f.size as jint,
            f.face as jint,
            f.align as jint,
            f.ascent as jint,
            f.line_height as jint,
            f.rgb as jint,
            f.char_spacing as jint,
            f.layout_flags as jint,
        ]);
    }
    let out = unsafe {
        if let Some(f) = (**env).NewIntArray {
            f(env, total as jsize)
        } else {
            ptr::null_mut()
        }
    };
    if !out.is_null() {
        unsafe {
            if let Some(f) = (**env).SetIntArrayRegion {
                f(env, out, 0, total as jsize, packed.as_ptr());
            }
        }
    }
    out
}

unsafe extern "C" fn host_text_rich(
    _ctx: *mut c_void,
    utf8: *const c_char,
    width: c_int,
    height: c_int,
    formats: *const dg_text_format_t,
    count: c_uint,
    pixels: *mut u32,
) -> bool {
    let env = unsafe { env_of_thread() };
    if env.is_null() || width <= 0 || height <= 0 {
        return false;
    }
    let text = unsafe { bytes_of(env, utf8) };
    let styles = unsafe { formats_of(env, formats, count) };
    let plane: jbyteArray = if !styles.is_null() {
        let args = [jval_l(text), jval_i(width), jval_i(height), jval_l(styles)];
        unsafe {
            jni_call_object(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_TEXT_RICH.load(Ordering::Acquire),
                &args,
            ) as jbyteArray
        }
    } else {
        ptr::null_mut()
    };
    unsafe {
        jni_delete_local_ref(env, text);
        jni_delete_local_ref(env, styles);
    }
    if unsafe { jni_exception_check(env) } {
        unsafe {
            jni_exception_describe(env);
            jni_exception_clear(env);
        }
        return false;
    }
    let expected = width.saturating_mul(height).saturating_mul(4);
    let ok = !plane.is_null() && unsafe { jni_get_array_length(env, plane) } == expected;
    if ok {
        unsafe { jni_get_byte_array_region(env, plane, 0, expected, pixels.cast()) };
    }
    unsafe { jni_delete_local_ref(env, plane) };
    ok
}

unsafe extern "C" fn host_layout_rich(
    _ctx: *mut c_void,
    utf8: *const c_char,
    width: c_int,
    height: c_int,
    formats: *const dg_text_format_t,
    count: c_uint,
    boxes: *mut i16,
    max: c_int,
) -> c_int {
    let env = unsafe { env_of_thread() };
    if env.is_null() || width <= 0 || height <= 0 {
        return 0;
    }
    let text = unsafe { bytes_of(env, utf8) };
    let styles = unsafe { formats_of(env, formats, count) };
    let placed: jshortArray = if !styles.is_null() {
        let args = [jval_l(text), jval_i(width), jval_i(height), jval_l(styles)];
        unsafe {
            jni_call_object(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_LAYOUT_RICH.load(Ordering::Acquire),
                &args,
            ) as jshortArray
        }
    } else {
        ptr::null_mut()
    };
    unsafe {
        jni_delete_local_ref(env, text);
        jni_delete_local_ref(env, styles);
    }
    if unsafe { jni_exception_check(env) } {
        unsafe {
            jni_exception_describe(env);
            jni_exception_clear(env);
        }
        return 0;
    }
    if placed.is_null() {
        return 0;
    }
    let mut n = unsafe { jni_get_array_length(env, placed) } / 4;
    if n > max {
        n = max;
    }
    if n > 0 {
        unsafe { jni_get_short_array_region(env, placed, 0, n * 4, boxes) };
    }
    unsafe { jni_delete_local_ref(env, placed) };
    n
}

unsafe extern "C" fn host_layout(
    _ctx: *mut c_void,
    utf8: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
    boxes: *mut i16,
    max_chars: c_int,
) -> c_int {
    let env = unsafe { env_of_thread() };
    if env.is_null() || width <= 0 || height <= 0 {
        return 0;
    }
    let text = unsafe { bytes_of(env, utf8) };
    let (font, size, align, ascent, line_height, face) = if !style.is_null() {
        let s = unsafe { &*style };
        (
            s.font as jint,
            s.size as jint,
            s.align as jint,
            s.ascent as jint,
            s.line_height as jint,
            s.face as jint,
        )
    } else {
        (0, 0, 0, 0, 0, 0)
    };
    let args = [
        jval_l(text),
        jval_i(width),
        jval_i(height),
        jval_i(font),
        jval_i(size),
        jval_i(align),
        jval_i(ascent),
        jval_i(line_height),
        jval_i(face),
    ];
    let placed = unsafe {
        jni_call_object(
            env,
            ACTIVITY.load(Ordering::Acquire),
            ON_LAYOUT.load(Ordering::Acquire),
            &args,
        ) as jshortArray
    };
    unsafe { jni_delete_local_ref(env, text) };
    if unsafe { jni_exception_check(env) } {
        unsafe {
            jni_exception_describe(env);
            jni_exception_clear(env);
        }
        return 0;
    }
    if placed.is_null() {
        return 0;
    }
    let mut count = unsafe { jni_get_array_length(env, placed) } / 4;
    if count > max_chars {
        count = max_chars;
    }
    if count > 0 {
        unsafe { jni_get_short_array_region(env, placed, 0, count * 4, boxes) };
    }
    unsafe { jni_delete_local_ref(env, placed) };
    count
}

unsafe extern "C" fn host_sound_pause(_ctx: *mut c_void, channel: c_uint, paused: bool) {
    unsafe { services::audio_pause(channel, paused) };
}

unsafe extern "C" fn host_sound_break_loop(_ctx: *mut c_void, channel: c_uint) {
    unsafe { services::audio_break_loop(channel) };
}

unsafe extern "C" fn host_sound_position(_ctx: *mut c_void, channel: c_uint) -> i32 {
    unsafe { services::audio_position_ms(channel) }
}

unsafe extern "C" fn host_sound(
    _ctx: *mut c_void,
    channel: c_uint,
    asset: *const c_char,
    looping: bool,
    loop_start: u32,
    loop_end: u32,
) {
    unsafe { services::audio_play(channel, asset, looping, loop_start, loop_end) };
}

unsafe extern "C" fn host_flash_sound(
    _ctx: *mut c_void,
    id: u32,
    sound: *const dg_flash_audio_t,
) {
    unsafe { services::audio_flash_update(id, sound) };
}

unsafe extern "C" fn host_gain(_ctx: *mut c_void, channel: c_uint, gain: f32) {
    unsafe { services::audio_gain(channel, gain) };
}

/// A committed save generation: the flash image is written whole beside the
/// old one and replaces it, so an interrupted write keeps the previous save.
unsafe extern "C" fn host_save_commit(_ctx: *mut c_void, mut ok: bool) {
    if ok {
        let save_path = lock_state().save_path.clone();
        let temp_path = format!("{save_path}.new");
        let flash_ptr = unsafe { services::d64_flash() };
        let flash_len = unsafe { services::d64_flash_bytes() as usize };
        ok = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&temp_path)?;
            if flash_len > 0 && !flash_ptr.is_null() {
                let slice = unsafe { std::slice::from_raw_parts(flash_ptr, flash_len) };
                file.write_all(slice)?;
            }
            file.flush()?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp_path, &save_path)?;
            Ok(())
        })()
        .is_ok();
    }
    let env = unsafe { env_of_thread() };
    if !env.is_null() {
        let args = [jval_z(ok)];
        unsafe {
            jni_call_void(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_SAVED.load(Ordering::Acquire),
                &args,
            );
        }
    }
}

unsafe extern "C" fn host_trace(_ctx: *mut c_void, text: *const c_char) {
    ndk::log_info_cstr(text);
}

unsafe extern "C" fn host_stream(
    _ctx: *mut c_void,
    channel: c_uint,
    name: *const c_char,
) -> u32 {
    if name.is_null() {
        unsafe { services::audio_stop(channel) };
        return 0;
    }
    unsafe { services::audio_play_stream(channel, name) }
}

unsafe extern "C" fn host_data(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut u8,
    cap: u32,
) -> i32 {
    let data_pack = unsafe { &raw const (*PACKS.get()).data };
    let entry = unsafe { services::pack_find(data_pack, name) };
    if entry.is_null() {
        return -1;
    }
    let len = unsafe { (*entry).length };
    if !out.is_null() && cap >= len {
        unsafe {
            ptr::copy_nonoverlapping(pack_data(data_pack, entry), out, len as usize);
        }
    }
    len as i32
}

unsafe extern "C" fn host_video(
    _ctx: *mut c_void,
    sprite: c_uint,
    asset: *const c_char,
    audio: *const c_char,
    time: f64,
    rate: f64,
    serial: c_uint,
    gain: f32,
) {
    unsafe { services::video_update(sprite, asset, audio, time, rate, serial, gain) };
}

unsafe extern "C" fn host_video_frame(
    _ctx: *mut c_void,
    sprite: c_uint,
    out: *mut u32,
    cap: u32,
    width: *mut c_uint,
    height: *mut c_uint,
) -> bool {
    unsafe { services::video_frame(sprite, out, cap, width, height) }
}

#[cfg(feature = "android-gl")]
unsafe extern "C" fn host_video_yuv(
    _ctx: *mut c_void,
    sprite: c_uint,
    out: *mut wc_video_yuv_t,
) -> bool {
    unsafe { services::video_yuv(sprite, out) }
}

unsafe extern "C" fn host_video_revision(_ctx: *mut c_void) -> c_uint {
    unsafe { services::video_revision() }
}

// ============================================================================
// Game thread helpers
// ============================================================================

unsafe fn stopped(status: c_int, message: &str) {
    let env = unsafe { env_of_thread() };
    if env.is_null() {
        return;
    }
    let text = unsafe { bytes_of_slice(env, message.as_bytes()) };
    let args = [jval_i(status), jval_l(text)];
    unsafe {
        jni_call_void(
            env,
            ACTIVITY.load(Ordering::Acquire),
            ON_STOPPED.load(Ordering::Acquire),
            &args,
        );
        jni_delete_local_ref(env, text);
    }
}

unsafe fn load() -> Result<(), String> {
    let packs = unsafe { &mut *PACKS.get() };
    let specs: [(&CStr, *mut pack_t); 5] = [
        (c"images", &raw mut packs.images),
        (c"audio", &raw mut packs.sounds),
        (c"streams", &raw mut packs.streams),
        (c"data", &raw mut packs.data),
        (c"video", &raw mut packs.videos),
    ];
    let mut err_buf = [0 as c_char; 512];
    for (kind, pack) in specs {
        let ok = unsafe {
            services::pack_open(pack, kind.as_ptr(), err_buf.as_mut_ptr(), err_buf.len())
        };
        if !ok {
            let msg = unsafe { CStr::from_ptr(err_buf.as_ptr()).to_string_lossy().into_owned() };
            return Err(msg);
        }
    }
    let mut length: usize = 0;
    let package = unsafe { services::game_asset(c"game.d64p".as_ptr(), &mut length) };
    if package.is_null() {
        return Err("game.d64p is missing".to_string());
    }
    let loaded = unsafe { services::d64_load_package(package.cast(), length) };
    unsafe { libc::free(package.cast()) };
    if loaded == 0 {
        let pkg_err = unsafe { services::d64_package_error() };
        let detail = if pkg_err.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(pkg_err).to_string_lossy().into_owned() }
        };
        return Err(format!("The game package was rejected: {detail}"));
    }
    let flash = unsafe { services::d64_flash() };
    let flash_bytes = unsafe { services::d64_flash_bytes() };
    let save_path = lock_state().save_path.clone();
    match std::fs::metadata(&save_path) {
        Ok(meta) => {
            let size = meta.len();
            if size > flash_bytes as u64 || (size != flash_bytes as u64 && size != 131072) {
                return Err(
                    "Save data size is invalid; existing saves were not changed".to_string()
                );
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => {
            return Err(
                "Save data could not be opened; existing saves were not changed".to_string(),
            );
        }
    }
    let save_path_c = CString::new(save_path.as_str()).unwrap_or_default();
    let mut saved: usize = 0;
    let save = unsafe { services::read_file(save_path_c.as_ptr(), &mut saved) };
    if save.is_null() && std::fs::metadata(&save_path).is_ok() {
        return Err("Save data could not be read; existing saves were not changed".to_string());
    }
    unsafe {
        (*WORKER.get()).save_migrated = !save.is_null() && saved != flash_bytes as usize;
    }
    if !save.is_null() {
        let ok = saved <= u32::MAX as usize
            && unsafe { services::d64_flash_import(save.cast(), saved as c_uint) } != 0;
        unsafe { libc::free(save.cast()) };
        if !ok {
            return Err("Save data unreadable; existing saves were not changed".to_string());
        }
    } else if !flash.is_null() && flash_bytes > 0 {
        unsafe { ptr::write_bytes(flash, 0xff, flash_bytes as usize) };
    }
    Ok(())
}

#[cfg(feature = "android-gl")]
unsafe fn gl_sync_surface() {
    let gl_ctx = unsafe { (*WORKER.get()).gl_ctx };
    if gl_ctx.is_null() {
        return;
    }
    let (target, generation) = {
        let st = lock_state();
        let target = st.window;
        let generation = st.surface_generation;
        if !target.is_null() {
            unsafe { ndk::window_acquire(target) };
        }
        (target, generation)
    };
    if target.is_null() {
        unsafe { services::d64_gl_detach(gl_ctx) };
        return;
    }
    let ok = unsafe {
        services::gl_prepare(
            gl_ctx,
            target,
            generation,
            stage_w() as c_uint,
            stage_h() as c_uint,
        )
    };
    unsafe { ndk::window_release(target) };
    if !ok {
        unsafe { services::d64_gl_detach(gl_ctx) };
    }
}

unsafe fn present(pixels: *const u32) -> bool {
    // A surface can stall in the compositor. Never hold the UI state lock
    // while waiting for Android's producer/consumer buffers.
    let (target, generation) = {
        let st = lock_state();
        let target = st.window;
        let generation = st.surface_generation;
        if !target.is_null() {
            unsafe { ndk::window_acquire(target) };
        }
        (target, generation)
    };
    if target.is_null() {
        return false;
    }
    let width = unsafe { stage_w() };
    let height = unsafe { stage_h() };

    #[cfg(feature = "android-gl")]
    {
        let gl_ctx = unsafe { (*WORKER.get()).gl_ctx };
        if !gl_ctx.is_null()
            && unsafe {
                services::gl_prepare(
                    gl_ctx,
                    target,
                    generation,
                    width as c_uint,
                    height as c_uint,
                )
            }
        {
            let mut dirty = [0 as c_int; 4];
            let dirty_ptr = if unsafe { services::d64_dirty_rect(dirty.as_mut_ptr()) } {
                dirty.as_ptr()
            } else {
                ptr::null()
            };
            let mut posted = unsafe {
                services::d64_gl_present(
                    gl_ctx,
                    services::d64_gpu_rendered(),
                    pixels,
                    dirty_ptr,
                    services::d64_gpu_cursor(),
                )
            };
            {
                let mut st = lock_state();
                posted = posted && st.window == target && st.surface_generation == generation;
                if posted {
                    st.displayed_generation = generation;
                }
            }
            unsafe { ndk::window_release(target) };
            return posted;
        }
        if unsafe { services::d64_gpu_rendered() } {
            // Surface/EGL failed after a GPU-only render; retry once on CPU path.
            unsafe { ndk::window_release(target) };
            return false;
        }
    }

    if CONFIGURED_GENERATION.load(Ordering::Relaxed) != generation {
        if unsafe {
            ndk::window_set_buffers_geometry(target, width, height, WINDOW_FORMAT_RGBX_8888)
        } != 0
        {
            unsafe { ndk::window_release(target) };
            return false;
        }
        CONFIGURED_GENERATION.store(generation, Ordering::Relaxed);
    }

    let mut posted = false;
    let mut buffer: ANativeWindow_Buffer = unsafe { zeroed() };
    if unsafe { ndk::window_lock(target, &mut buffer, ptr::null_mut()) } == 0 {
        let out = buffer.bits as *mut u32;
        if !pixels.is_null() && !out.is_null() {
            if buffer.stride == width && buffer.width >= width && buffer.height >= height {
                let count = (width as usize) * (height as usize);
                unsafe { ptr::copy_nonoverlapping(pixels, out, count) };
            } else {
                let copy_pixels = buffer.width.min(width).max(0) as usize;
                let rows = height.min(buffer.height).max(0) as usize;
                for y in 0..rows {
                    unsafe {
                        ptr::copy_nonoverlapping(
                            pixels.add(y * width as usize),
                            out.add(y * buffer.stride as usize),
                            copy_pixels,
                        );
                    }
                }
            }
        }
        posted = unsafe { ndk::window_unlock_and_post(target) } == 0;
    }
    {
        let mut st = lock_state();
        posted = posted && st.window == target && st.surface_generation == generation;
        if posted {
            st.displayed_generation = generation;
        }
    }
    unsafe { ndk::window_release(target) };
    posted
}

fn text_hold(on: bool) {
    let mut st = lock_state();
    let previous = st.holds;
    if on {
        st.holds |= HOLD_TEXT;
    } else {
        st.holds &= !HOLD_TEXT;
    }
    if st.holds != previous {
        st.cursor_dirty = true;
        unsafe { services::audio_suspend(st.holds != 0) };
        st.reset_clock = true;
        let SharedState { pad, mouse, .. } = &mut *st;
        host_input_resume(pad, mouse);
    }
    CHANGED.notify_all();
}

fn user_hold(id: c_uint, kind: c_uint) {
    let mut st = lock_state();
    st.user_id = id;
    st.user_kind = kind;
    let previous = st.holds;
    if kind != 0 {
        st.holds |= HOLD_USER;
    } else {
        st.holds &= !HOLD_USER;
    }
    if st.holds != previous {
        st.cursor_dirty = true;
        unsafe { services::audio_suspend(st.holds != 0) };
        st.reset_clock = true;
        let SharedState { pad, mouse, .. } = &mut *st;
        host_input_resume(pad, mouse);
    }
    CHANGED.notify_all();
}

unsafe fn publish_user(env: *mut JNIEnv) -> bool {
    if lock_state().legacy_print {
        return true;
    }
    let id = unsafe { services::d64_user_request_id() };
    let kind = unsafe { services::d64_user_request_kind() };
    if kind == 0 {
        let previous = lock_state().user_kind != 0;
        if previous {
            user_hold(0, 0);
            #[cfg(feature = "android-validation")]
            unsafe {
                validation_publish();
            }
        }
        return false;
    }
    let same = {
        let st = lock_state();
        st.user_id == id && st.user_kind == kind
    };
    if same {
        return true;
    }
    let size = unsafe { services::d64_user_size() };
    let data_ptr = unsafe { services::d64_user_data() };
    if id == 0 || kind > 4 || size > USER_RAW_LIMIT || (size != 0 && data_ptr.is_null()) {
        lock_state().input_failure = "Invalid player document request".to_string();
        return true;
    }
    user_hold(id, kind);
    #[cfg(feature = "android-validation")]
    unsafe {
        validation_publish();
    }
    let title = unsafe { bytes_of(env, services::d64_user_title()) };
    let name = unsafe { bytes_of(env, services::d64_user_name()) };
    let filter = unsafe { bytes_of(env, services::d64_user_filter()) };
    let data = unsafe { jni_new_byte_array(env, size as jsize) };
    if size != 0 && !data.is_null() {
        unsafe { jni_set_byte_array_region(env, data, 0, size as jsize, data_ptr.cast()) };
    }
    if !unsafe { jni_exception_check(env) } {
        let args = [
            jval_i(id as jint),
            jval_i(kind as jint),
            jval_l(title),
            jval_l(name),
            jval_l(filter),
            jval_l(data),
        ];
        unsafe {
            jni_call_void(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_USER.load(Ordering::Acquire),
                &args,
            );
        }
    }
    if unsafe { jni_exception_check(env) } {
        unsafe { jni_exception_clear(env) };
        lock_state().input_failure = "Android could not open the document dialog".to_string();
    }
    unsafe {
        jni_delete_local_ref(env, title);
        jni_delete_local_ref(env, name);
        jni_delete_local_ref(env, filter);
        jni_delete_local_ref(env, data);
    }
    true
}

/// Returns true only for completion of the older document-index print service.
unsafe fn run_user_message(env: *mut JNIEnv) -> bool {
    let (message, current, is_legacy) = {
        let mut st = lock_state();
        let message = std::mem::take(&mut st.user_message);
        let current = message.id == st.user_id && message.kind == st.user_kind;
        let is_legacy = st.legacy_print;
        (message, current, is_legacy)
    };
    if message.action == 0 {
        return false;
    }
    let mut legacy_done = false;
    if current
        && is_legacy
        && message.kind == 4
        && (message.action == USER_COMPLETE || message.action == USER_CANCEL)
    {
        lock_state().legacy_print = false;
        legacy_done = true;
    } else if current
        && !is_legacy
        && message.id == unsafe { services::d64_user_request_id() }
        && message.kind == unsafe { services::d64_user_request_kind() }
    {
        if message.action == USER_REPLY {
            let data_ptr = if message.data.is_empty() {
                ptr::null()
            } else {
                message.data.as_ptr()
            };
            let pixels_ptr = if message.pixels.is_empty() {
                ptr::null()
            } else {
                message.pixels.as_ptr()
            };
            let accepted = unsafe {
                services::d64_user_reply(
                    message.id,
                    message.name.as_ptr().cast(),
                    data_ptr,
                    message.size,
                    pixels_ptr,
                    message.width,
                    message.height,
                )
            } != 0;
            let args = [
                jval_i(message.id as jint),
                jval_i(message.kind as jint),
                jval_z(accepted),
            ];
            unsafe {
                jni_call_void(
                    env,
                    ACTIVITY.load(Ordering::Acquire),
                    ON_USER_REPLY.load(Ordering::Acquire),
                    &args,
                );
            }
        } else if message.action == USER_CANCEL {
            unsafe { services::d64_user_cancel(message.id) };
        } else if message.action == USER_COMPLETE {
            unsafe {
                services::d64_user_complete(message.id, if message.success { 1 } else { 0 })
            };
        }
    }
    drop(message);
    unsafe { publish_user(env) };
    legacy_done
}

/// The game worker is the only engine owner. UI commands carry an entry
/// generation so a dismissed dialog cannot edit a later field.
unsafe fn run_command(env: *mut JNIEnv, c: &host_command_t) {
    if c.kind == host_command_kind_t::HOST_KEY {
        unsafe { services::d64_key(c.code, c.character, if c.down { 1 } else { 0 }) };
        return;
    }
    let worker = unsafe { &mut *WORKER.get() };
    if worker.entry_sprite == 0 || c.code != worker.entry_token {
        return;
    }
    if c.kind == host_command_kind_t::HOST_TYPE && worker.key_entry {
        unsafe {
            services::d64_type_key(c.character, 1);
            services::d64_type_key(c.character, 0);
        }
    } else if c.kind == host_command_kind_t::HOST_CANCEL {
        worker.entry_sprite = 0;
        worker.key_entry = false;
        text_hold(false);
    } else if c.kind == host_command_kind_t::HOST_COMMIT && !worker.key_entry {
        let accepted =
            unsafe { services::d64_edit_text(worker.entry_sprite, c.text.as_ptr().cast()) } != 0;
        if accepted {
            worker.entry_sprite = 0;
            text_hold(false);
        }
        let args = [jval_i(c.code as jint), jval_z(accepted)];
        unsafe {
            jni_call_void(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_COMMITTED.load(Ordering::Acquire),
                &args,
            );
        }
    }
}

/// Shows the activity's text entry for a field, its rectangle from the last
/// `d64_text_field` or `d64_key_field`.
unsafe fn show_entry(sprite: c_uint, keys: bool) {
    let rect = unsafe { services::d64_text_field_rect() };
    let worker = unsafe { &mut *WORKER.get() };
    worker.entry_sprite = sprite;
    worker.next_entry_token = worker.next_entry_token.wrapping_add(1);
    worker.entry_token = worker.next_entry_token;
    if worker.entry_token == 0 {
        worker.next_entry_token = worker.next_entry_token.wrapping_add(1);
        worker.entry_token = worker.next_entry_token;
    }
    worker.key_entry = keys;
    let env = unsafe { env_of_thread() };
    let value = unsafe { bytes_of(env, services::d64_text_value(sprite)) };
    let width = unsafe { stage_w() };
    let height = unsafe { stage_h() };
    // The activity places it in the 640x480 units its mouse speaks.
    let (r0, r1, r2, r3) = unsafe { (*rect, *rect.add(1), *rect.add(2), *rect.add(3)) };
    let args = [
        jval_i(worker.entry_token as jint),
        jval_l(value),
        jval_i(r0 * 640 / width),
        jval_i(r1 * 480 / height),
        jval_i(r2 * 640 / width),
        jval_i(r3 * 480 / height),
        jval_z(keys),
    ];
    unsafe {
        jni_call_void(
            env,
            ACTIVITY.load(Ordering::Acquire),
            ON_ENTRY.load(Ordering::Acquire),
            &args,
        );
        jni_delete_local_ref(env, value);
    }
}

/// Opens text entry over the field at the pointer: the game holds until the
/// activity commits or cancels it.
unsafe fn open_entry(x: c_int, y: c_int) -> bool {
    let sprite = unsafe { services::d64_text_field(x, y) };
    if sprite == 0 {
        return false;
    }
    text_hold(true);
    unsafe { show_entry(sprite, false) };
    true
}

/// A key field (Mucklas' name) takes the TV's keyboard when it starts taking
/// a name and when it is clicked, and lets it go when the game is done with
/// it. The game runs meanwhile: each character the keyboard types reaches its
/// key handlers at once (`Native.typeKey`), as in the browser player.
unsafe fn serve_key_field(clicked: bool, x: c_int, y: c_int) {
    let taking = unsafe { services::d64_key_field(0, 0, 1) };
    let worker = unsafe { &mut *WORKER.get() };
    if worker.key_entry && taking == 0 {
        let env = unsafe { env_of_thread() };
        let args = [jval_i(worker.entry_token as jint)];
        unsafe {
            jni_call_void(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_ENTRY_CLOSED.load(Ordering::Acquire),
                &args,
            );
        }
        worker.entry_sprite = 0;
        worker.key_entry = false;
    } else if taking != 0
        && worker.entry_sprite == 0
        && (!worker.was_taking
            || (clicked && unsafe { services::d64_key_field(x, y, 0) } == taking))
    {
        unsafe {
            services::d64_key_field(0, 0, 1); // the rectangle of the field itself
            show_entry(taking, true);
        }
    }
    worker.was_taking = taking != 0;
}

unsafe fn publish_cursor(env: *mut JNIEnv, kind: c_int) {
    let (notify, sequence) = {
        let mut st = lock_state();
        host_cursor_request(&mut st.cursor_policy, kind);
        let notify = st.cursor_policy.changed
            && !st.window.is_null()
            && st.displayed_generation == st.surface_generation;
        if notify {
            st.cursor_policy.changed = false;
        }
        (notify, st.cursor_policy.sequence)
    };
    if notify {
        let args = [jval_i(sequence as jint), jval_i(kind as jint)];
        unsafe {
            jni_call_void(
                env,
                ACTIVITY.load(Ordering::Acquire),
                ON_POINTER.load(Ordering::Acquire),
                &args,
            );
        }
    }
}

/// Only a successfully posted current-surface frame authorizes native icons.
/// The caller retries this same CPU image even when the next render is cached.
unsafe fn post_cursor_frame(
    env: *mut JNIEnv,
    pixels: *const u32,
    software: bool,
    kind: c_int,
    redraw: &mut bool,
) -> bool {
    if !unsafe { present(pixels) } {
        *redraw = true;
        return false;
    }
    lock_state().cursor_drawn = software;
    *redraw = false;
    unsafe { publish_cursor(env, kind) };
    true
}

// ============================================================================
// Game worker thread main loop
// ============================================================================

fn game_thread_main() {
    unsafe {
        let vm = JVM.load(Ordering::Acquire);
        let mut raw_env: *mut c_void = ptr::null_mut();
        if !vm.is_null() {
            if let Some(attach) = (**vm).AttachCurrentThread {
                attach(vm, &mut raw_env, ptr::null_mut());
            }
        }
        let env = raw_env as *mut JNIEnv;

        game_loop(env);

        // Dispose runtime objects before their host services and mapped asset packs.
        // A non-finishing Activity recreation reuses this native library/process.
        services::d64_shutdown();
        #[cfg(feature = "android-gl")]
        {
            services::d64_set_gpu(zeroed());
            let worker = &mut *WORKER.get();
            services::d64_gl_destroy(worker.gl_ctx);
            worker.gl_ctx = ptr::null_mut();
        }
        services::video_close_all();
        services::audio_shutdown();
        let packs = &mut *PACKS.get();
        let pack_ptrs = [
            &raw mut packs.images,
            &raw mut packs.sounds,
            &raw mut packs.streams,
            &raw mut packs.data,
            &raw mut packs.videos,
        ];
        for pack in pack_ptrs {
            services::pack_close(pack);
        }
        if !vm.is_null() {
            if let Some(detach) = (**vm).DetachCurrentThread {
                detach(vm);
            }
        }
    }
}

unsafe fn game_loop(env: *mut JNIEnv) {
    if let Err(err) = unsafe { load() } {
        unsafe { stopped(1, &err) };
        return;
    }

    let host = web_host_t {
        asset: Some(host_asset),
        asset_view: Some(host_asset_view),
        text: Some(host_text),
        layout: Some(host_layout),
        rich_text: Some(host_text_rich),
        rich_layout: Some(host_layout_rich),
        sound: Some(host_sound),
        sound_pause: Some(host_sound_pause),
        sound_break_loop: Some(host_sound_break_loop),
        sound_position: Some(host_sound_position),
        gain: Some(host_gain),
        save_commit: Some(host_save_commit),
        trace: Some(host_trace),
        stream: Some(host_stream),
        data: Some(host_data),
        video: Some(host_video),
        video_frame: Some(host_video_frame),
        #[cfg(feature = "android-gl")]
        video_yuv: Some(host_video_yuv),
        #[cfg(not(feature = "android-gl"))]
        video_yuv: None,
        video_revision: Some(host_video_revision),
        flash_sound: Some(host_flash_sound),
        ctx: ptr::null_mut(),
    };
    unsafe {
        services::web_runtime_host(host);
        let packs = &*PACKS.get();
        services::audio_init(&raw const packs.sounds, &raw const packs.streams);
        services::audio_volume(f32::from_bits(VOLUME_BITS.load(Ordering::SeqCst)));
        {
            let st = lock_state();
            services::audio_suspend(st.holds != 0);
        }
        services::video_init(&raw const packs.videos);
        // Keep OpenMP workers warm across consecutive bitmap draws within one frame
        // (2 ms avoids futex wake/sleep thrashing between layers) while still
        // parking cleanly when idle between frames.
        libc::setenv(c"KMP_BLOCKTIME".as_ptr(), c"2".as_ptr(), 1);
    }

    #[cfg(feature = "android-validation")]
    let seed: c_uint = 42; // Repeatable port observations; original projector seeds are unobserved.
    #[cfg(not(feature = "android-validation"))]
    let seed: c_uint =
        ((now() * 1e6) as u64 as c_uint) ^ (unsafe { libc::getpid() } as c_uint).wrapping_mul(2654435761);

    unsafe {
        #[cfg(feature = "android-validation")]
        if RECORD_MODE.load(Ordering::Acquire) != 0 {
            services::d64_rpc(c"diagnostics record".as_ptr());
        }
        services::d64_boot(seed);
        let failure = services::d64_error();
        if !failure.is_null() && *failure != 0 {
            let msg = CStr::from_ptr(failure).to_string_lossy();
            stopped(1, &msg);
            return;
        }
    }

    #[cfg(feature = "android-gl")]
    unsafe {
        let worker = &mut *WORKER.get();
        let budget = director64_runtime::profile::active_profile().image_budget;
        worker.gl_ctx = services::d64_gl_create(if budget != 0 {
            budget
        } else {
            WEB_IMAGE_BUDGET as usize
        });
        if !worker.gl_ctx.is_null() {
            services::d64_set_gpu(services::d64_gl_gpu(worker.gl_ctx));
        }
    }

    unsafe {
        let worker = &mut *WORKER.get();
        if worker.save_migrated {
            host_save_commit(ptr::null_mut(), true);
            worker.save_migrated = false;
        }
    }

    let mut last = now();
    let mut phase: f64 = 0.0;
    let mut dropped: f64 = 0.0;
    let mut window_start = last;
    let mut service_cost: f64 = 0.0;
    let mut render_cost: f64 = 0.0;
    let mut present_cost: f64 = 0.0;
    let mut window_sequence: c_uint = 0;
    let mut steps: c_uint = 0;
    let mut renders: c_uint = 0;
    let mut printed: c_uint = 0;
    let mut injected = [0 as c_uint; 3];
    let mut injections: c_uint = 0;
    let mut redraw = true;
    let mut held = false;

    unsafe { publish_user(env) };
    #[cfg(feature = "android-validation")]
    let mut observed_at: f64 = 0.0;

    loop {
        let (quit, hold_now, cursor_redraw, queue_error) = {
            let mut st = lock_state();
            while !st.quitting && st.holds != 0 && st.input_failure.is_empty() {
                if st.user_message.action != 0 {
                    break;
                }
                let (entry_token, typing) = unsafe {
                    let w = &*WORKER.get();
                    (w.entry_token, w.key_entry && w.entry_sprite != 0)
                };
                if host_command_index(
                    &st.commands,
                    unsafe { services::d64_key_capacity() },
                    entry_token,
                    typing,
                ) >= 0
                {
                    break;
                }
                if !held {
                    held = true;
                    steps = 0;
                    renders = 0;
                    service_cost = 0.0;
                    render_cost = 0.0;
                    present_cost = 0.0;
                    window_start = now();
                }
                if st.fresh_surface || st.cursor_dirty {
                    break;
                }
                #[cfg(feature = "android-gl")]
                if st.window.is_null() && unsafe { services::d64_gl_ready((*WORKER.get()).gl_ctx) } {
                    drop(st);
                    unsafe { services::d64_gl_detach((*WORKER.get()).gl_ctx) };
                    st = lock_state();
                    continue;
                }
                if redraw && !st.window.is_null() {
                    let (guard, _) = CHANGED
                        .wait_timeout(st, Duration::from_millis(16))
                        .unwrap_or_else(|e| e.into_inner());
                    st = guard;
                    break;
                }
                st = CHANGED.wait(st).unwrap_or_else(|e| e.into_inner());
            }

            let quit = st.quitting;
            let hold_now = st.holds != 0;
            let cursor_redraw = st.cursor_dirty;
            st.cursor_dirty = false;
            if st.fresh_surface {
                st.fresh_surface = false;
                redraw = true;
            }
            if st.reset_clock || (!hold_now && held) {
                held = hold_now;
                st.reset_clock = false;
                let t = now();
                last = t;
                window_start = t;
                phase = 0.0;
                steps = 0;
                renders = 0;
                service_cost = 0.0;
                render_cost = 0.0;
                present_cost = 0.0;
            }
            let queue_error = st.input_failure.clone();
            (quit, hold_now, cursor_redraw, queue_error)
        };

        if quit {
            break;
        }
        if !queue_error.is_empty() {
            unsafe { stopped(1, &queue_error) };
            break;
        }

        let service_start = now();
        if unsafe { run_user_message(env) } {
            injected = [0, 2, 0];
            injections = 3;
        }

        // At most one bounded batch, including commits while HOLD_TEXT is set.
        for _ in 0..HOST_COMMANDS {
            let mut command = host_command_t::default();
            let available = {
                let mut st = lock_state();
                let (entry_token, typing) = unsafe {
                    let w = &*WORKER.get();
                    (w.entry_token, w.key_entry && w.entry_sprite != 0)
                };
                host_command_ready(
                    &mut st.commands,
                    unsafe { services::d64_key_capacity() },
                    entry_token,
                    typing,
                    &mut command,
                )
            };
            if !available {
                break;
            }
            unsafe { run_command(env, &command) };
        }

        unsafe { services::audio_poll() };

        if hold_now {
            if redraw || cursor_redraw {
                #[cfg(feature = "android-gl")]
                unsafe {
                    gl_sync_surface();
                }
                unsafe {
                    services::d64_render(0, 0, 0);
                    post_cursor_frame(
                        env,
                        services::d64_pixels(),
                        false,
                        HOST_CURSOR_HIDDEN,
                        &mut redraw,
                    );
                }
                #[cfg(feature = "android-validation")]
                unsafe {
                    validation_publish();
                }
            }
            continue;
        }

        // Perfetto/systrace spans: service, render and present (docs/android.md).
        unsafe { ndk::trace_begin(c"d64 service") };
        let t = now();
        phase += (t - last) * 60e6;
        last = t;
        if phase > BACKLOG_TICKS * 1e6 {
            dropped += (phase - BACKLOG_TICKS * 1e6) / 60e6;
            phase = BACKLOG_TICKS * 1e6;
        }
        let mut owed = (phase / 1e6) as c_uint;
        if owed > MAX_STEPS {
            owed = MAX_STEPS;
        }
        phase -= (owed as f64) * 1e6;

        let mut clicked = false;
        let mut status: c_int = 0;

        for _ in 0..owed {
            if status != 0 {
                break;
            }
            let mut pad_pressed: c_uint = 0;
            let mut mouse_pressed: c_uint = 0;
            let (sample, pointer, next_using_pad) = {
                let mut st = lock_state();
                if st.holds != 0 {
                    break;
                }
                let mut sample = st.pad;
                sample.buttons = host_pad_sample(&mut st.pad, &mut pad_pressed);
                let pointer = host_pointer_sample(&mut st.mouse, &mut mouse_pressed);
                let next_using_pad = st.input_from_pad && sample.connected;
                (sample, pointer, next_using_pad)
            };

            unsafe {
                services::d64_pad(
                    if sample.connected { 1 } else { 0 },
                    sample.buttons,
                    sample.stick_x,
                    sample.stick_y,
                );
                let worker = &mut *WORKER.get();
                if next_using_pad && !worker.using_pads {
                    services::d64_pointer_warp(pointer.x, pointer.y);
                }
                worker.using_pads = next_using_pad;
            }

            let using_pads = unsafe { (*WORKER.get()).using_pads };
            let mouse_press = (mouse_pressed & 1) != 0;
            clicked |= if using_pads {
                (pad_pressed & 1) != 0
            } else {
                mouse_press
            };
            let buttons = pointer.buttons;
            let mut mx = pointer.x;
            let mut my = pointer.y;

            if injections != 0 {
                status = unsafe { services::d64_step(mx, my, injected[0] as c_int) };
                injected[0] = injected[1];
                injected[1] = injected[2];
                injected[2] = 0;
                injections -= 1;
            } else if using_pads {
                status = unsafe { services::d64_step_pad() };
                {
                    let mut st = lock_state();
                    mx = unsafe { services::d64_pointer_x() };
                    my = unsafe { services::d64_pointer_y() };
                    st.mouse.current.x = mx;
                    st.mouse.current.y = my;
                    st.mouse.current.inside = true;
                }
                if status == 3 {
                    status = 0;
                    unsafe { open_entry(mx, my) };
                    break;
                }
            } else {
                // A press on an editable field opens text entry instead.
                if mouse_press && unsafe { open_entry(mx, my) } {
                    break;
                }
                status = unsafe { services::d64_step(mx, my, buttons as c_int) };
            }
            steps += 1;

            // Older adapters identify an authored print document by index. The UI
            // prints that document; only its eventual completion dismisses the page.
            let request = unsafe { services::d64_print_request() };
            if request != 0 && request != printed && injections == 0 {
                printed = request;
                lock_state().legacy_print = true;
                user_hold(request, 4);
                #[cfg(feature = "android-validation")]
                unsafe {
                    validation_publish();
                }
                let args = [jval_i(request as jint)];
                unsafe {
                    jni_call_void(
                        env,
                        ACTIVITY.load(Ordering::Acquire),
                        ON_PRINT.load(Ordering::Acquire),
                        &args,
                    );
                }
            } else if request == 0 {
                printed = 0;
            }
            if unsafe { publish_user(env) } {
                break;
            }
        }

        if status == 0 {
            let err = unsafe { services::d64_error() };
            if !err.is_null() && unsafe { *err } != 0 {
                status = 1;
            }
        }
        let mut audio_failure = [0 as c_char; 512];
        let mut has_audio_failure = false;
        if status == 0
            && unsafe { services::audio_error(audio_failure.as_mut_ptr(), audio_failure.len()) }
        {
            status = 1;
            has_audio_failure = true;
        }
        let mut video_failure: Option<String> = None;
        if status == 0 {
            let verr = unsafe { services::video_error() };
            if !verr.is_null() && unsafe { *verr } != 0 {
                status = 1;
                video_failure = Some(unsafe { CStr::from_ptr(verr).to_string_lossy().into_owned() });
            }
        }
        if status != 0 {
            unsafe { ndk::trace_end() };
            let message = if status == 2 {
                String::new()
            } else if let Some(vf) = video_failure {
                vf
            } else if has_audio_failure {
                unsafe {
                    CStr::from_ptr(audio_failure.as_ptr())
                        .to_string_lossy()
                        .into_owned()
                }
            } else {
                let err = unsafe { services::d64_error() };
                if err.is_null() {
                    String::new()
                } else {
                    unsafe { CStr::from_ptr(err).to_string_lossy().into_owned() }
                }
            };
            unsafe { stopped(status, &message) };
            break;
        }

        let using_pads = unsafe { (*WORKER.get()).using_pads };
        let (px, py, inside, native_pointer) = {
            let st = lock_state();
            (
                st.mouse.current.x,
                st.mouse.current.y,
                st.mouse.current.inside,
                st.physical_pointer && !using_pads,
            )
        };
        unsafe {
            serve_key_field(clicked, px, py);
            ndk::trace_end();
        }
        service_cost += now() - service_start;

        let render_start = now();
        let kind = if !inside {
            HOST_CURSOR_HIDDEN
        } else if native_pointer {
            unsafe { services::d64_native_cursor() }
        } else {
            HOST_CURSOR_SOFTWARE
        };
        let show_cursor = {
            let mut st = lock_state();
            host_cursor_request(&mut st.cursor_policy, kind);
            inside && host_cursor_software(&st.cursor_policy)
        };

        unsafe { ndk::trace_begin(c"d64 render") };
        #[cfg(feature = "android-gl")]
        unsafe {
            gl_sync_surface();
        }
        let pixels = unsafe { services::d64_render(px, py, if show_cursor { 1 } else { 0 }) };
        unsafe { ndk::trace_end() };
        render_cost += now() - render_start;

        if !pixels.is_null() || redraw {
            let present_start = now();
            unsafe { ndk::trace_begin(c"d64 present") };
            if unsafe {
                post_cursor_frame(env, services::d64_pixels(), show_cursor, kind, &mut redraw)
            } {
                renders += 1;
            }
            unsafe { ndk::trace_end() };
            present_cost += now() - present_start;
        } else {
            unsafe { publish_cursor(env, kind) };
        }

        #[cfg(feature = "android-validation")]
        if now() - observed_at >= 0.1 {
            unsafe { validation_publish() };
            observed_at = now();
        }

        let t = now();
        let active_window = {
            let st = lock_state();
            st.holds == 0 && !st.reset_clock
        };
        if active_window && t - window_start >= 1.0 {
            let seconds = t - window_start;
            let movie_ptr = unsafe { services::d64_movie() };
            let movie = if movie_ptr.is_null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(movie_ptr).to_string_lossy().into_owned() }
            };
            let frame = unsafe { services::d64_frame() };
            let image_mb = unsafe { services::d64_image_bytes() } >> 20;
            let alerts = unsafe { services::d64_script_errors() };
            let pad_suffix = if using_pads { " · pad" } else { "" };
            let line = format!(
                "{movie} frame {frame} · {:.0} ticks/s · {:.0} redraws/s · images {image_mb} MB · \
                 dropped {dropped:.1} s · alerts {alerts}{pad_suffix}",
                steps as f64 / seconds,
                renders as f64 / seconds,
            );
            lock_state().diagnostics = line;
            window_sequence = window_sequence.wrapping_add(1);
            ndk::log_info(&format!(
                "DIRECTOR64 ANDROID_PACING sequence={window_sequence} movie={movie} frame={frame} \
                 window_us={} ticks={steps} renders={renders} service_us={} render_us={} \
                 present_us={} dropped_us={} alerts={alerts}",
                (seconds * 1e6) as u64,
                (service_cost * 1e6) as u64,
                (render_cost * 1e6) as u64,
                (present_cost * 1e6) as u64,
                (dropped * 1e6) as u64,
            ));
            steps = 0;
            renders = 0;
            service_cost = 0.0;
            render_cost = 0.0;
            present_cost = 0.0;
            window_start = t;
        }

        // Until the next tick is owed (absolute CLOCK_MONOTONIC avoids wakeup drift).
        let wait = (1e6 - phase) / 60e6 - (now() - last);
        if wait > 0.0 {
            unsafe {
                let mut wake: libc::timespec = zeroed();
                libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut wake);
                let add_ns = (wait * 1e9) as i64;
                wake.tv_sec += (add_ns / 1_000_000_000) as libc::time_t;
                wake.tv_nsec += (add_ns % 1_000_000_000) as libc::c_long;
                if wake.tv_nsec >= 1_000_000_000 {
                    wake.tv_sec += 1;
                    wake.tv_nsec -= 1_000_000_000;
                }
                libc::clock_nanosleep(
                    libc::CLOCK_MONOTONIC,
                    libc::TIMER_ABSTIME,
                    &wake,
                    ptr::null_mut(),
                );
            }
        }
    }
}

// ============================================================================
// Queue helpers called from JNI entry points
// ============================================================================

fn enqueue(command: host_command_t) -> bool {
    let mut st = lock_state();
    let ok = host_command_push(&mut st.commands, command);
    if !ok {
        st.input_failure = format!("Keyboard/text command queue overflow ({HOST_COMMANDS} commands)");
    }
    CHANGED.notify_one();
    ok
}

fn enqueue_user(message: UserMessage) -> bool {
    let mut st = lock_state();
    let accepted = !st.quitting
        && message.id != 0
        && message.id == st.user_id
        && message.kind == st.user_kind
        && st.user_message.action == 0;
    if accepted {
        st.user_message = message;
        CHANGED.notify_all();
    }
    accepted
}

// ============================================================================
// Exported JNI entry points (matching Native.java + JNI_OnLoad)
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn JNI_OnLoad(machine: *mut JavaVM, _reserved: *mut c_void) -> jint {
    JVM.store(machine, Ordering::Release);
    JNI_VERSION_1_6
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_start(
    env: *mut JNIEnv,
    _cls: jclass,
    owner: jobject,
    assets: jobject,
    save: jstring,
    level: jfloat,
) {
    let mut thread_slot = GAME_THREAD.lock().unwrap_or_else(|e| e.into_inner());
    if thread_slot.is_some() {
        return;
    }

    let global_owner = unsafe {
        if let Some(f) = (**env).NewGlobalRef {
            f(env, owner)
        } else {
            ptr::null_mut()
        }
    };
    ACTIVITY.store(global_owner, Ordering::Release);

    let cls_type = unsafe {
        if let Some(f) = (**env).GetObjectClass {
            f(env, owner)
        } else {
            ptr::null_mut()
        }
    };
    unsafe {
        ON_TEXT.store(
            get_method_id(env, cls_type, c"rasterize", c"([BIIIIIIII)[B"),
            Ordering::Release,
        );
        ON_LAYOUT.store(
            get_method_id(env, cls_type, c"layout", c"([BIIIIIIII)[S"),
            Ordering::Release,
        );
        ON_TEXT_RICH.store(
            get_method_id(env, cls_type, c"rasterizeRich", c"([BII[I)[B"),
            Ordering::Release,
        );
        ON_LAYOUT_RICH.store(
            get_method_id(env, cls_type, c"layoutRich", c"([BII[I)[S"),
            Ordering::Release,
        );
        ON_ENTRY.store(
            get_method_id(env, cls_type, c"openTextEntry", c"(I[BIIIIZ)V"),
            Ordering::Release,
        );
        ON_ENTRY_CLOSED.store(
            get_method_id(env, cls_type, c"closeTextEntry", c"(I)V"),
            Ordering::Release,
        );
        ON_COMMITTED.store(
            get_method_id(env, cls_type, c"textCommitted", c"(IZ)V"),
            Ordering::Release,
        );
        ON_STOPPED.store(
            get_method_id(env, cls_type, c"gameStopped", c"(I[B)V"),
            Ordering::Release,
        );
        ON_PRINT.store(
            get_method_id(env, cls_type, c"printRequested", c"(I)V"),
            Ordering::Release,
        );
        ON_POINTER.store(
            get_method_id(env, cls_type, c"pointerChanged", c"(II)V"),
            Ordering::Release,
        );
        ON_SAVED.store(
            get_method_id(env, cls_type, c"saveCommitted", c"(Z)V"),
            Ordering::Release,
        );
        ON_USER.store(
            get_method_id(env, cls_type, c"userRequested", c"(II[B[B[B[B)V"),
            Ordering::Release,
        );
        ON_USER_REPLY.store(
            get_method_id(env, cls_type, c"fileReplyResult", c"(IIZ)V"),
            Ordering::Release,
        );
    }

    // The game's packs ship as the APK's assets.
    let global_assets = unsafe {
        if let Some(f) = (**env).NewGlobalRef {
            f(env, assets)
        } else {
            ptr::null_mut()
        }
    };
    ASSET_MANAGER.store(global_assets, Ordering::Release);
    unsafe {
        services::packs_use(ndk::asset_manager_from_java(env, global_assets));
    }

    let save_path = unsafe { copy_jstring(env, save) };
    VOLUME_BITS.store(level.to_bits(), Ordering::SeqCst);

    unsafe {
        let worker = &mut *WORKER.get();
        worker.using_pads = false;
        worker.key_entry = false;
        worker.was_taking = false;
        worker.entry_sprite = 0;
    }

    let half_w = unsafe { stage_w() } / 2;
    let half_h = unsafe { stage_h() } / 2;
    {
        let mut st = lock_state();
        st.save_path = save_path;
        host_cursor_init(&mut st.cursor_policy);
        st.cursor_dirty = true;
        st.physical_pointer = false;
        st.input_from_pad = false;
        st.cursor_drawn = false;
        st.mouse = host_pointer_t::default();
        st.mouse.current.x = half_w;
        st.mouse.current.y = half_h;
        st.diagnostics.clear();
        st.input_failure.clear();
        #[cfg(feature = "android-validation")]
        {
            st.validation_snapshot = None;
        }
        st.commands = host_commands_t::default();
        st.user_message.clear();
        st.user_id = 0;
        st.user_kind = 0;
        st.legacy_print = false;
        st.holds = HOLD_PAUSED | HOLD_SURFACE;
        st.quitting = false;
    }

    match std::thread::Builder::new()
        .name("d64-game".to_string())
        .spawn(game_thread_main)
    {
        Ok(handle) => *thread_slot = Some(handle),
        Err(_) => unsafe { stopped(1, "Could not start the game worker") },
    }
    unsafe { jni_delete_local_ref(env, cls_type) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_stop(env: *mut JNIEnv, _cls: jclass) {
    let act = ACTIVITY.load(Ordering::Acquire);
    if act.is_null() {
        return;
    }
    {
        let mut st = lock_state();
        st.quitting = true;
        CHANGED.notify_all();
    }
    let handle = GAME_THREAD
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    if let Some(h) = handle {
        let _ = h.join();
    }
    let half_w = unsafe { stage_w() } / 2;
    let half_h = unsafe { stage_h() } / 2;
    {
        let mut st = lock_state();
        if !st.window.is_null() {
            unsafe { ndk::window_release(st.window) };
        }
        st.window = ptr::null_mut();
        st.fresh_surface = false;
        st.holds = HOLD_PAUSED | HOLD_SURFACE;
        st.user_message.clear();
        st.user_id = 0;
        st.user_kind = 0;
        st.legacy_print = false;
        st.pad = host_pad_t::default();
        host_cursor_init(&mut st.cursor_policy);
        st.physical_pointer = false;
        st.input_from_pad = false;
        st.cursor_drawn = false;
        st.cursor_dirty = true;
        st.mouse = host_pointer_t::default();
        st.mouse.current.x = half_w;
        st.mouse.current.y = half_h;
    }
    let act = ACTIVITY.swap(ptr::null_mut(), Ordering::AcqRel);
    let am = ASSET_MANAGER.swap(ptr::null_mut(), Ordering::AcqRel);
    unsafe {
        if !env.is_null() {
            if let Some(del) = (**env).DeleteGlobalRef {
                if !act.is_null() {
                    del(env, act);
                }
                if !am.is_null() {
                    del(env, am);
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_surface(
    env: *mut JNIEnv,
    _cls: jclass,
    surface: jobject,
) {
    let replacement = if !surface.is_null() {
        unsafe { ndk::window_from_surface(env, surface) }
    } else {
        ptr::null_mut()
    };
    let previous = {
        let mut st = lock_state();
        let previous = st.window;
        st.window = replacement;
        st.cursor_policy.sequence = st.cursor_policy.sequence.wrapping_add(1);
        st.cursor_policy.acknowledged_sequence = st.cursor_policy.sequence;
        st.cursor_policy.requested = HOST_CURSOR_HIDDEN;
        st.cursor_policy.acknowledged = HOST_CURSOR_HIDDEN;
        st.cursor_policy.changed = true;
        st.cursor_dirty = true;
        st.surface_generation = st.surface_generation.wrapping_add(1);
        st.fresh_surface = !st.window.is_null();
        if !st.window.is_null() {
            st.holds &= !HOLD_SURFACE;
        } else {
            st.holds |= HOLD_SURFACE;
        }
        unsafe { services::audio_suspend(st.holds != 0) };
        st.reset_clock = true;
        let SharedState { pad, mouse, .. } = &mut *st;
        host_input_resume(pad, mouse);
        CHANGED.notify_all();
        previous
    };
    if !previous.is_null() {
        unsafe { ndk::window_release(previous) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_hold(
    _env: *mut JNIEnv,
    _cls: jclass,
    reason: jint,
    on: jboolean,
) {
    let mut st = lock_state();
    let previous = st.holds;
    if on != 0 {
        st.holds |= reason as c_uint;
    } else {
        st.holds &= !(reason as c_uint);
    }
    if st.holds != previous {
        st.cursor_dirty = true;
        unsafe { services::audio_suspend(st.holds != 0) };
        st.reset_clock = true;
        let SharedState { pad, mouse, .. } = &mut *st;
        host_input_resume(pad, mouse);
    }
    CHANGED.notify_all();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_pad(
    _env: *mut JNIEnv,
    _cls: jclass,
    connected: jboolean,
    buttons: jint,
    stick_x: jint,
    stick_y: jint,
) {
    let connected = connected != 0;
    let buttons_u = buttons as c_uint;
    let mut st = lock_state();
    let active = connected
        && st.holds == 0
        && ((buttons_u & !st.pad.buttons) != 0
            || ((stick_x != st.pad.stick_x || stick_y != st.pad.stick_y)
                && (stick_x.wrapping_abs() > 8 || stick_y.wrapping_abs() > 8)));
    if active {
        st.input_from_pad = true;
    }
    let held = st.holds != 0;
    if !host_pad_update(&mut st.pad, connected, buttons_u, stick_x, stick_y, held) {
        st.input_failure = format!("Controller input queue overflow ({HOST_EDGES} transitions)");
    }
    CHANGED.notify_one();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_pointerCurrent(
    _env: *mut JNIEnv,
    _cls: jclass,
    sequence: jint,
    kind: jint,
) -> jboolean {
    let st = lock_state();
    let valid = (sequence as c_uint) == st.cursor_policy.sequence
        && kind == st.cursor_policy.requested
        && !st.window.is_null()
        && st.displayed_generation == st.surface_generation;
    if valid { JNI_TRUE } else { JNI_FALSE }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_pointerReady(
    _env: *mut JNIEnv,
    _cls: jclass,
    sequence: jint,
    kind: jint,
) {
    let mut st = lock_state();
    if !st.window.is_null()
        && st.displayed_generation == st.surface_generation
        && host_cursor_ready(&mut st.cursor_policy, sequence as c_uint, kind)
    {
        st.cursor_dirty = true;
    }
    CHANGED.notify_one();
}

/// The mouse in 640x480 units (GameActivity), mapped to stage pixels;
/// `buttons` are input.h bits (left A, right B).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_mouse(
    _env: *mut JNIEnv,
    _cls: jclass,
    x: jint,
    y: jint,
    buttons: jint,
    inside: jboolean,
    physical: jboolean,
) {
    let inside = inside != 0;
    let physical = physical != 0;
    let width = unsafe { stage_w() };
    let height = unsafe { stage_h() };
    let x = x * width / 640;
    let y = y * height / 480;
    let clamped_x = if x < 0 {
        0
    } else if x >= width {
        width - 1
    } else {
        x
    };
    let clamped_y = if y < 0 {
        0
    } else if y >= height {
        height - 1
    } else {
        y
    };
    let buttons_u = buttons as c_uint;
    let sample = host_pointer_sample_t {
        x: clamped_x,
        y: clamped_y,
        buttons: buttons_u,
        inside,
    };

    let mut st = lock_state();
    let activity = inside
        && (sample.x != st.mouse.current.x
            || sample.y != st.mouse.current.y
            || (buttons_u & !st.mouse.current.buttons) != 0
            || !st.mouse.current.inside);
    st.physical_pointer = physical;
    if activity && st.holds == 0 {
        if st.input_from_pad {
            st.pad.masked = st.pad.buttons;
            st.pad.count = 0;
            st.pad.head = 0;
        }
        st.input_from_pad = false;
    }
    let held = st.holds != 0;
    if !host_pointer_update(&mut st.mouse, sample, held) {
        st.input_failure = format!("Pointer input queue overflow ({HOST_EDGES} transitions)");
    }
    CHANGED.notify_one();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_key(
    _env: *mut JNIEnv,
    _cls: jclass,
    code: jint,
    character: jint,
    down: jboolean,
) {
    enqueue(host_command_t {
        kind: host_command_kind_t::HOST_KEY,
        code: code as c_uint,
        character: character as c_uint,
        down: down != 0,
        text: [0; 64],
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_cancelText(
    _env: *mut JNIEnv,
    _cls: jclass,
    token: jint,
) {
    enqueue(host_command_t {
        kind: host_command_kind_t::HOST_CANCEL,
        code: token as c_uint,
        character: 0,
        down: false,
        text: [0; 64],
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_commitText(
    env: *mut JNIEnv,
    _cls: jclass,
    token: jint,
    text: jbyteArray,
) -> jboolean {
    let mut command = host_command_t {
        kind: host_command_kind_t::HOST_COMMIT,
        code: token as c_uint,
        character: 0,
        down: false,
        text: [0; 64],
    };
    let length = unsafe { jni_get_array_length(env, text) };
    if length < 0 || length as usize >= command.text.len() {
        return JNI_FALSE;
    }
    unsafe {
        jni_get_byte_array_region(env, text, 0, length, command.text.as_mut_ptr().cast());
    }
    command.text[length as usize] = 0;
    if enqueue(command) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_typeKey(
    _env: *mut JNIEnv,
    _cls: jclass,
    token: jint,
    character: jint,
) {
    enqueue(host_command_t {
        kind: host_command_kind_t::HOST_TYPE,
        code: token as c_uint,
        character: character as c_uint,
        down: false,
        text: [0; 64],
    });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_volume(
    _env: *mut JNIEnv,
    _cls: jclass,
    level: jfloat,
) {
    VOLUME_BITS.store(level.to_bits(), Ordering::SeqCst);
    unsafe { services::audio_volume(level) };
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_fileReply(
    env: *mut JNIEnv,
    _cls: jclass,
    id: jint,
    kind: jint,
    name: jbyteArray,
    raw: jbyteArray,
    rgba: jbyteArray,
    width: jint,
    height: jint,
) -> jboolean {
    if name.is_null()
        || (kind != 1 && kind != 2)
        || width < 0
        || height < 0
        || width > 4096
        || height > 4096
        || ((width == 0) != (height == 0))
    {
        return JNI_FALSE;
    }
    let name_size = unsafe { jni_get_array_length(env, name) };
    let raw_size = if !raw.is_null() {
        unsafe { jni_get_array_length(env, raw) }
    } else {
        0
    };
    let rgba_size = if !rgba.is_null() {
        unsafe { jni_get_array_length(env, rgba) }
    } else {
        0
    };
    let pixel_bytes = (width as u64) * (height as u64) * 4u64;
    if name_size <= 0
        || name_size >= 128
        || raw_size < 0
        || (raw_size as c_uint) > USER_RAW_LIMIT
        || pixel_bytes > USER_RGBA_LIMIT as u64
        || rgba_size < 0
        || (rgba_size as u64) != pixel_bytes
    {
        return JNI_FALSE;
    }

    let mut message = UserMessage {
        action: USER_REPLY,
        id: id as c_uint,
        kind: kind as c_uint,
        size: raw_size as c_uint,
        width: width as c_uint,
        height: height as c_uint,
        success: false,
        name: [0; 128],
        data: Vec::new(),
        pixels: Vec::new(),
    };
    unsafe {
        jni_get_byte_array_region(env, name, 0, name_size, message.name.as_mut_ptr().cast());
    }
    for &b in &message.name[..name_size as usize] {
        if b < 32 || b == 127 || b == b':' || b == b'/' || b == b'\\' {
            return JNI_FALSE;
        }
    }

    if raw_size > 0 {
        let mut buf = Vec::new();
        if buf.try_reserve_exact(raw_size as usize).is_err() {
            return JNI_FALSE;
        }
        buf.resize(raw_size as usize, 0);
        unsafe {
            jni_get_byte_array_region(env, raw, 0, raw_size, buf.as_mut_ptr().cast());
        }
        message.data = buf;
    }
    if pixel_bytes > 0 {
        let pixel_count = (pixel_bytes / 4) as usize;
        let mut pixels = Vec::new();
        if pixels.try_reserve_exact(pixel_count).is_err() {
            return JNI_FALSE;
        }
        pixels.resize(pixel_count, 0u32);
        unsafe {
            jni_get_byte_array_region(env, rgba, 0, rgba_size, pixels.as_mut_ptr().cast());
        }
        message.pixels = pixels;
    }

    let had_exc = unsafe { jni_exception_check(env) };
    let accepted = !had_exc && enqueue_user(message);
    if had_exc {
        unsafe { jni_exception_clear(env) };
    }
    if accepted { JNI_TRUE } else { JNI_FALSE }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_fileCancel(
    _env: *mut JNIEnv,
    _cls: jclass,
    id: jint,
    kind: jint,
) -> jboolean {
    if kind != 1 && kind != 2 {
        return JNI_FALSE;
    }
    let message = UserMessage {
        action: USER_CANCEL,
        id: id as c_uint,
        kind: kind as c_uint,
        ..UserMessage::default()
    };
    if enqueue_user(message) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_fileComplete(
    _env: *mut JNIEnv,
    _cls: jclass,
    id: jint,
    kind: jint,
    success: jboolean,
) -> jboolean {
    if kind != 3 && kind != 4 {
        return JNI_FALSE;
    }
    let message = UserMessage {
        action: USER_COMPLETE,
        id: id as c_uint,
        kind: kind as c_uint,
        success: success != 0,
        ..UserMessage::default()
    };
    if enqueue_user(message) {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_diagnostics(
    env: *mut JNIEnv,
    _cls: jclass,
) -> jstring {
    let copy = lock_state().diagnostics.clone();
    let cstr = CString::new(copy.replace('\0', " ")).unwrap_or_default();
    unsafe { jni_new_string_utf(env, cstr.as_ptr()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_validationState(
    env: *mut JNIEnv,
    _cls: jclass,
) -> jstring {
    #[cfg(feature = "android-validation")]
    {
        let st = lock_state();
        match &st.validation_snapshot {
            Some(cstr) => unsafe { jni_new_string_utf(env, cstr.as_ptr()) },
            None => ptr::null_mut(),
        }
    }
    #[cfg(not(feature = "android-validation"))]
    {
        let _ = env;
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_validationAudio(
    env: *mut JNIEnv,
    _cls: jclass,
) -> jstring {
    #[cfg(feature = "android-validation")]
    {
        let mut snapshot = [0 as c_char; 512];
        unsafe {
            services::audio_validation_report(snapshot.as_mut_ptr(), snapshot.len());
            jni_new_string_utf(env, snapshot.as_ptr())
        }
    }
    #[cfg(not(feature = "android-validation"))]
    {
        let _ = env;
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_org_director64_tv_Native_validationVideo(
    env: *mut JNIEnv,
    _cls: jclass,
) -> jstring {
    #[cfg(feature = "android-validation")]
    {
        let mut snapshot = [0 as c_char; 256];
        unsafe {
            services::video_validation_report(snapshot.as_mut_ptr(), snapshot.len());
            jni_new_string_utf(env, snapshot.as_ptr())
        }
    }
    #[cfg(not(feature = "android-validation"))]
    {
        let _ = env;
        ptr::null_mut()
    }
}

// ============================================================================
// Unit & contract tests (porting test_android_input.c,
// test_android_cursor_policy.c, and test_android_main.c)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use director64_runtime::c_abi::{WC_HEIGHT, WC_WIDTH};
    use jni_sys::JNINativeInterface_;
    use std::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize};
    use std::thread;

    // ------------------------------------------------------------------------
    // tests/native/test_android_input.c
    // ------------------------------------------------------------------------
    #[test]
    fn test_android_input_contract() {
        let mut pad = host_pad_t::default();
        let mut pressed: c_uint = 0;
        assert!(host_pad_update(&mut pad, true, 1, 0, 0, false));
        assert!(host_pad_update(&mut pad, true, 0, 0, 0, false));
        assert_eq!(host_pad_sample(&mut pad, &mut pressed), 1);
        assert_eq!(pressed, 1);
        assert_eq!(host_pad_sample(&mut pad, &mut pressed), 0);
        assert_eq!(pressed, 0);

        // Distinct clicks survive a blocked renderer, in order, including a held chord.
        let values = [1u32, 3, 2, 0, 1, 0];
        for &v in &values {
            assert!(host_pad_update(&mut pad, true, v, 0, 0, false));
        }
        for &v in &values {
            assert_eq!(host_pad_sample(&mut pad, &mut pressed), v);
        }

        let mut pointer = host_pointer_t::default();
        assert!(host_pointer_update(
            &mut pointer,
            host_pointer_sample_t {
                x: 10,
                y: 20,
                buttons: 1,
                inside: true,
            },
            false,
        ));
        assert!(host_pointer_update(
            &mut pointer,
            host_pointer_sample_t {
                x: 40,
                y: 50,
                buttons: 0,
                inside: true,
            },
            false,
        ));
        let sample = host_pointer_sample(&mut pointer, &mut pressed);
        assert_eq!(sample.x, 10);
        assert_eq!(sample.y, 20);
        assert_eq!(sample.buttons, 1);
        assert_eq!(pressed, 1);
        let sample = host_pointer_sample(&mut pointer, &mut pressed);
        assert_eq!(sample.x, 40);
        assert_eq!(sample.buttons, 0);

        // Held input belongs to the menu until its physical release; later presses work.
        assert!(host_pad_update(&mut pad, true, 1, 0, 0, true));
        assert!(host_pointer_update(
            &mut pointer,
            host_pointer_sample_t {
                x: 40,
                y: 50,
                buttons: 1,
                inside: true,
            },
            true,
        ));
        host_input_resume(&mut pad, &mut pointer);
        assert_eq!(host_pad_sample(&mut pad, &mut pressed), 0);
        assert_eq!(host_pointer_sample(&mut pointer, &mut pressed).buttons, 0);
        assert!(host_pad_update(&mut pad, true, 0, 0, 0, false));
        assert!(host_pad_update(&mut pad, true, 1, 0, 0, false));
        assert_eq!(host_pad_sample(&mut pad, &mut pressed), 0);
        assert_eq!(host_pad_sample(&mut pad, &mut pressed), 1);
        assert_eq!(pressed, 1);

        // Disconnect clears queued input. Queue limits are explicit, never overwrite.
        assert!(host_pad_update(&mut pad, false, 0, 0, 0, false));
        assert_eq!(host_pad_sample(&mut pad, &mut pressed), 0);
        assert!(!pad.connected);
        for i in 0..HOST_EDGES {
            assert!(host_pad_update(
                &mut pad,
                true,
                ((i + 1) & 1) as c_uint,
                0,
                0,
                false,
            ));
        }
        assert!(!host_pad_update(&mut pad, true, 1, 0, 0, false));

        let mut commands = host_commands_t::default();
        for i in 0..HOST_COMMANDS {
            assert!(host_command_push(
                &mut commands,
                host_command_t {
                    kind: host_command_kind_t::HOST_KEY,
                    code: i as c_uint,
                    ..host_command_t::default()
                },
            ));
        }
        assert!(!host_command_push(&mut commands, host_command_t::default()));
        for i in 0..HOST_COMMANDS {
            let mut c = host_command_t::default();
            assert!(host_command_pop(&mut commands, &mut c));
            assert_eq!(c.code, i as c_uint);
        }
    }

    #[test]
    fn test_host_command_ready_ordering() {
        let mut q = host_commands_t::default();
        // Push a HOST_TYPE needing 2 slots, a HOST_CANCEL for same token, and a HOST_COMMIT.
        assert!(host_command_push(
            &mut q,
            host_command_t {
                kind: host_command_kind_t::HOST_TYPE,
                code: 7,
                character: b'A' as c_uint,
                ..host_command_t::default()
            },
        ));
        assert!(host_command_push(
            &mut q,
            host_command_t {
                kind: host_command_kind_t::HOST_CANCEL,
                code: 7,
                ..host_command_t::default()
            },
        ));
        assert!(host_command_push(
            &mut q,
            host_command_t {
                kind: host_command_kind_t::HOST_COMMIT,
                code: 9,
                ..host_command_t::default()
            },
        ));

        // With only 1 slot, HOST_TYPE (needs 2) is blocked, HOST_CANCEL for token 7
        // stays behind its preceding character, while editable-field HOST_COMMIT bypasses.
        let mut out = host_command_t::default();
        assert!(host_command_ready(&mut q, 1, 7, true, &mut out));
        assert_eq!(out.kind, host_command_kind_t::HOST_COMMIT);
        assert_eq!(out.code, 9);

        // Now nothing is ready with 1 slot.
        assert!(!host_command_ready(&mut q, 1, 7, true, &mut out));

        // With 2 slots, HOST_TYPE pops first, then HOST_CANCEL.
        assert!(host_command_ready(&mut q, 2, 7, true, &mut out));
        assert_eq!(out.kind, host_command_kind_t::HOST_TYPE);
        assert!(host_command_ready(&mut q, 2, 7, true, &mut out));
        assert_eq!(out.kind, host_command_kind_t::HOST_CANCEL);
        assert_eq!(q.count, 0);
    }

    // ------------------------------------------------------------------------
    // tests/native/test_android_cursor_policy.c
    // ------------------------------------------------------------------------
    #[test]
    fn test_android_cursor_policy_contract() {
        let mut cursor = host_cursor_t::default();
        host_cursor_init(&mut cursor);
        assert!(host_cursor_software(&cursor));
        host_cursor_request(&mut cursor, 0);
        let pending = cursor.sequence;
        host_cursor_request(&mut cursor, HOST_CURSOR_SOFTWARE);
        assert!(!host_cursor_software(&cursor));
        assert!(!host_cursor_ready(&mut cursor, pending, 0));
        let seq = cursor.sequence;
        assert!(host_cursor_ready(&mut cursor, seq, HOST_CURSOR_SOFTWARE));
        assert!(host_cursor_software(&cursor));

        // Native cursor cannot be enabled until the worker has removed canvas pixels.
        host_cursor_request(&mut cursor, 0);
        assert!(!host_cursor_software(&cursor) && cursor.changed);
        let arrow = cursor.sequence;
        assert!(host_cursor_ready(&mut cursor, arrow, 0));
        host_cursor_request(&mut cursor, 1);
        assert!(!host_cursor_ready(&mut cursor, arrow, 0));
        let seq = cursor.sequence;
        assert!(host_cursor_ready(&mut cursor, seq, 1));

        // Authored cursor fallback waits until the UI has hidden its native icon.
        host_cursor_request(&mut cursor, HOST_CURSOR_SOFTWARE);
        assert!(!host_cursor_software(&cursor));
        let seq = cursor.sequence;
        assert!(!host_cursor_ready(&mut cursor, seq, 0));
        assert!(host_cursor_ready(&mut cursor, seq, HOST_CURSOR_SOFTWARE));
        assert!(host_cursor_software(&cursor));

        // Entering a modal hides both stage cursor representations without game ticks.
        host_cursor_request(&mut cursor, HOST_CURSOR_HIDDEN);
        assert!(!host_cursor_software(&cursor));
        let seq = cursor.sequence;
        assert!(host_cursor_ready(&mut cursor, seq, HOST_CURSOR_HIDDEN));
        host_cursor_request(&mut cursor, HOST_CURSOR_SOFTWARE);
        assert!(!host_cursor_software(&cursor));
        let seq = cursor.sequence;
        assert!(host_cursor_ready(&mut cursor, seq, HOST_CURSOR_SOFTWARE));
        assert!(host_cursor_software(&cursor));
    }

    // ------------------------------------------------------------------------
    // tests/native/test_android_main.c
    // ------------------------------------------------------------------------
    static MAIN_TEST_SERIAL: Mutex<()> = Mutex::new(());

    struct Gate {
        entered: bool,
        proceed: bool,
    }
    static TEST_GATE: Mutex<Gate> = Mutex::new(Gate {
        entered: false,
        proceed: false,
    });
    static TEST_GATE_CV: Condvar = Condvar::new();

    static ENGINE_OWNER: Mutex<Option<thread::ThreadId>> = Mutex::new(None);
    static KEYS: AtomicU32 = AtomicU32::new(0);
    static EDITS: AtomicU32 = AtomicU32::new(0);
    static COMMITTED: AtomicU32 = AtomicU32::new(0);
    static TEST_USER_ID: AtomicU32 = AtomicU32::new(0);
    static TEST_USER_KIND: AtomicU32 = AtomicU32::new(0);
    static FILE_REPLIES: AtomicU32 = AtomicU32::new(0);
    static FILE_COMPLETIONS: AtomicU32 = AtomicU32::new(0);
    static FILE_CANCELS: AtomicU32 = AtomicU32::new(0);
    static CURSOR_CALLBACKS: AtomicU32 = AtomicU32::new(0);
    static CURSOR_CALLBACK_KIND: AtomicI32 = AtomicI32::new(0);
    static DIAGNOSTIC_COPY: Mutex<String> = Mutex::new(String::new());

    struct FakeWindow {
        refs: AtomicU32,
    }
    static FAKE_WINDOW: FakeWindow = FakeWindow {
        refs: AtomicU32::new(1),
    };

    static PRESENT_BLOCKS: AtomicBool = AtomicBool::new(true);
    static REPLACE_DURING_POST: AtomicBool = AtomicBool::new(false);
    static GEOMETRY_FAILURES: AtomicU32 = AtomicU32::new(0);
    static LOCK_FAILURES: AtomicU32 = AtomicU32::new(0);
    static POST_FAILURES: AtomicU32 = AtomicU32::new(0);
    static GEOMETRY_CALLS: AtomicU32 = AtomicU32::new(0);
    static POST_CALLS: AtomicU32 = AtomicU32::new(0);
    static OUTPUT_PIXELS: SyncCell<[u32; (WC_WIDTH * WC_HEIGHT) as usize]> =
        SyncCell::new([0u32; (WC_WIDTH * WC_HEIGHT) as usize]);

    fn reset_gate() {
        let mut g = TEST_GATE.lock().unwrap();
        g.entered = false;
        g.proceed = false;
    }

    fn blocking_work() {
        let mut g = TEST_GATE.lock().unwrap();
        g.entered = true;
        TEST_GATE_CV.notify_one();
        while !g.proceed {
            g = TEST_GATE_CV.wait(g).unwrap();
        }
    }

    fn wait_busy() {
        let mut g = TEST_GATE.lock().unwrap();
        while !g.entered {
            g = TEST_GATE_CV.wait(g).unwrap();
        }
    }

    fn unblock() {
        let mut g = TEST_GATE.lock().unwrap();
        g.proceed = true;
        TEST_GATE_CV.notify_one();
    }

    fn assert_engine_owner() {
        assert_eq!(
            *ENGINE_OWNER.lock().unwrap(),
            Some(thread::current().id()),
            "engine called off worker thread"
        );
    }

    unsafe fn mock_d64_key(_code: c_uint, _character: c_uint, _down: c_int) {
        assert_engine_owner();
        if KEYS.fetch_add(1, Ordering::SeqCst) == 0 {
            blocking_work();
        }
    }

    unsafe fn mock_d64_type_key(_c: c_uint, _down: c_int) {
        panic!("d64_type_key must not be called in this test");
    }

    unsafe fn mock_d64_edit_text(sprite: c_uint, text: *const c_char) -> c_int {
        assert_engine_owner();
        assert_eq!(sprite, 7);
        assert_eq!(unsafe { CStr::from_ptr(text) }.to_bytes(), b"name");
        EDITS.fetch_add(1, Ordering::SeqCst);
        1
    }

    unsafe fn mock_user_id() -> c_uint {
        TEST_USER_ID.load(Ordering::SeqCst)
    }
    unsafe fn mock_user_kind() -> c_uint {
        TEST_USER_KIND.load(Ordering::SeqCst)
    }

    unsafe fn mock_user_reply(
        id: c_uint,
        name: *const c_char,
        data: *const u8,
        size: c_uint,
        pixels: *const u32,
        width: c_uint,
        height: c_uint,
    ) -> c_int {
        assert_engine_owner();
        assert_eq!(id, 91);
        assert_eq!(TEST_USER_KIND.load(Ordering::SeqCst), 1);
        assert_eq!(
            unsafe { CStr::from_ptr(name).to_bytes() },
            b"\xc3\x84uto Stra\xc3\x9fe \xe2\x82\xac.bmp"
        );
        assert_eq!(size, 3);
        let raw = unsafe { std::slice::from_raw_parts(data, 3) };
        assert_eq!(raw, &[11, 22, 33]);
        assert_eq!(width, 1);
        assert_eq!(height, 1);
        assert_eq!(unsafe { *pixels }, 0x04030201u32);
        FILE_REPLIES.fetch_add(1, Ordering::SeqCst);
        TEST_USER_KIND.store(0, Ordering::SeqCst);
        1
    }

    unsafe fn mock_user_cancel(id: c_uint) -> c_int {
        assert_engine_owner();
        assert_eq!(id, TEST_USER_ID.load(Ordering::SeqCst));
        FILE_CANCELS.fetch_add(1, Ordering::SeqCst);
        TEST_USER_KIND.store(0, Ordering::SeqCst);
        1
    }

    unsafe fn mock_user_complete(id: c_uint, success: c_int) -> c_int {
        assert_engine_owner();
        assert_eq!(id, TEST_USER_ID.load(Ordering::SeqCst));
        assert_eq!(TEST_USER_KIND.load(Ordering::SeqCst), 3);
        assert_ne!(success, 0);
        FILE_COMPLETIONS.fetch_add(1, Ordering::SeqCst);
        TEST_USER_KIND.store(0, Ordering::SeqCst);
        1
    }

    unsafe fn mock_from_surface(_env: *mut JNIEnv, _surface: jobject) -> *mut ANativeWindow {
        FAKE_WINDOW.refs.fetch_add(1, Ordering::SeqCst);
        (&raw const FAKE_WINDOW) as *mut ANativeWindow
    }

    unsafe fn mock_acquire(w: *mut ANativeWindow) {
        let fw = unsafe { &*(w as *const FakeWindow) };
        fw.refs.fetch_add(1, Ordering::SeqCst);
    }

    unsafe fn mock_release(w: *mut ANativeWindow) {
        let fw = unsafe { &*(w as *const FakeWindow) };
        let prev = fw.refs.fetch_sub(1, Ordering::SeqCst);
        assert!(prev > 0, "ANativeWindow_release underflow");
    }

    unsafe fn mock_set_buffers_geometry(
        _w: *mut ANativeWindow,
        _x: i32,
        _y: i32,
        _f: i32,
    ) -> i32 {
        GEOMETRY_CALLS.fetch_add(1, Ordering::SeqCst);
        let prev = GEOMETRY_FAILURES.load(Ordering::SeqCst);
        if prev > 0 {
            GEOMETRY_FAILURES.store(prev - 1, Ordering::SeqCst);
            return -1;
        }
        0
    }

    unsafe fn mock_lock(
        _w: *mut ANativeWindow,
        b: *mut ANativeWindow_Buffer,
        _r: *mut c_void,
    ) -> i32 {
        if PRESENT_BLOCKS.load(Ordering::SeqCst) {
            blocking_work();
            return -1;
        }
        let prev = LOCK_FAILURES.load(Ordering::SeqCst);
        if prev > 0 {
            LOCK_FAILURES.store(prev - 1, Ordering::SeqCst);
            return -1;
        }
        unsafe {
            (*b).bits = OUTPUT_PIXELS.get().cast();
            (*b).width = WC_WIDTH as i32;
            (*b).height = WC_HEIGHT as i32;
            (*b).stride = WC_WIDTH as i32;
        }
        0
    }

    unsafe fn mock_unlock_and_post(_w: *mut ANativeWindow) -> i32 {
        POST_CALLS.fetch_add(1, Ordering::SeqCst);
        if REPLACE_DURING_POST.swap(false, Ordering::SeqCst) {
            lock_state().surface_generation += 1;
        }
        let prev = POST_FAILURES.load(Ordering::SeqCst);
        if prev > 0 {
            POST_FAILURES.store(prev - 1, Ordering::SeqCst);
            return -1;
        }
        0
    }

    #[repr(C)]
    struct TestArray {
        size: jsize,
        data: *const jbyte,
    }

    unsafe extern "system" fn mock_string_copy(_env: *mut JNIEnv, value: *const c_char) -> jstring {
        let s = unsafe { CStr::from_ptr(value).to_string_lossy().into_owned() };
        *DIAGNOSTIC_COPY.lock().unwrap() = s;
        ptr::null_mut()
    }

    unsafe extern "system" fn mock_call_void_a(
        _env: *mut JNIEnv,
        _obj: jobject,
        method: jmethodID,
        args: *const jvalue,
    ) {
        let on_ptr = ON_POINTER.load(Ordering::Acquire);
        if !on_ptr.is_null() && method == on_ptr {
            let kind = unsafe { (*args.add(1)).i };
            CURSOR_CALLBACK_KIND.store(kind, Ordering::SeqCst);
            CURSOR_CALLBACKS.fetch_add(1, Ordering::SeqCst);
            return;
        }
        let on_reply = ON_USER_REPLY.load(Ordering::Acquire);
        if !on_reply.is_null() && method == on_reply {
            unsafe {
                assert_eq!((*args.add(0)).i, 91);
                assert_eq!((*args.add(1)).i, 1);
                assert_ne!((*args.add(2)).z, 0);
            }
            return;
        }
        unsafe {
            assert_eq!((*args.add(0)).i, 42);
            assert_ne!((*args.add(1)).z, 0);
        }
        COMMITTED.fetch_add(1, Ordering::SeqCst);
    }

    unsafe extern "system" fn mock_array_length(_env: *mut JNIEnv, array: jarray) -> jsize {
        unsafe { (*(array as *const TestArray)).size }
    }

    unsafe extern "system" fn mock_array_region(
        _env: *mut JNIEnv,
        array: jbyteArray,
        start: jsize,
        count: jsize,
        out: *mut jbyte,
    ) {
        let input = unsafe { &*(array as *const TestArray) };
        assert!(start >= 0 && count >= 0 && start + count <= input.size);
        unsafe {
            ptr::copy_nonoverlapping(input.data.add(start as usize), out, count as usize);
        }
    }

    unsafe extern "system" fn mock_no_exception(_env: *mut JNIEnv) -> jboolean {
        JNI_FALSE
    }

    fn make_test_jni_table() -> JNINativeInterface_ {
        let mut table: JNINativeInterface_ = unsafe { zeroed() };
        table.NewStringUTF = Some(mock_string_copy);
        table.CallVoidMethodA = Some(mock_call_void_a);
        table.GetArrayLength = Some(mock_array_length);
        table.GetByteArrayRegion = Some(mock_array_region);
        table.ExceptionCheck = Some(mock_no_exception);
        table
    }

    #[test]
    fn test_android_main_contract() {
        let _serial = MAIN_TEST_SERIAL.lock().unwrap();

        // Install mocks.
        {
            let mut m = services::MOCK.lock().unwrap();
            *m = services::MockServices {
                d64_key: Some(mock_d64_key),
                d64_type_key: Some(mock_d64_type_key),
                d64_edit_text: Some(mock_d64_edit_text),
                d64_user_request_id: Some(mock_user_id),
                d64_user_request_kind: Some(mock_user_kind),
                d64_user_reply: Some(mock_user_reply),
                d64_user_cancel: Some(mock_user_cancel),
                d64_user_complete: Some(mock_user_complete),
                ..Default::default()
            };
        }
        {
            let mut n = ndk::MOCK.lock().unwrap();
            *n = ndk::MockNdk {
                from_surface: Some(mock_from_surface),
                acquire: Some(mock_acquire),
                release: Some(mock_release),
                set_buffers_geometry: Some(mock_set_buffers_geometry),
                lock: Some(mock_lock),
                unlock_and_post: Some(mock_unlock_and_post),
            };
        }

        // Reset counters & global state.
        KEYS.store(0, Ordering::SeqCst);
        EDITS.store(0, Ordering::SeqCst);
        COMMITTED.store(0, Ordering::SeqCst);
        FILE_REPLIES.store(0, Ordering::SeqCst);
        FILE_COMPLETIONS.store(0, Ordering::SeqCst);
        FILE_CANCELS.store(0, Ordering::SeqCst);
        GEOMETRY_CALLS.store(0, Ordering::SeqCst);
        POST_CALLS.store(0, Ordering::SeqCst);
        GEOMETRY_FAILURES.store(0, Ordering::SeqCst);
        LOCK_FAILURES.store(0, Ordering::SeqCst);
        POST_FAILURES.store(0, Ordering::SeqCst);
        CONFIGURED_GENERATION.store(0, Ordering::SeqCst);
        FAKE_WINDOW.refs.store(1, Ordering::SeqCst);
        *lock_state() = SharedState::new();

        let table = make_test_jni_table();
        let mut env_ptr: JNIEnv = &raw const table;
        let env: *mut JNIEnv = &raw mut env_ptr;
        let fake_win_ptr = (&raw const FAKE_WINDOW) as *mut ANativeWindow;

        // 1) cursor_post_failures()
        {
            let cpu_pixels = vec![0u32; (WC_WIDTH * WC_HEIGHT) as usize];
            PRESENT_BLOCKS.store(false, Ordering::SeqCst);
            {
                let mut st = lock_state();
                st.window = fake_win_ptr;
                st.surface_generation = 100;
            }
            ON_POINTER.store(2usize as jmethodID, Ordering::Release);

            for failure in 0..4u32 {
                {
                    let mut st = lock_state();
                    st.surface_generation += 1;
                    host_cursor_init(&mut st.cursor_policy);
                }
                CURSOR_CALLBACKS.store(0, Ordering::SeqCst);
                let mut redraw = true;
                assert!(unsafe {
                    post_cursor_frame(
                        env,
                        cpu_pixels.as_ptr(),
                        true,
                        HOST_CURSOR_SOFTWARE,
                        &mut redraw,
                    )
                });
                assert!(lock_state().cursor_drawn && !redraw);

                host_cursor_request(&mut lock_state().cursor_policy, 0);
                if failure == 0 {
                    LOCK_FAILURES.store(1, Ordering::SeqCst);
                }
                if failure == 1 {
                    POST_FAILURES.store(1, Ordering::SeqCst);
                }
                if failure == 2 {
                    lock_state().surface_generation += 1;
                    GEOMETRY_FAILURES.store(1, Ordering::SeqCst);
                }
                if failure == 3 {
                    REPLACE_DURING_POST.store(true, Ordering::SeqCst);
                }
                let before_geometry = GEOMETRY_CALLS.load(Ordering::SeqCst);
                let before_posts = POST_CALLS.load(Ordering::SeqCst);

                assert!(!unsafe {
                    post_cursor_frame(env, cpu_pixels.as_ptr(), false, 0, &mut redraw)
                });
                assert!(redraw);
                assert!(lock_state().cursor_drawn);
                assert_eq!(CURSOR_CALLBACKS.load(Ordering::SeqCst), 0);

                // A static renderer returns no new pixels: retained redraw retries its
                // previous cursor-free CPU image before enabling the native icon.
                assert!(unsafe {
                    post_cursor_frame(env, cpu_pixels.as_ptr(), false, 0, &mut redraw)
                });
                assert!(!redraw);
                assert!(!lock_state().cursor_drawn);
                assert_eq!(CURSOR_CALLBACKS.load(Ordering::SeqCst), 1);
                assert_eq!(CURSOR_CALLBACK_KIND.load(Ordering::SeqCst), 0);
                if failure == 2 {
                    assert_eq!(GEOMETRY_CALLS.load(Ordering::SeqCst), before_geometry + 2);
                }
                let expected_posts = if failure == 1 || failure == 3 { 2 } else { 1 };
                assert_eq!(
                    POST_CALLS.load(Ordering::SeqCst) - before_posts,
                    expected_posts
                );
            }

            let old = {
                let mut st = lock_state();
                host_cursor_request(&mut st.cursor_policy, 1);
                st.cursor_policy.sequence
            };
            unsafe {
                Java_org_director64_tv_Native_surface(ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
                assert_eq!(
                    Java_org_director64_tv_Native_pointerCurrent(
                        ptr::null_mut(),
                        ptr::null_mut(),
                        old as jint,
                        1
                    ),
                    JNI_FALSE
                );
                assert!(!present(cpu_pixels.as_ptr()));
            }
            lock_state().window = ptr::null_mut();
            FAKE_WINDOW.refs.store(1, Ordering::SeqCst);
            PRESENT_BLOCKS.store(true, Ordering::SeqCst);
            ON_POINTER.store(ptr::null_mut(), Ordering::Release);
        }

        // 2) Pad/mouse single-input arbitration
        {
            lock_state().holds = 0;
            unsafe {
                Java_org_director64_tv_Native_pad(ptr::null_mut(), ptr::null_mut(), JNI_TRUE, 1, 0, 0);
                assert!(lock_state().input_from_pad);
                Java_org_director64_tv_Native_mouse(
                    ptr::null_mut(),
                    ptr::null_mut(),
                    100,
                    100,
                    0,
                    JNI_TRUE,
                    JNI_TRUE,
                );
                {
                    let st = lock_state();
                    assert!(!st.input_from_pad && st.physical_pointer && st.pad.masked == 1);
                }
                Java_org_director64_tv_Native_pad(ptr::null_mut(), ptr::null_mut(), JNI_TRUE, 1, 0, 0);
                assert!(!lock_state().input_from_pad); // Still-held controller cannot steal mouse.
                Java_org_director64_tv_Native_pad(ptr::null_mut(), ptr::null_mut(), JNI_TRUE, 0, 0, 0);
                {
                    let st = lock_state();
                    assert!(!st.input_from_pad && st.pad.masked == 0);
                }
                Java_org_director64_tv_Native_pad(ptr::null_mut(), ptr::null_mut(), JNI_TRUE, 2, 0, 0);
                assert!(lock_state().input_from_pad);
                Java_org_director64_tv_Native_mouse(
                    ptr::null_mut(),
                    ptr::null_mut(),
                    101,
                    100,
                    0,
                    JNI_TRUE,
                    JNI_TRUE,
                );
                {
                    let st = lock_state();
                    assert!(!st.input_from_pad && st.pad.masked == 2);
                }
                Java_org_director64_tv_Native_pad(ptr::null_mut(), ptr::null_mut(), JNI_TRUE, 2, 80, 0);
                assert!(lock_state().input_from_pad); // Deliberate stick motion takes input.
            }
        }

        // 3) UI/engine lock isolation & command queue
        {
            {
                let mut st = lock_state();
                st.pad = host_pad_t::default();
                st.mouse = host_pointer_t::default();
                st.input_from_pad = false;
                st.physical_pointer = false;
                st.holds = HOLD_TEXT;
                st.diagnostics = "worker is busy".to_string();
            }
            unsafe {
                let w = &mut *WORKER.get();
                w.entry_sprite = 7;
                w.entry_token = 42;
                w.key_entry = false;
            }
            reset_gate();
            unsafe {
                Java_org_director64_tv_Native_key(ptr::null_mut(), ptr::null_mut(), 0, 97, JNI_TRUE);
            }
            let env_addr = env as usize;
            let worker = thread::spawn(move || {
                *ENGINE_OWNER.lock().unwrap() = Some(thread::current().id());
                let worker_env = env_addr as *mut JNIEnv;
                loop {
                    let mut c = host_command_t::default();
                    let got = host_command_pop(&mut lock_state().commands, &mut c);
                    if !got {
                        break;
                    }
                    unsafe { run_command(worker_env, &c) };
                }
            });
            wait_busy();

            // A UI call must not enter the engine, even while engine work cannot finish.
            unsafe {
                Java_org_director64_tv_Native_key(ptr::null_mut(), ptr::null_mut(), 0, 97, JNI_FALSE);
                Java_org_director64_tv_Native_diagnostics(env, ptr::null_mut());
            }
            assert_eq!(*DIAGNOSTIC_COPY.lock().unwrap(), "worker is busy");
            let mut stale = host_command_t {
                kind: host_command_kind_t::HOST_COMMIT,
                code: 41,
                ..host_command_t::default()
            };
            stale.text[..5].copy_from_slice(b"stale");
            assert!(enqueue(stale));
            let mut valid = host_command_t {
                kind: host_command_kind_t::HOST_COMMIT,
                code: 42,
                ..host_command_t::default()
            };
            valid.text[..4].copy_from_slice(b"name");
            assert!(enqueue(valid));

            unblock();
            worker.join().unwrap();
            assert_eq!(KEYS.load(Ordering::SeqCst), 2);
            assert_eq!(EDITS.load(Ordering::SeqCst), 1);
            assert_eq!(COMMITTED.load(Ordering::SeqCst), 1);
            assert_eq!(unsafe { (*WORKER.get()).entry_sprite }, 0);
            assert_eq!(lock_state().holds, 0);
        }

        // 4) Surface loss must not wait on a blocked Android buffer producer.
        {
            reset_gate();
            {
                let mut st = lock_state();
                st.window = fake_win_ptr;
                st.surface_generation = 1;
            }
            let worker = thread::spawn(|| unsafe {
                present(ptr::null());
            });
            wait_busy();
            unsafe {
                Java_org_director64_tv_Native_surface(
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                );
            }
            {
                let st = lock_state();
                assert!(st.window.is_null() && (st.holds & HOLD_SURFACE) != 0);
            }
            unblock();
            worker.join().unwrap();
            assert_eq!(FAKE_WINDOW.refs.load(Ordering::SeqCst), 0);
        }

        // 5) File callbacks own their queued bytes, reject stale (id, kind) pairs,
        // and enter the engine only from its worker even while a modal hold is active.
        {
            ON_USER_REPLY.store(1usize as jmethodID, Ordering::Release);
            lock_state().holds = 0;
            TEST_USER_ID.store(91, Ordering::SeqCst);
            TEST_USER_KIND.store(1, Ordering::SeqCst);
            user_hold(91, 1);

            let name_bytes = b"\xc3\x84uto Stra\xc3\x9fe \xe2\x82\xac.bmp";
            let mut raw_bytes: [jbyte; 3] = [11, 22, 33];
            let mut rgba_bytes: [jbyte; 4] = [1, 2, 3, 4];
            let name_arr = TestArray {
                size: name_bytes.len() as jsize,
                data: name_bytes.as_ptr().cast(),
            };
            let raw_arr = TestArray {
                size: 3,
                data: raw_bytes.as_ptr(),
            };
            let rgba_arr = TestArray {
                size: 4,
                data: rgba_bytes.as_ptr(),
            };
            let oversized = TestArray {
                size: (USER_RAW_LIMIT + 1) as jsize,
                data: ptr::null(),
            };

            unsafe {
                assert_eq!(
                    Java_org_director64_tv_Native_fileReply(
                        env,
                        ptr::null_mut(),
                        91,
                        1,
                        (&raw const name_arr) as jbyteArray,
                        (&raw const oversized) as jbyteArray,
                        ptr::null_mut(),
                        0,
                        0,
                    ),
                    JNI_FALSE
                );
                assert_eq!(
                    Java_org_director64_tv_Native_fileReply(
                        env,
                        ptr::null_mut(),
                        91,
                        1,
                        (&raw const name_arr) as jbyteArray,
                        (&raw const raw_arr) as jbyteArray,
                        (&raw const rgba_arr) as jbyteArray,
                        4096,
                        4096,
                    ),
                    JNI_FALSE
                );
                assert_eq!(
                    Java_org_director64_tv_Native_fileReply(
                        env,
                        ptr::null_mut(),
                        90,
                        1,
                        (&raw const name_arr) as jbyteArray,
                        (&raw const raw_arr) as jbyteArray,
                        (&raw const rgba_arr) as jbyteArray,
                        1,
                        1,
                    ),
                    JNI_FALSE
                );
                assert_eq!(
                    Java_org_director64_tv_Native_fileReply(
                        env,
                        ptr::null_mut(),
                        91,
                        1,
                        (&raw const name_arr) as jbyteArray,
                        (&raw const raw_arr) as jbyteArray,
                        (&raw const rgba_arr) as jbyteArray,
                        1,
                        1,
                    ),
                    JNI_TRUE
                );
            }
            // UI buffers cannot mutate the queued reply.
            raw_bytes[0] = 99;
            rgba_bytes[0] = 99;
            assert_eq!(raw_bytes[0], 99);
            assert_eq!(rgba_bytes[0], 99);
            assert_eq!(FILE_REPLIES.load(Ordering::SeqCst), 0);
            assert_ne!(lock_state().holds & HOLD_USER, 0);
            assert_eq!(
                unsafe {
                    Java_org_director64_tv_Native_fileCancel(ptr::null_mut(), ptr::null_mut(), 91, 1)
                },
                JNI_FALSE
            );

            let env_addr = env as usize;
            let legacy_finished = thread::spawn(move || {
                *ENGINE_OWNER.lock().unwrap() = Some(thread::current().id());
                unsafe { run_user_message(env_addr as *mut JNIEnv) }
            })
            .join()
            .unwrap();
            assert_eq!(FILE_REPLIES.load(Ordering::SeqCst), 1);
            assert_eq!(lock_state().holds, 0);
            assert_eq!(lock_state().user_message.action, 0);
            assert!(!legacy_finished);

            // SAVE and EXPORT deliberately reuse the id; an old SAVE response must not
            // complete the later write request.
            TEST_USER_KIND.store(3, Ordering::SeqCst);
            user_hold(91, 3);
            unsafe {
                assert_eq!(
                    Java_org_director64_tv_Native_fileCancel(ptr::null_mut(), ptr::null_mut(), 91, 2),
                    JNI_FALSE
                );
                assert_eq!(
                    Java_org_director64_tv_Native_fileComplete(
                        ptr::null_mut(),
                        ptr::null_mut(),
                        91,
                        2,
                        JNI_TRUE
                    ),
                    JNI_FALSE
                );
                assert_eq!(
                    Java_org_director64_tv_Native_fileComplete(
                        ptr::null_mut(),
                        ptr::null_mut(),
                        91,
                        3,
                        JNI_TRUE
                    ),
                    JNI_TRUE
                );
            }
            let env_addr = env as usize;
            thread::spawn(move || {
                *ENGINE_OWNER.lock().unwrap() = Some(thread::current().id());
                unsafe { run_user_message(env_addr as *mut JNIEnv) };
            })
            .join()
            .unwrap();
            assert_eq!(FILE_COMPLETIONS.load(Ordering::SeqCst), 1);
            assert_eq!(lock_state().holds, 0);

            TEST_USER_ID.store(92, Ordering::SeqCst);
            TEST_USER_KIND.store(1, Ordering::SeqCst);
            user_hold(92, 1);
            assert_eq!(
                unsafe {
                    Java_org_director64_tv_Native_fileCancel(ptr::null_mut(), ptr::null_mut(), 92, 1)
                },
                JNI_TRUE
            );
            let env_addr = env as usize;
            thread::spawn(move || {
                *ENGINE_OWNER.lock().unwrap() = Some(thread::current().id());
                unsafe { run_user_message(env_addr as *mut JNIEnv) };
            })
            .join()
            .unwrap();
            assert_eq!(FILE_CANCELS.load(Ordering::SeqCst), 1);
            assert_eq!(lock_state().holds, 0);

            // Legacy print completion dismisses the authored document notice only after
            // Android's print UI ends, without invoking a modern engine file capability.
            TEST_USER_KIND.store(0, Ordering::SeqCst);
            lock_state().legacy_print = true;
            user_hold(4, 4);
            assert_eq!(
                unsafe {
                    Java_org_director64_tv_Native_fileComplete(
                        ptr::null_mut(),
                        ptr::null_mut(),
                        4,
                        4,
                        JNI_FALSE,
                    )
                },
                JNI_TRUE
            );
            let env_addr = env as usize;
            let legacy_finished = thread::spawn(move || {
                *ENGINE_OWNER.lock().unwrap() = Some(thread::current().id());
                unsafe { run_user_message(env_addr as *mut JNIEnv) }
            })
            .join()
            .unwrap();
            assert!(legacy_finished);
            assert!(!lock_state().legacy_print);
            assert_eq!(lock_state().holds, 0);
            assert_eq!(FILE_COMPLETIONS.load(Ordering::SeqCst), 1);

            ON_USER_REPLY.store(ptr::null_mut(), Ordering::Release);
            let _ = AtomicUsize::new(0); // suppress unused import if any
        }
    }

    #[cfg(feature = "android-validation")]
    #[test]
    fn test_validation_snapshot_merge() {
        let _serial = MAIN_TEST_SERIAL.lock().unwrap();
        *lock_state() = SharedState::new();
        {
            let mut st = lock_state();
            host_cursor_init(&mut st.cursor_policy);
            st.cursor_drawn = true;
            st.physical_pointer = false;
        }
        unsafe fn fake_rpc(cmd: *const c_char) -> *const c_char {
            if unsafe { CStr::from_ptr(cmd) } == c"diagnostics" {
                return c"{\"seed\":42}\n".as_ptr();
            }
            c"{\"movie\":\"intro\",\"frame\":5}\n".as_ptr()
        }
        {
            let mut m = services::MOCK.lock().unwrap();
            m.d64_rpc = Some(fake_rpc);
            m.d64_user_request_id = Some(|| 12);
            m.d64_user_request_kind = Some(|| 2);
            m.d64_user_size = Some(|| 1024);
        }
        RECORD_MODE.store(2, Ordering::Release);
        unsafe { validation_publish() };
        let snap = lock_state()
            .validation_snapshot
            .as_ref()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert_eq!(RECORD_MODE.swap(0, Ordering::AcqRel), 1);
        let pair = RECORD_RESULT.lock().unwrap().take().unwrap();
        assert_eq!(
            pair.to_str().unwrap(),
            format!(r#"{{"recording":{{"seed":42}},"state":{snap}}}"#)
        );
        assert_eq!(
            snap,
            "{\"movie\":\"intro\",\"frame\":5,\"user_request\":{\"id\":12,\"kind\":2,\"size\":1024},\"pointer_presentation\":{\"requested\":-1,\"acknowledged\":-1,\"software\":true,\"physical\":false}}"
        );
    }
}
