//! AAudio mixer, asynchronous decoder worker pool, LRU decoded-sound cache,
//! playback position/latency estimation, and Flash event sound mixing for the
//! Android TV host.
//!
//! C-ABI compatible with `platforms/android/jni/mixer.h`,
//! `platforms/android/jni/audio_position.h`, and `runtime/flash/flash_audio.h`.

#![allow(non_camel_case_types)]

use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
use core::ptr;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex};
use std::thread::JoinHandle;

use director64_runtime::c_abi::{
    dg_flash_audio_t, dg_flash_envelope_t, dg_flash_sound_event_t,
};

// ---- ABI-matching foreign types (packs.h, decode.h, AAudio.h) ----

pub use crate::decode::sound_t;
pub use crate::packs::{pack_entry_t, pack_t};
use crate::packs::pack_find;

#[repr(C)]
pub struct AAudioStream {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct AAudioStreamBuilder {
    _unused: [u8; 0],
}

pub type aaudio_result_t = i32;
pub type aaudio_data_callback_result_t = i32;

pub type AAudioDataCallback = unsafe extern "C" fn(
    stream: *mut AAudioStream,
    user_data: *mut c_void,
    audio_data: *mut c_void,
    num_frames: i32,
) -> aaudio_data_callback_result_t;

pub type AAudioErrorCallback = unsafe extern "C" fn(
    stream: *mut AAudioStream,
    user_data: *mut c_void,
    error: aaudio_result_t,
);

pub const AAUDIO_OK: aaudio_result_t = 0;
pub const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
pub const AAUDIO_USAGE_GAME: i32 = 14;
pub const AAUDIO_CONTENT_TYPE_SONIFICATION: i32 = 4;
pub const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
pub const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;
pub const AAUDIO_CALLBACK_RESULT_CONTINUE: aaudio_data_callback_result_t = 0;

unsafe extern "C" {
    fn sound_retain(s: *mut sound_t) -> *mut sound_t;
    fn sound_release(s: *mut sound_t);
    fn sound_bytes(s: *const sound_t) -> usize;
    fn sound_source_bounds(sound: *mut sound_t, data: *const u8, length: usize) -> *mut sound_t;
    fn is_wav(data: *const u8, length: usize) -> bool;
    fn decode_wav(data: *const u8, length: usize) -> *mut sound_t;
    fn wav_duration(data: *const u8, length: usize) -> f64;
    fn decode_media(
        fd: c_int,
        offset: u64,
        length: u64,
        error: *mut c_char,
        error_capacity: usize,
    ) -> *mut sound_t;
}

#[inline]
unsafe fn pack_data(pack: *const pack_t, entry: *const pack_entry_t) -> *const u8 {
    unsafe {
        if (*pack).blob.is_null() {
            ptr::null()
        } else {
            (*pack).blob.add((*entry).offset as usize)
        }
    }
}

// ---- Platform bindings (Android AAudio + log vs host shims) ----

#[cfg(target_os = "android")]
mod platform {
    use super::*;

    const ANDROID_LOG_INFO: c_int = 4;

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_print(
            prio: c_int,
            tag: *const c_char,
            fmt: *const c_char,
            ...
        ) -> c_int;
    }

    #[link(name = "aaudio")]
    unsafe extern "C" {
        fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> aaudio_result_t;
        fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
        fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, count: i32);
        fn AAudioStreamBuilder_setUsage(builder: *mut AAudioStreamBuilder, usage: i32);
        fn AAudioStreamBuilder_setContentType(builder: *mut AAudioStreamBuilder, content_type: i32);
        fn AAudioStreamBuilder_setSharingMode(builder: *mut AAudioStreamBuilder, mode: i32);
        fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
        fn AAudioStreamBuilder_setDataCallback(
            builder: *mut AAudioStreamBuilder,
            cb: Option<AAudioDataCallback>,
            user: *mut c_void,
        );
        fn AAudioStreamBuilder_setErrorCallback(
            builder: *mut AAudioStreamBuilder,
            cb: Option<AAudioErrorCallback>,
            user: *mut c_void,
        );
        fn AAudioStreamBuilder_openStream(
            builder: *mut AAudioStreamBuilder,
            stream: *mut *mut AAudioStream,
        ) -> aaudio_result_t;
        fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> aaudio_result_t;
        fn AAudioStream_getSampleRate(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getPerformanceMode(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getFramesPerBurst(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getBufferCapacityInFrames(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_setBufferSizeInFrames(
            stream: *mut AAudioStream,
            num_frames: i32,
        ) -> aaudio_result_t;
        fn AAudioStream_getBufferSizeInFrames(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_getFramesWritten(stream: *mut AAudioStream) -> i64;
        fn AAudioStream_getTimestamp(
            stream: *mut AAudioStream,
            clockid: libc::clockid_t,
            frame_position: *mut i64,
            time_nanoseconds: *mut i64,
        ) -> aaudio_result_t;
        fn AAudioStream_requestStart(stream: *mut AAudioStream) -> aaudio_result_t;
        fn AAudioStream_requestStop(stream: *mut AAudioStream) -> aaudio_result_t;
        fn AAudioStream_close(stream: *mut AAudioStream) -> aaudio_result_t;
    }

    pub fn log_info(msg: &str) {
        if let Ok(c) = std::ffi::CString::new(msg) {
            unsafe {
                __android_log_print(
                    ANDROID_LOG_INFO,
                    c"director64".as_ptr(),
                    c"%s".as_ptr(),
                    c.as_ptr(),
                );
            }
        }
    }

    pub fn now() -> f64 {
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        unsafe {
            libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t);
        }
        (t.tv_sec as f64) + (t.tv_nsec as f64) / 1e9
    }

    pub unsafe fn create_stream_builder(out: *mut *mut AAudioStreamBuilder) -> aaudio_result_t {
        unsafe { AAudio_createStreamBuilder(out) }
    }
    pub unsafe fn builder_set_format(b: *mut AAudioStreamBuilder, f: i32) {
        unsafe { AAudioStreamBuilder_setFormat(b, f) }
    }
    pub unsafe fn builder_set_channel_count(b: *mut AAudioStreamBuilder, n: i32) {
        unsafe { AAudioStreamBuilder_setChannelCount(b, n) }
    }
    pub unsafe fn builder_set_usage(b: *mut AAudioStreamBuilder, u: i32) {
        unsafe { AAudioStreamBuilder_setUsage(b, u) }
    }
    pub unsafe fn builder_set_content_type(b: *mut AAudioStreamBuilder, t: i32) {
        unsafe { AAudioStreamBuilder_setContentType(b, t) }
    }
    pub unsafe fn builder_set_sharing_mode(b: *mut AAudioStreamBuilder, m: i32) {
        unsafe { AAudioStreamBuilder_setSharingMode(b, m) }
    }
    pub unsafe fn builder_set_performance_mode(b: *mut AAudioStreamBuilder, m: i32) {
        unsafe { AAudioStreamBuilder_setPerformanceMode(b, m) }
    }
    pub unsafe fn builder_set_data_callback(
        b: *mut AAudioStreamBuilder,
        cb: Option<AAudioDataCallback>,
        user: *mut c_void,
    ) {
        unsafe { AAudioStreamBuilder_setDataCallback(b, cb, user) }
    }
    pub unsafe fn builder_set_error_callback(
        b: *mut AAudioStreamBuilder,
        cb: Option<AAudioErrorCallback>,
        user: *mut c_void,
    ) {
        unsafe { AAudioStreamBuilder_setErrorCallback(b, cb, user) }
    }
    pub unsafe fn builder_open_stream(
        b: *mut AAudioStreamBuilder,
        out: *mut *mut AAudioStream,
    ) -> aaudio_result_t {
        unsafe { AAudioStreamBuilder_openStream(b, out) }
    }
    pub unsafe fn builder_delete(b: *mut AAudioStreamBuilder) -> aaudio_result_t {
        unsafe { AAudioStreamBuilder_delete(b) }
    }
    pub unsafe fn stream_get_sample_rate(s: *mut AAudioStream) -> i32 {
        unsafe { AAudioStream_getSampleRate(s) }
    }
    pub unsafe fn stream_get_performance_mode(s: *mut AAudioStream) -> i32 {
        unsafe { AAudioStream_getPerformanceMode(s) }
    }
    pub unsafe fn stream_get_frames_per_burst(s: *mut AAudioStream) -> i32 {
        unsafe { AAudioStream_getFramesPerBurst(s) }
    }
    pub unsafe fn stream_get_buffer_capacity_in_frames(s: *mut AAudioStream) -> i32 {
        unsafe { AAudioStream_getBufferCapacityInFrames(s) }
    }
    pub unsafe fn stream_set_buffer_size_in_frames(
        s: *mut AAudioStream,
        n: i32,
    ) -> aaudio_result_t {
        unsafe { AAudioStream_setBufferSizeInFrames(s, n) }
    }
    pub unsafe fn stream_get_buffer_size_in_frames(s: *mut AAudioStream) -> i32 {
        unsafe { AAudioStream_getBufferSizeInFrames(s) }
    }
    pub unsafe fn stream_get_frames_written(s: *mut AAudioStream) -> i64 {
        unsafe { AAudioStream_getFramesWritten(s) }
    }
    pub unsafe fn stream_get_timestamp(
        s: *mut AAudioStream,
        clockid: libc::clockid_t,
        frame: *mut i64,
        ns: *mut i64,
    ) -> aaudio_result_t {
        unsafe { AAudioStream_getTimestamp(s, clockid, frame, ns) }
    }
    pub unsafe fn stream_request_start(s: *mut AAudioStream) -> aaudio_result_t {
        unsafe { AAudioStream_requestStart(s) }
    }
    pub unsafe fn stream_request_stop(s: *mut AAudioStream) -> aaudio_result_t {
        unsafe { AAudioStream_requestStop(s) }
    }
    pub unsafe fn stream_close(s: *mut AAudioStream) -> aaudio_result_t {
        unsafe { AAudioStream_close(s) }
    }

    pub unsafe fn call_is_wav(data: *const u8, length: usize) -> bool {
        unsafe { is_wav(data, length) }
    }
    pub unsafe fn call_decode_wav(data: *const u8, length: usize) -> *mut sound_t {
        unsafe { decode_wav(data, length) }
    }
    pub unsafe fn call_decode_media(
        fd: c_int,
        offset: u64,
        length: u64,
        error: *mut c_char,
        cap: usize,
    ) -> *mut sound_t {
        unsafe { decode_media(fd, offset, length, error, cap) }
    }
    pub unsafe fn call_sound_source_bounds(
        s: *mut sound_t,
        data: *const u8,
        length: usize,
    ) -> *mut sound_t {
        unsafe { sound_source_bounds(s, data, length) }
    }
}

#[cfg(not(target_os = "android"))]
pub mod platform {
    //! Pluggable AAudio, clock, and decoder shims for non-Android host builds
    //! and native contract tests.

    use super::*;
    use std::sync::RwLock;

    #[derive(Copy, Clone)]
    pub struct AAudioShims {
        pub create_stream_builder: unsafe fn(*mut *mut AAudioStreamBuilder) -> aaudio_result_t,
        pub builder_set_format: unsafe fn(*mut AAudioStreamBuilder, i32),
        pub builder_set_channel_count: unsafe fn(*mut AAudioStreamBuilder, i32),
        pub builder_set_usage: unsafe fn(*mut AAudioStreamBuilder, i32),
        pub builder_set_content_type: unsafe fn(*mut AAudioStreamBuilder, i32),
        pub builder_set_sharing_mode: unsafe fn(*mut AAudioStreamBuilder, i32),
        pub builder_set_performance_mode: unsafe fn(*mut AAudioStreamBuilder, i32),
        pub builder_set_data_callback:
            unsafe fn(*mut AAudioStreamBuilder, Option<AAudioDataCallback>, *mut c_void),
        pub builder_set_error_callback:
            unsafe fn(*mut AAudioStreamBuilder, Option<AAudioErrorCallback>, *mut c_void),
        pub builder_open_stream:
            unsafe fn(*mut AAudioStreamBuilder, *mut *mut AAudioStream) -> aaudio_result_t,
        pub builder_delete: unsafe fn(*mut AAudioStreamBuilder) -> aaudio_result_t,
        pub stream_get_sample_rate: unsafe fn(*mut AAudioStream) -> i32,
        pub stream_get_performance_mode: unsafe fn(*mut AAudioStream) -> i32,
        pub stream_get_frames_per_burst: unsafe fn(*mut AAudioStream) -> i32,
        pub stream_get_buffer_capacity_in_frames: unsafe fn(*mut AAudioStream) -> i32,
        pub stream_set_buffer_size_in_frames: unsafe fn(*mut AAudioStream, i32) -> aaudio_result_t,
        pub stream_get_buffer_size_in_frames: unsafe fn(*mut AAudioStream) -> i32,
        pub stream_get_frames_written: unsafe fn(*mut AAudioStream) -> i64,
        pub stream_get_timestamp:
            unsafe fn(*mut AAudioStream, libc::clockid_t, *mut i64, *mut i64) -> aaudio_result_t,
        pub stream_request_start: unsafe fn(*mut AAudioStream) -> aaudio_result_t,
        pub stream_request_stop: unsafe fn(*mut AAudioStream) -> aaudio_result_t,
        pub stream_close: unsafe fn(*mut AAudioStream) -> aaudio_result_t,
    }

    #[derive(Copy, Clone)]
    pub struct DecodeShims {
        pub is_wav: unsafe fn(*const u8, usize) -> bool,
        pub decode_wav: unsafe fn(*const u8, usize) -> *mut sound_t,
        pub decode_media: unsafe fn(c_int, u64, u64, *mut c_char, usize) -> *mut sound_t,
        pub sound_source_bounds: unsafe fn(*mut sound_t, *const u8, usize) -> *mut sound_t,
    }

    unsafe fn default_create_builder(out: *mut *mut AAudioStreamBuilder) -> aaudio_result_t {
        if !out.is_null() {
            unsafe {
                *out = ptr::null_mut();
            }
        }
        -1
    }
    unsafe fn default_builder_i32(_: *mut AAudioStreamBuilder, _: i32) {}
    unsafe fn default_builder_data_cb(
        _: *mut AAudioStreamBuilder,
        _: Option<AAudioDataCallback>,
        _: *mut c_void,
    ) {
    }
    unsafe fn default_builder_error_cb(
        _: *mut AAudioStreamBuilder,
        _: Option<AAudioErrorCallback>,
        _: *mut c_void,
    ) {
    }
    unsafe fn default_open_stream(
        _: *mut AAudioStreamBuilder,
        out: *mut *mut AAudioStream,
    ) -> aaudio_result_t {
        if !out.is_null() {
            unsafe {
                *out = ptr::null_mut();
            }
        }
        -1
    }
    unsafe fn default_builder_delete(_: *mut AAudioStreamBuilder) -> aaudio_result_t {
        AAUDIO_OK
    }
    unsafe fn default_stream_i32(_: *mut AAudioStream) -> i32 {
        0
    }
    unsafe fn default_stream_set_buf(_: *mut AAudioStream, n: i32) -> aaudio_result_t {
        n
    }
    unsafe fn default_stream_i64(_: *mut AAudioStream) -> i64 {
        0
    }
    unsafe fn default_stream_ts(
        _: *mut AAudioStream,
        _: libc::clockid_t,
        _: *mut i64,
        _: *mut i64,
    ) -> aaudio_result_t {
        -1
    }
    unsafe fn default_stream_ok(_: *mut AAudioStream) -> aaudio_result_t {
        AAUDIO_OK
    }

    impl Default for AAudioShims {
        fn default() -> Self {
            Self {
                create_stream_builder: default_create_builder,
                builder_set_format: default_builder_i32,
                builder_set_channel_count: default_builder_i32,
                builder_set_usage: default_builder_i32,
                builder_set_content_type: default_builder_i32,
                builder_set_sharing_mode: default_builder_i32,
                builder_set_performance_mode: default_builder_i32,
                builder_set_data_callback: default_builder_data_cb,
                builder_set_error_callback: default_builder_error_cb,
                builder_open_stream: default_open_stream,
                builder_delete: default_builder_delete,
                stream_get_sample_rate: default_stream_i32,
                stream_get_performance_mode: default_stream_i32,
                stream_get_frames_per_burst: default_stream_i32,
                stream_get_buffer_capacity_in_frames: default_stream_i32,
                stream_set_buffer_size_in_frames: default_stream_set_buf,
                stream_get_buffer_size_in_frames: default_stream_i32,
                stream_get_frames_written: default_stream_i64,
                stream_get_timestamp: default_stream_ts,
                stream_request_start: default_stream_ok,
                stream_request_stop: default_stream_ok,
                stream_close: default_stream_ok,
            }
        }
    }

    static AAUDIO_SHIMS: RwLock<Option<AAudioShims>> = RwLock::new(None);
    static DECODE_SHIMS: RwLock<Option<DecodeShims>> = RwLock::new(None);
    static CLOCK_SHIM: RwLock<Option<fn() -> f64>> = RwLock::new(None);

    pub fn set_aaudio_shims(shims: Option<AAudioShims>) {
        *AAUDIO_SHIMS.write().unwrap() = shims;
    }

    pub fn set_decode_shims(shims: Option<DecodeShims>) {
        *DECODE_SHIMS.write().unwrap() = shims;
    }

    pub fn set_clock_shim(clock: Option<fn() -> f64>) {
        *CLOCK_SHIM.write().unwrap() = clock;
    }

    fn aaudio() -> AAudioShims {
        AAUDIO_SHIMS.read().unwrap().unwrap_or_default()
    }

    pub fn log_info(_msg: &str) {}

    pub fn now() -> f64 {
        if let Some(f) = *CLOCK_SHIM.read().unwrap() {
            return f();
        }
        let mut t = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        unsafe {
            libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t);
        }
        (t.tv_sec as f64) + (t.tv_nsec as f64) / 1e9
    }

    pub unsafe fn create_stream_builder(out: *mut *mut AAudioStreamBuilder) -> aaudio_result_t {
        unsafe { (aaudio().create_stream_builder)(out) }
    }
    pub unsafe fn builder_set_format(b: *mut AAudioStreamBuilder, f: i32) {
        unsafe { (aaudio().builder_set_format)(b, f) }
    }
    pub unsafe fn builder_set_channel_count(b: *mut AAudioStreamBuilder, n: i32) {
        unsafe { (aaudio().builder_set_channel_count)(b, n) }
    }
    pub unsafe fn builder_set_usage(b: *mut AAudioStreamBuilder, u: i32) {
        unsafe { (aaudio().builder_set_usage)(b, u) }
    }
    pub unsafe fn builder_set_content_type(b: *mut AAudioStreamBuilder, t: i32) {
        unsafe { (aaudio().builder_set_content_type)(b, t) }
    }
    pub unsafe fn builder_set_sharing_mode(b: *mut AAudioStreamBuilder, m: i32) {
        unsafe { (aaudio().builder_set_sharing_mode)(b, m) }
    }
    pub unsafe fn builder_set_performance_mode(b: *mut AAudioStreamBuilder, m: i32) {
        unsafe { (aaudio().builder_set_performance_mode)(b, m) }
    }
    pub unsafe fn builder_set_data_callback(
        b: *mut AAudioStreamBuilder,
        cb: Option<AAudioDataCallback>,
        user: *mut c_void,
    ) {
        unsafe { (aaudio().builder_set_data_callback)(b, cb, user) }
    }
    pub unsafe fn builder_set_error_callback(
        b: *mut AAudioStreamBuilder,
        cb: Option<AAudioErrorCallback>,
        user: *mut c_void,
    ) {
        unsafe { (aaudio().builder_set_error_callback)(b, cb, user) }
    }
    pub unsafe fn builder_open_stream(
        b: *mut AAudioStreamBuilder,
        out: *mut *mut AAudioStream,
    ) -> aaudio_result_t {
        unsafe { (aaudio().builder_open_stream)(b, out) }
    }
    pub unsafe fn builder_delete(b: *mut AAudioStreamBuilder) -> aaudio_result_t {
        unsafe { (aaudio().builder_delete)(b) }
    }
    pub unsafe fn stream_get_sample_rate(s: *mut AAudioStream) -> i32 {
        unsafe { (aaudio().stream_get_sample_rate)(s) }
    }
    pub unsafe fn stream_get_performance_mode(s: *mut AAudioStream) -> i32 {
        unsafe { (aaudio().stream_get_performance_mode)(s) }
    }
    pub unsafe fn stream_get_frames_per_burst(s: *mut AAudioStream) -> i32 {
        unsafe { (aaudio().stream_get_frames_per_burst)(s) }
    }
    pub unsafe fn stream_get_buffer_capacity_in_frames(s: *mut AAudioStream) -> i32 {
        unsafe { (aaudio().stream_get_buffer_capacity_in_frames)(s) }
    }
    pub unsafe fn stream_set_buffer_size_in_frames(
        s: *mut AAudioStream,
        n: i32,
    ) -> aaudio_result_t {
        unsafe { (aaudio().stream_set_buffer_size_in_frames)(s, n) }
    }
    pub unsafe fn stream_get_buffer_size_in_frames(s: *mut AAudioStream) -> i32 {
        unsafe { (aaudio().stream_get_buffer_size_in_frames)(s) }
    }
    pub unsafe fn stream_get_frames_written(s: *mut AAudioStream) -> i64 {
        unsafe { (aaudio().stream_get_frames_written)(s) }
    }
    pub unsafe fn stream_get_timestamp(
        s: *mut AAudioStream,
        clockid: libc::clockid_t,
        frame: *mut i64,
        ns: *mut i64,
    ) -> aaudio_result_t {
        unsafe { (aaudio().stream_get_timestamp)(s, clockid, frame, ns) }
    }
    pub unsafe fn stream_request_start(s: *mut AAudioStream) -> aaudio_result_t {
        unsafe { (aaudio().stream_request_start)(s) }
    }
    pub unsafe fn stream_request_stop(s: *mut AAudioStream) -> aaudio_result_t {
        unsafe { (aaudio().stream_request_stop)(s) }
    }
    pub unsafe fn stream_close(s: *mut AAudioStream) -> aaudio_result_t {
        unsafe { (aaudio().stream_close)(s) }
    }

    pub unsafe fn call_is_wav(data: *const u8, length: usize) -> bool {
        if let Some(d) = *DECODE_SHIMS.read().unwrap() {
            unsafe { (d.is_wav)(data, length) }
        } else {
            unsafe { is_wav(data, length) }
        }
    }
    pub unsafe fn call_decode_wav(data: *const u8, length: usize) -> *mut sound_t {
        if let Some(d) = *DECODE_SHIMS.read().unwrap() {
            unsafe { (d.decode_wav)(data, length) }
        } else {
            unsafe { decode_wav(data, length) }
        }
    }
    pub unsafe fn call_decode_media(
        fd: c_int,
        offset: u64,
        length: u64,
        error: *mut c_char,
        cap: usize,
    ) -> *mut sound_t {
        if let Some(d) = *DECODE_SHIMS.read().unwrap() {
            unsafe { (d.decode_media)(fd, offset, length, error, cap) }
        } else {
            unsafe { decode_media(fd, offset, length, error, cap) }
        }
    }
    pub unsafe fn call_sound_source_bounds(
        s: *mut sound_t,
        data: *const u8,
        length: usize,
    ) -> *mut sound_t {
        if let Some(d) = *DECODE_SHIMS.read().unwrap() {
            unsafe { (d.sound_source_bounds)(s, data, length) }
        } else {
            unsafe { sound_source_bounds(s, data, length) }
        }
    }
}

// ---- Playback position & latency helpers (audio_position.h) ----

#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct audio_start_position_t {
    pub position: f64,
    pub loop_start: f64,
    pub loop_end: f64,
    pub looping: bool,
}

/// Resolve an asynchronously decoded sound at its current active playback
/// time. A release while decoding first wraps at the release instant, then
/// advances through the remaining tail without wrapping again.
#[unsafe(no_mangle)]
pub extern "C" fn audio_start_position(
    frames: u32,
    rate: u32,
    looping: bool,
    start: u32,
    mut end: u32,
    offset: f64,
    release_offset: f64,
) -> audio_start_position_t {
    let mut out = audio_start_position_t {
        position: offset * (rate as f64),
        loop_start: 0.0,
        loop_end: frames as f64,
        looping,
    };
    if !looping {
        return out;
    }
    if end > frames {
        end = frames;
    }
    if start < end {
        out.loop_start = start as f64;
        out.loop_end = end as f64;
    }
    if release_offset >= 0.0 {
        out.position = release_offset * (rate as f64);
    }
    if out.position >= out.loop_end && out.loop_end > out.loop_start {
        out.position =
            out.loop_start + (out.position - out.loop_start) % (out.loop_end - out.loop_start);
    }
    if release_offset >= 0.0 {
        out.position += (offset - release_offset).max(0.0) * (rate as f64);
        out.looping = false;
    }
    out
}

/// Output pipeline latency in seconds from AAudio's presentation timestamp,
/// falling back to the active buffer size when timestamps have not settled yet.
#[unsafe(no_mangle)]
pub extern "C" fn audio_output_latency_s(
    frames_written: i64,
    timestamp_frame: i64,
    timestamp_ns: i64,
    now_s: f64,
    output_rate: i32,
    buffer_frames: i32,
    have_timestamp: bool,
) -> f64 {
    if output_rate <= 0 {
        return 0.0;
    }
    let mut latency = 0.0;
    if have_timestamp && frames_written >= timestamp_frame {
        let written_at = (timestamp_ns as f64) / 1e9
            + ((frames_written - timestamp_frame) as f64) / (output_rate as f64);
        latency = written_at - now_s;
    } else if buffer_frames > 0 {
        latency = (buffer_frames as f64) / (output_rate as f64);
    }
    if latency < 0.0 {
        return 0.0;
    }
    if latency > 0.5 {
        return 0.5;
    }
    latency
}

/// Presented playback position in milliseconds for lip-sync / cue points.
/// Holds at 0 while async decode is pending or the initial burst is still in
/// the output pipeline; returns -1 when no sound is active.
#[unsafe(no_mangle)]
pub extern "C" fn audio_presented_ms(
    mixed_frames: f64,
    sound_rate: u32,
    play_rate: f64,
    rendered_at: f64,
    active_now_s: f64,
    output_latency_s: f64,
    paused: bool,
    pending: bool,
) -> i32 {
    if pending {
        return 0;
    }
    if sound_rate == 0 {
        return -1;
    }
    let mixed_s = mixed_frames / (sound_rate as f64);
    let mut interp_s = 0.0;
    if !paused && rendered_at > 0.0 {
        interp_s = ((active_now_s - rendered_at) * if play_rate > 0.0 { play_rate } else { 1.0 })
            .clamp(0.0, 0.1);
    }
    let mut presented_s = mixed_s + interp_s - output_latency_s;
    if presented_s < 0.0 {
        presented_s = 0.0;
    }
    (presented_s * 1000.0) as i32
}

// ---- Flash event audio mixing (runtime/flash/flash_audio.h) ----

/// SOUNDENVELOPE positions use 44,100-Hz samples even when the sound has a
/// different rate (Adobe SWF19, p181). Mono averages the two authored levels.
pub unsafe fn dg_flash_envelope(
    event: *const dg_flash_sound_event_t,
    source_sample: f64,
    rate: c_uint,
    mono: bool,
    left: *mut f32,
    right: *mut f32,
) {
    unsafe {
        *left = 1.0;
        *right = 1.0;
        if event.is_null()
            || ((*event).flags & 8) == 0
            || (*event).envelope_count == 0
            || rate == 0
            || (*event).envelopes.is_null()
        {
            return;
        }
        let p = (*event).envelopes;
        let count = (*event).envelope_count as usize;
        let position = source_sample * 44100.0 / (rate as f64);
        let mut n: usize = 0;
        while n + 1 < count && ((*p.add(n + 1)).position as f64) <= position {
            n += 1;
        }
        let mut l = (*p.add(n)).left as f64;
        let mut r = (*p.add(n)).right as f64;
        if n + 1 < count && position > ((*p.add(n)).position as f64) {
            let p0 = (*p.add(n)).position as f64;
            let p1 = (*p.add(n + 1)).position as f64;
            let f = (position - p0) / (p1 - p0);
            l += ((*p.add(n + 1)).left as f64 - l) * f;
            r += ((*p.add(n + 1)).right as f64 - r) * f;
        }
        if mono {
            let avg = (l + r) * 0.5;
            l = avg;
            r = avg;
        }
        *left = (l / 32768.0) as f32;
        *right = (r / 32768.0) as f32;
    }
}

/// Mix a finite Flash event sound into floating stereo output. `position` is
/// unfolded decoded frames; decoding/resampling never changes the source sample
/// grid.
#[allow(clippy::too_many_arguments)]
pub unsafe fn dg_flash_mix_pcm(
    pcm: *const i16,
    frames: c_uint,
    channels: c_uint,
    decoded_rate: c_uint,
    source_rate: c_uint,
    start: c_uint,
    end: c_uint,
    loops: c_uint,
    event: *const dg_flash_sound_event_t,
    position: *mut f64,
    output: *mut f32,
    count: c_uint,
    output_rate: c_uint,
    gain: f32,
) -> bool {
    if pcm.is_null()
        || frames == 0
        || channels == 0
        || channels > 2
        || decoded_rate == 0
        || source_rate == 0
        || output_rate == 0
        || end <= start
    {
        return false;
    }
    let scale = (decoded_rate as f64) / (source_rate as f64);
    let span = ((end - start) as f64) * scale;
    let step = (decoded_rate as f64) / (output_rate as f64);
    let total = span * (loops as f64);
    let ch = channels as usize;
    unsafe {
        for n in 0..(count as usize) {
            if *position >= total {
                return false;
            }
            let sample = (start as f64) * scale + (*position % span);
            let at = sample as c_uint;
            if at >= frames {
                return false;
            }
            let mut next = if at + 1 < frames { at + 1 } else { at };
            if (next as f64) >= (end as f64) * scale {
                next = if (*position / span).floor() + 1.0 < (loops as f64) {
                    ((start as f64) * scale) as c_uint
                } else {
                    at
                };
            }
            let fraction = (sample - (at as f64)) as f32;
            let a0 = *pcm.add((at as usize) * ch) as f32;
            let left = a0 + (*pcm.add((next as usize) * ch) as f32 - a0) * fraction;
            let right = if ch == 2 {
                let r0 = *pcm.add((at as usize) * 2 + 1) as f32;
                r0 + (*pcm.add((next as usize) * 2 + 1) as f32 - r0) * fraction
            } else {
                left
            };
            let mut lg = 1.0f32;
            let mut rg = 1.0f32;
            dg_flash_envelope(event, sample / scale, source_rate, ch == 1, &mut lg, &mut rg);
            *output.add(n * 2) += left * (gain / 32768.0) * lg;
            *output.add(n * 2 + 1) += right * (gain / 32768.0) * rg;
            *position += step;
        }
        *position < total
    }
}

// ---- Mixer state & constants ----

const CHANNELS: usize = 8;
const VIDEO_VOICES: usize = 8;
const FLASH_VOICES: usize = 64;
const VOICES: usize = CHANNELS + VIDEO_VOICES + FLASH_VOICES;
const JOBS: usize = 80;
const WORKERS: usize = 4;
const CACHE_BYTES: usize = 48 * 1024 * 1024;

struct ProgressiveSound {
    sound: *mut sound_t,
    ready: AtomicU32,
    done: AtomicBool,
    cancelled: AtomicBool,
}

unsafe impl Send for ProgressiveSound {}
unsafe impl Sync for ProgressiveSound {}

impl Drop for ProgressiveSound {
    fn drop(&mut self) {
        unsafe {
            sound_release(self.sound);
        }
    }
}

#[derive(Clone)]
struct Voice {
    sound: *mut sound_t,
    progressive: Option<Arc<ProgressiveSound>>,
    position: f64,
    rate: f64,
    rendered_at: f64,
    looping: bool,
    paused: bool,
    paused_at: f64,
    paused_total: f64,
    pending_offset: f64,
    pending_at: f64,
    requested: f64,
    release_offset: f64,
    loop_start: f64,
    loop_end: f64,
    pending: u32,
    flash: bool,
    flash_rate: u32,
    flash_start: u32,
    flash_end: u32,
    flash_loops: u16,
    event: dg_flash_sound_event_t,
    envelopes: Vec<dg_flash_envelope_t>,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            sound: ptr::null_mut(),
            progressive: None,
            position: 0.0,
            rate: 1.0,
            rendered_at: 0.0,
            looping: false,
            paused: false,
            paused_at: 0.0,
            paused_total: 0.0,
            pending_offset: 0.0,
            pending_at: 0.0,
            requested: 0.0,
            release_offset: -1.0,
            loop_start: 0.0,
            loop_end: 0.0,
            pending: 0,
            flash: false,
            flash_rate: 0,
            flash_start: 0,
            flash_end: 0,
            flash_loops: 0,
            event: dg_flash_sound_event_t {
                frame: 0,
                sound: 0,
                loops: 0,
                flags: 0,
                envelope_count: 0,
                in_point: 0,
                out_point: 0,
                envelopes: ptr::null(),
            },
            envelopes: Vec::new(),
        }
    }
}

#[derive(Clone)]
struct Job {
    voice: usize,
    token: u32,
    bytes: *const u8,
    offset: u64,
    length: u64,
    looping: bool,
    stream: bool,
    loop_start: u32,
    loop_end: u32,
    name: String,
}

struct MixerState {
    voices: Vec<Voice>,
    gains: [f32; VOICES],
    video_sprite: [c_uint; VIDEO_VOICES],
    flash_ids: [u32; FLASH_VOICES],
    tokens: u32,
    sound_pack: *const pack_t,
    stream_pack: *const pack_t,
    suspended_at: f64,
    suspended_total: f64,
    jobs: Vec<Job>,
    stopping: bool,
    failure: String,
    #[cfg(feature = "android-validation")]
    validation_samples: u64,
    #[cfg(feature = "android-validation")]
    validation_nonzero: u64,
    #[cfg(feature = "android-validation")]
    validation_clipped: u64,
    #[cfg(feature = "android-validation")]
    validation_energy: f64,
    #[cfg(feature = "android-validation")]
    validation_peak: f64,
}

// Raw pointers in MixerState point to immutable mmap'd packs or ref-counted
// sound_t buffers whose access is serialized by the mixer mutex.
unsafe impl Send for MixerState {}

static HAS_FAILURE: AtomicBool = AtomicBool::new(false);

impl MixerState {
    fn new() -> Self {
        Self {
            voices: vec![Voice::default(); VOICES],
            gains: [1.0; VOICES],
            video_sprite: [0; VIDEO_VOICES],
            flash_ids: [0; FLASH_VOICES],
            tokens: 0,
            sound_pack: ptr::null(),
            stream_pack: ptr::null(),
            suspended_at: 0.0,
            suspended_total: 0.0,
            jobs: Vec::with_capacity(JOBS),
            stopping: false,
            failure: String::new(),
            #[cfg(feature = "android-validation")]
            validation_samples: 0,
            #[cfg(feature = "android-validation")]
            validation_nonzero: 0,
            #[cfg(feature = "android-validation")]
            validation_clipped: 0,
            #[cfg(feature = "android-validation")]
            validation_energy: 0.0,
            #[cfg(feature = "android-validation")]
            validation_peak: 0.0,
        }
    }

    fn fail(&mut self, reason: &str, name: &str) {
        if self.failure.is_empty() {
            let mut s = format!("{reason}: {name}");
            if s.len() > 511 {
                let mut end = 511;
                while end > 0 && !s.is_char_boundary(end) {
                    end -= 1;
                }
                s.truncate(end);
            }
            self.failure = s;
            HAS_FAILURE.store(true, Ordering::Release);
        }
    }

    fn active_now(&self) -> f64 {
        let base = if SUSPENDED.load(Ordering::SeqCst) {
            self.suspended_at
        } else {
            platform::now()
        };
        base - self.suspended_total
    }
}

struct CachedEntry {
    name: String,
    sound: *mut sound_t,
    source_rate: u32,
    last: u32,
}

struct CacheState {
    entries: Vec<CachedEntry>,
    clock: u32,
    bytes: usize,
}

unsafe impl Send for CacheState {}

impl CacheState {
    const fn new() -> Self {
        Self {
            entries: Vec::new(),
            clock: 0,
            bytes: 0,
        }
    }
}

static MIXER: LazyLock<Mutex<MixerState>> = LazyLock::new(|| Mutex::new(MixerState::new()));
static WAKE: LazyLock<Condvar> = LazyLock::new(Condvar::new);
static CACHE: Mutex<CacheState> = Mutex::new(CacheState::new());
static WORKER_HANDLES: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

static MASTER_BITS: AtomicU32 = AtomicU32::new(1.0f32.to_bits());
static STREAM: AtomicPtr<AAudioStream> = AtomicPtr::new(ptr::null_mut());
static OUTPUT_RATE: AtomicI32 = AtomicI32::new(48000);
static DISCONNECTED: AtomicBool = AtomicBool::new(false);
static SUSPENDED: AtomicBool = AtomicBool::new(false);

#[inline]
fn load_master() -> f32 {
    f32::from_bits(MASTER_BITS.load(Ordering::SeqCst))
}

#[inline]
fn store_master(v: f32) {
    MASTER_BITS.store(v.to_bits(), Ordering::SeqCst);
}

fn pending_position(voice: &Voice, stamp: f64) -> f64 {
    voice.pending_offset
        + if voice.paused {
            0.0
        } else {
            (stamp - voice.pending_at) * voice.rate
        }
}

fn pause_voice(state: &mut MixerState, v: usize, paused: bool) {
    if state.voices[v].paused == paused {
        return;
    }
    let stamp = state.active_now();
    let voice = &mut state.voices[v];
    if voice.pending != 0 {
        voice.pending_offset = pending_position(voice, stamp);
        voice.pending_at = stamp;
    }
    if paused {
        voice.paused_at = stamp;
    } else {
        voice.paused_total += stamp - voice.paused_at;
    }
    voice.paused = paused;
}

unsafe fn write_cstr(out: *mut c_char, capacity: usize, s: &str) {
    if capacity == 0 || out.is_null() {
        return;
    }
    let bytes = s.as_bytes();
    let copy_len = bytes.len().min(capacity - 1);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), out.cast::<u8>(), copy_len);
        *out.add(copy_len) = 0;
    }
}

// ---- Output callback & AAudio lifecycle ----

unsafe extern "C" fn render(
    _s: *mut AAudioStream,
    _user: *mut c_void,
    data: *mut c_void,
    frames: i32,
) -> aaudio_data_callback_result_t {
    if frames <= 0 || data.is_null() {
        return AAUDIO_CALLBACK_RESULT_CONTINUE;
    }
    let frame_count = frames as usize;
    let out = data.cast::<f32>();
    unsafe {
        ptr::write_bytes(out, 0, frame_count * 2);
    }

    let mut finished = [ptr::null_mut::<sound_t>(); VOICES];
    let mut finished_prog: [Option<Arc<ProgressiveSound>>; VOICES] = core::array::from_fn(|_| None);
    let mut finished_count = 0usize;
    let out_rate = OUTPUT_RATE.load(Ordering::SeqCst);

    {
        let mut state = MIXER.lock().unwrap();
        if SUSPENDED.load(Ordering::SeqCst) {
            return AAUDIO_CALLBACK_RESULT_CONTINUE;
        }
        let level = load_master();
        let render_stamp = state.active_now();
        for v in 0..VOICES {
            let gain = state.gains[v] * level;
            let voice = &mut state.voices[v];
            let sound = voice.sound;
            if sound.is_null() || voice.paused {
                continue;
            }
            unsafe {
                let s_frames = (*sound).frames;
                let s_rate = (*sound).rate;
                let pcm = (*sound).pcm;
                let ch = (*sound).channels as usize;
                if voice.flash {
                    let mut ev = voice.event;
                    ev.envelopes = if voice.envelopes.is_empty() {
                        ptr::null()
                    } else {
                        voice.envelopes.as_ptr()
                    };
                    if !dg_flash_mix_pcm(
                        pcm,
                        s_frames,
                        ch as c_uint,
                        s_rate,
                        voice.flash_rate,
                        voice.flash_start,
                        voice.flash_end,
                        voice.flash_loops as c_uint,
                        &ev,
                        &mut voice.position,
                        out,
                        frames as c_uint,
                        out_rate as c_uint,
                        gain,
                    ) {
                        voice.sound = ptr::null_mut();
                        finished[finished_count] = sound;
                        finished_count += 1;
                    }
                    continue;
                }
                let step = voice.rate * (s_rate as f64) / (out_rate as f64);
                let (avail_frames, stream_done) = if let Some(ref prog) = voice.progressive {
                    let done = prog.done.load(Ordering::Acquire);
                    let ready = prog.ready.load(Ordering::Acquire).min(s_frames);
                    (ready, done)
                } else {
                    (s_frames, true)
                };
                let end = if voice.looping {
                    voice.loop_end
                } else if stream_done {
                    avail_frames as f64
                } else {
                    s_frames as f64
                };
                for i in 0..frame_count {
                    if voice.position >= end {
                        if !voice.looping || voice.loop_end <= voice.loop_start {
                            voice.sound = ptr::null_mut();
                            finished_prog[finished_count] = voice.progressive.take();
                            finished[finished_count] = sound;
                            finished_count += 1;
                            break;
                        }
                        if !stream_done && (voice.position as u32) >= avail_frames {
                            break;
                        }
                        voice.position -= voice.loop_end - voice.loop_start;
                    }
                    let at = voice.position as u32;
                    if ch == 0 || (at >= avail_frames && stream_done) {
                        voice.sound = ptr::null_mut();
                        finished_prog[finished_count] = voice.progressive.take();
                        finished[finished_count] = sound;
                        finished_count += 1;
                        break;
                    }
                    if at >= avail_frames {
                        // Progressive decode still filling ahead of playhead; hold position.
                        break;
                    }
                    let frac = (voice.position - (at as f64)) as f32;
                    let next = if at + 1 < avail_frames { at + 1 } else { at };
                    let a0 = *pcm.add((at as usize) * ch) as f32;
                    let l = a0 + (*pcm.add((next as usize) * ch) as f32 - a0) * frac;
                    let r = if ch == 2 {
                        let r0 = *pcm.add((at as usize) * 2 + 1) as f32;
                        r0 + (*pcm.add((next as usize) * 2 + 1) as f32 - r0) * frac
                    } else {
                        l
                    };
                    *out.add(i * 2) += l * (gain / 32768.0);
                    *out.add(i * 2 + 1) += r * (gain / 32768.0);
                    voice.position += step;
                }
                if !voice.sound.is_null() {
                    voice.rendered_at = render_stamp;
                }
            }
        }
    }

    drop(finished_prog);
    for sound in &finished[..finished_count] {
        unsafe {
            sound_release(*sound);
        }
    }

    // Soft-knee limiter: transparent linear below 0.9; smooth asymptotic knee
    // into (-1, 1) prevents harsh digital clipping when voices sum.
    unsafe {
        for i in 0..(frame_count * 2) {
            let x = *out.add(i);
            let a = x.abs();
            if a > 0.9 {
                let over = (a - 0.9) / 0.1;
                let limited = 0.9 + 0.1 * (over / (1.0 + over));
                *out.add(i) = if x < 0.0 { -limited } else { limited };
            }
        }
    }

    #[cfg(feature = "android-validation")]
    {
        let mut nonzero = 0u64;
        let mut clipped = 0u64;
        let mut energy = 0.0f64;
        let mut peak = 0.0f64;
        unsafe {
            for i in 0..(frame_count * 2) {
                let sample = (*out.add(i) as f64).abs();
                if sample > 0.00001 {
                    nonzero += 1;
                }
                if sample >= 1.0 {
                    clipped += 1;
                }
                energy += sample * sample;
                if sample > peak {
                    peak = sample;
                }
            }
        }
        let mut state = MIXER.lock().unwrap();
        state.validation_samples += (frame_count as u64) * 2;
        state.validation_nonzero += nonzero;
        state.validation_clipped += clipped;
        state.validation_energy += energy;
        if peak > state.validation_peak {
            state.validation_peak = peak;
        }
    }

    AAUDIO_CALLBACK_RESULT_CONTINUE
}

unsafe extern "C" fn failed(_s: *mut AAudioStream, _user: *mut c_void, error: aaudio_result_t) {
    platform::log_info(&format!("audio output error {error}"));
    DISCONNECTED.store(true, Ordering::SeqCst);
}

fn output_failure(reason: &str, error: aaudio_result_t) {
    let detail = format!("AAudio result {error}");
    platform::log_info(&format!("{reason} ({detail})"));
    let mut state = MIXER.lock().unwrap();
    state.fail(reason, &detail);
}

fn open_output() {
    unsafe {
        let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
        let result = platform::create_stream_builder(&mut builder);
        if result != AAUDIO_OK || builder.is_null() {
            output_failure("could not create audio output", result);
            return;
        }
        platform::builder_set_format(builder, AAUDIO_FORMAT_PCM_FLOAT);
        platform::builder_set_channel_count(builder, 2);
        platform::builder_set_usage(builder, AAUDIO_USAGE_GAME);
        platform::builder_set_content_type(builder, AAUDIO_CONTENT_TYPE_SONIFICATION);
        platform::builder_set_sharing_mode(builder, AAUDIO_SHARING_MODE_SHARED);
        platform::builder_set_performance_mode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
        platform::builder_set_data_callback(builder, Some(render), ptr::null_mut());
        platform::builder_set_error_callback(builder, Some(failed), ptr::null_mut());

        let mut new_stream: *mut AAudioStream = ptr::null_mut();
        let open_res = platform::builder_open_stream(builder, &mut new_stream);
        if open_res != AAUDIO_OK || new_stream.is_null() {
            output_failure("could not open audio output", open_res);
            if !new_stream.is_null() {
                platform::stream_close(new_stream);
            }
            STREAM.store(ptr::null_mut(), Ordering::SeqCst);
        } else {
            let rate = platform::stream_get_sample_rate(new_stream);
            if rate <= 0 {
                output_failure("invalid audio output sample rate", rate);
                platform::stream_close(new_stream);
                STREAM.store(ptr::null_mut(), Ordering::SeqCst);
            } else {
                OUTPUT_RATE.store(rate, Ordering::SeqCst);
                let burst = platform::stream_get_frames_per_burst(new_stream);
                let cap = platform::stream_get_buffer_capacity_in_frames(new_stream);
                if burst > 0 && cap > 0 {
                    let target = (burst * 2).min(cap);
                    platform::stream_set_buffer_size_in_frames(new_stream, target);
                }
                let start_res = platform::stream_request_start(new_stream);
                if start_res != AAUDIO_OK {
                    output_failure("could not start audio output", start_res);
                    platform::stream_close(new_stream);
                    STREAM.store(ptr::null_mut(), Ordering::SeqCst);
                } else {
                    STREAM.store(new_stream, Ordering::SeqCst);
                    platform::log_info(&format!(
                        "audio output {} Hz mode={} burst={} buf={}",
                        rate,
                        platform::stream_get_performance_mode(new_stream),
                        burst,
                        platform::stream_get_buffer_size_in_frames(new_stream)
                    ));
                }
            }
        }
        platform::builder_delete(builder);
    }
}

fn close_output() {
    let s = STREAM.swap(ptr::null_mut(), Ordering::SeqCst);
    if !s.is_null() {
        unsafe {
            platform::stream_request_stop(s);
            platform::stream_close(s);
        }
    }
}

// ---- Decoded-sound LRU cache (guarded by CACHE, never locked by render) ----

fn cache_key_for(name: &str, stream_entry: bool) -> String {
    if stream_entry {
        format!("stream:{name}")
    } else {
        name.to_owned()
    }
}

fn cached_with_rate(key: &str) -> (*mut sound_t, u32) {
    let mut cache = CACHE.lock().unwrap();
    let mut found = (ptr::null_mut(), 0u32);
    for i in 0..cache.entries.len() {
        if cache.entries[i].name == key {
            cache.clock = cache.clock.wrapping_add(1);
            cache.entries[i].last = cache.clock;
            found = (
                unsafe { sound_retain(cache.entries[i].sound) },
                cache.entries[i].source_rate,
            );
            break;
        }
    }
    found
}

#[cfg(test)]
fn cached(key: &str) -> *mut sound_t {
    cached_with_rate(key).0
}

fn keep(key: &str, sound: *mut sound_t, source_rate: u32) {
    let mut evicted: Vec<*mut sound_t> = Vec::new();
    {
        let mut cache = CACHE.lock().unwrap();
        for i in 0..cache.entries.len() {
            if cache.entries[i].name == key {
                cache.clock = cache.clock.wrapping_add(1);
                cache.entries[i].last = cache.clock;
                return;
            }
        }
        cache.clock = cache.clock.wrapping_add(1);
        let clock = cache.clock;
        cache.entries.push(CachedEntry {
            name: key.to_owned(),
            sound: unsafe { sound_retain(sound) },
            source_rate,
            last: clock,
        });
        cache.bytes += unsafe { sound_bytes(sound) };
        while cache.bytes > CACHE_BYTES && cache.entries.len() > 1 {
            let mut oldest = 0usize;
            for i in 1..cache.entries.len() {
                if cache.entries[i].last < cache.entries[oldest].last {
                    oldest = i;
                }
            }
            let removed = cache.entries.swap_remove(oldest);
            cache.bytes = cache.bytes.saturating_sub(unsafe { sound_bytes(removed.sound) });
            evicted.push(removed.sound);
        }
    }
    for s in evicted {
        unsafe {
            sound_release(s);
        }
    }
}

// ---- Voice control & decode scheduling ----

/// Starts a voice `offset` seconds in. Called with `MIXER` locked; returns any
/// replaced sound to be released outside `MIXER`.
#[allow(clippy::too_many_arguments)]
fn start_voice(
    state: &mut MixerState,
    v: usize,
    sound: *mut sound_t,
    progressive: Option<Arc<ProgressiveSound>>,
    source_rate: u32,
    looping: bool,
    loop_start: u32,
    loop_end: u32,
    offset: f64,
) -> (*mut sound_t, Option<Arc<ProgressiveSound>>) {
    let voice = &mut state.voices[v];
    let replaced = voice.sound;
    let replaced_prog = voice.progressive.take();
    if let Some(ref p) = replaced_prog {
        p.cancelled.store(true, Ordering::Relaxed);
    }
    voice.sound = ptr::null_mut();
    voice.pending = 0;
    unsafe {
        if voice.flash {
            let duration = if voice.flash_rate != 0 {
                ((voice.flash_end - voice.flash_start) as f64) * (voice.flash_loops as f64)
                    / (voice.flash_rate as f64)
            } else {
                0.0
            };
            if offset >= duration {
                sound_release(sound);
                return (replaced, replaced_prog);
            }
            voice.position = offset * ((*sound).rate as f64);
            voice.rate = 1.0;
            voice.sound = sound;
            return (replaced, replaced_prog);
        }
        let (eff_loop_start, eff_loop_end) = if source_rate != 0 && source_rate != (*sound).rate {
            let scale = f64::from((*sound).rate) / f64::from(source_rate);
            (
                (f64::from(loop_start) * scale).round() as u32,
                (f64::from(loop_end) * scale).round() as u32,
            )
        } else {
            (loop_start, loop_end)
        };
        let at = audio_start_position(
            (*sound).frames,
            (*sound).rate,
            looping,
            eff_loop_start,
            eff_loop_end,
            offset,
            voice.release_offset,
        );
        voice.looping = at.looping;
        voice.loop_start = at.loop_start;
        voice.loop_end = at.loop_end;
        if !at.looping && at.position >= ((*sound).frames as f64) {
            sound_release(sound);
            return (replaced, replaced_prog);
        }
        voice.position = at.position;
        voice.rendered_at = 0.0;
        if voice.rate <= 0.0 {
            voice.rate = 1.0;
        }
        voice.progressive = progressive;
        voice.sound = sound;
        (replaced, replaced_prog)
    }
}

fn stop_voice(state: &mut MixerState, v: usize) -> (*mut sound_t, Option<Arc<ProgressiveSound>>) {
    let voice = &mut state.voices[v];
    voice.pending = 0;
    voice.paused = false;
    voice.paused_total = 0.0;
    voice.rendered_at = 0.0;
    voice.release_offset = -1.0;
    let old = voice.sound;
    voice.sound = ptr::null_mut();
    let old_prog = voice.progressive.take();
    if let Some(ref p) = old_prog {
        p.cancelled.store(true, Ordering::Relaxed);
    }
    voice.envelopes.clear();
    voice.event = dg_flash_sound_event_t {
        frame: 0,
        sound: 0,
        loops: 0,
        flags: 0,
        envelope_count: 0,
        in_point: 0,
        out_point: 0,
        envelopes: ptr::null(),
    };
    voice.flash = false;
    (old, old_prog)
}

/// Pick the highest-priority still-pending job: drop stale cancelled jobs
/// first, then prefer non-looping and shorter sounds so speech/SFX never stall
/// behind long ambience loops. Called with `MIXER` locked.
fn take_job(state: &mut MixerState) -> Option<Job> {
    let voices = &state.voices;
    state.jobs.retain(|j| voices[j.voice].pending == j.token);
    if state.jobs.is_empty() {
        return None;
    }
    let mut best = 0usize;
    for i in 1..state.jobs.len() {
        let a = &state.jobs[i];
        let b = &state.jobs[best];
        let better = (!a.looping && b.looping) || (a.looping == b.looping && a.length < b.length);
        if better {
            best = i;
        }
    }
    Some(state.jobs.remove(best))
}

fn decoder_loop() {
    #[cfg(any(target_os = "android", target_os = "linux"))]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    let mut guard = MIXER.lock().unwrap();
    while !guard.stopping {
        let Some(job) = take_job(&mut guard) else {
            guard = WAKE.wait(guard).unwrap();
            continue;
        };
        let pack_fd = unsafe {
            let p = if job.stream {
                guard.stream_pack
            } else {
                guard.sound_pack
            };
            if p.is_null() { -1 } else { (*p).fd }
        };
        let initial_offset_s = guard.voices[job.voice].pending_offset;
        drop(guard);

        let key = cache_key_for(&job.name, job.stream);
        let (mut sound, mut source_rate) = cached_with_rate(&key);
        let mut decode_error_buf = [0 as c_char; 160];
        let mut decode_error_str = String::from("could not decode sound");

        // Fast zero-IPC progressive in-process Ogg Opus path:
        // Decodes the first ~100 ms (5 packets) in < 1 ms and immediately
        // starts AAudio playback while filling the rest of the PCM buffer.
        if sound.is_null()
            && !job.bytes.is_null()
            && unsafe { crate::decode::is_ogg_opus(job.bytes, job.length as usize) }
        {
            let slice = unsafe { core::slice::from_raw_parts(job.bytes, job.length as usize) };
            match crate::decode::OggOpusDecoder::open(slice) {
                Ok(mut dec) => {
                    let s = crate::decode::new_sound(dec.out_channels, 48000, dec.total_frames);
                    if s.is_null() {
                        decode_error_str = String::from("could not allocate Opus PCM buffer");
                    } else {
                        let pcm = unsafe { (*s).pcm };
                        let total = dec.total_frames;
                        let sr = dec.source_rate;
                        let start_frames = if initial_offset_s > 0.0 {
                            (initial_offset_s * 48000.0) as u32
                        } else {
                            0
                        };
                        // Flash voices need full buffer upfront; channels/video prime ~100 ms.
                        let prime_target = if job.voice >= CHANNELS + VIDEO_VOICES {
                            total
                        } else {
                            start_frames.saturating_add(4800).min(total)
                        };
                        match unsafe { dec.decode_into(pcm, prime_target) } {
                            Ok(mut more) => {
                                let prog = Arc::new(ProgressiveSound {
                                    sound: unsafe { sound_retain(s) },
                                    ready: AtomicU32::new(dec.written_frames()),
                                    done: AtomicBool::new(!more),
                                    cancelled: AtomicBool::new(false),
                                });
                                let (mut replaced, mut replaced_prog) = (ptr::null_mut(), None);
                                let mut attached = false;
                                guard = MIXER.lock().unwrap();
                                if guard.voices[job.voice].pending == job.token {
                                    let stamp = guard.active_now();
                                    let mut position =
                                        pending_position(&guard.voices[job.voice], stamp);
                                    if job.voice < CHANNELS
                                        && !job.looping
                                        && (job.stream
                                            || total < 48000
                                            || (position < 0.5
                                                && guard.voices[job.voice].paused_total == 0.0))
                                    {
                                        position = 0.0;
                                    }
                                    let retained = unsafe { sound_retain(s) };
                                    let res = start_voice(
                                        &mut guard,
                                        job.voice,
                                        retained,
                                        Some(Arc::clone(&prog)),
                                        sr,
                                        job.looping,
                                        job.loop_start,
                                        job.loop_end,
                                        position,
                                    );
                                    replaced = res.0;
                                    replaced_prog = res.1;
                                    attached = true;
                                }
                                drop(guard);
                                drop(replaced_prog);
                                unsafe {
                                    sound_release(replaced);
                                }

                                let mut ok = true;
                                if attached {
                                    while more && !prog.cancelled.load(Ordering::Relaxed) {
                                        let next_target =
                                            dec.written_frames().saturating_add(9600).min(total);
                                        match unsafe { dec.decode_into(pcm, next_target) } {
                                            Ok(m) => {
                                                more = m;
                                                prog.ready
                                                    .store(dec.written_frames(), Ordering::Release);
                                            }
                                            Err(e) => {
                                                ok = false;
                                                platform::log_info(&format!(
                                                    "progressive Opus decode error {}: {e}",
                                                    job.name
                                                ));
                                                break;
                                            }
                                        }
                                    }
                                    prog.ready.store(dec.written_frames(), Ordering::Release);
                                    prog.done.store(true, Ordering::Release);
                                    let written = dec.written_frames();
                                    if ok
                                        && !more
                                        && !prog.cancelled.load(Ordering::Relaxed)
                                        && written > 0
                                    {
                                        if written < total {
                                            let ch = unsafe { (*s).channels as usize };
                                            let tail_start = (written as usize) * ch;
                                            let tail_len = ((total - written) as usize) * ch;
                                            unsafe {
                                                ptr::write_bytes(pcm.add(tail_start), 0, tail_len);
                                            }
                                        }
                                        keep(&key, s, sr);
                                    }
                                }
                                drop(prog);
                                unsafe {
                                    sound_release(s);
                                }
                                guard = MIXER.lock().unwrap();
                                continue;
                            }
                            Err(e) => {
                                decode_error_str = e.to_owned();
                                unsafe {
                                    sound_release(s);
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    decode_error_str = e.to_owned();
                }
            }
        }

        if sound.is_null() {
            unsafe {
                if !job.bytes.is_null() && platform::call_is_wav(job.bytes, job.length as usize) {
                    sound = platform::call_decode_wav(job.bytes, job.length as usize);
                } else {
                    sound = platform::call_decode_media(
                        pack_fd,
                        job.offset,
                        job.length,
                        decode_error_buf.as_mut_ptr(),
                        decode_error_buf.len(),
                    );
                    if decode_error_buf[0] != 0 {
                        decode_error_str = CStr::from_ptr(decode_error_buf.as_ptr())
                            .to_string_lossy()
                            .into_owned();
                    }
                }
                if !sound.is_null() {
                    sound = platform::call_sound_source_bounds(
                        sound,
                        job.bytes,
                        job.length as usize,
                    );
                    if sound.is_null() {
                        decode_error_str =
                            String::from("could not restore source audio bounds");
                    }
                }
            }
            if sound.is_null() {
                platform::log_info(&format!("could not decode {}", job.name));
            } else {
                source_rate = unsafe { (*sound).rate };
                keep(&key, sound, source_rate);
            }
        }

        let (mut replaced, mut replaced_prog) = (ptr::null_mut(), None);
        guard = MIXER.lock().unwrap();
        if sound.is_null() && guard.voices[job.voice].pending == job.token {
            guard.fail(&decode_error_str, &job.name);
        }
        if !sound.is_null() && guard.voices[job.voice].pending == job.token {
            let stamp = guard.active_now();
            let mut position = pending_position(&guard.voices[job.voice], stamp);
            // Never chop off the opening syllables of streamed speech (sound playFile),
            // short one-shot cues (< 1 s), or unpaused non-looping channel SFX that
            // decoded within 0.5 s. Video/Flash clocks and loops retain elapsed time.
            let (s_frames, s_rate) = unsafe { ((*sound).frames, (*sound).rate) };
            if job.voice < CHANNELS
                && !job.looping
                && (job.stream
                    || s_frames < s_rate
                    || (position < 0.5 && guard.voices[job.voice].paused_total == 0.0))
            {
                position = 0.0;
            }
            let retained = unsafe { sound_retain(sound) };
            let res = start_voice(
                &mut guard,
                job.voice,
                retained,
                None,
                source_rate,
                job.looping,
                job.loop_start,
                job.loop_end,
                position,
            );
            replaced = res.0;
            replaced_prog = res.1;
        }
        drop(guard);

        drop(replaced_prog);
        unsafe {
            sound_release(replaced);
            sound_release(sound);
        }

        guard = MIXER.lock().unwrap();
    }
}

/// Plays pre-looked-up cached entries immediately; other sounds decode on the
/// worker pool. Called with `MIXER` locked.
#[allow(clippy::too_many_arguments)]
fn play_entry(
    state: &mut MixerState,
    v: usize,
    pack: *const pack_t,
    entry: *const pack_entry_t,
    name: &str,
    stream_entry: bool,
    looping: bool,
    loop_start: u32,
    loop_end: u32,
    offset: f64,
    hit: (*mut sound_t, u32),
) -> (*mut sound_t, Option<Arc<ProgressiveSound>>) {
    if !hit.0.is_null() {
        return start_voice(
            state, v, hit.0, None, hit.1, looping, loop_start, loop_end, offset,
        );
    }
    if state.jobs.len() == JOBS {
        state.fail("audio decode queue full", name);
        return (ptr::null_mut(), None);
    }
    state.tokens = state.tokens.wrapping_add(1);
    if state.tokens == 0 {
        state.tokens = 1;
    }
    let token = state.tokens;
    let stamp = state.active_now();
    let voice = &mut state.voices[v];
    voice.pending = token;
    voice.requested = stamp;
    voice.pending_at = stamp;
    voice.pending_offset = offset;
    let (bytes, base, entry_off, entry_len) = unsafe {
        (
            pack_data(pack, entry),
            (*pack).base,
            (*entry).offset,
            (*entry).length as u64,
        )
    };
    state.jobs.push(Job {
        voice: v,
        token,
        bytes,
        offset: base + entry_off,
        length: entry_len,
        looping,
        stream: stream_entry,
        loop_start,
        loop_end,
        name: name.to_owned(),
    });
    WAKE.notify_one();
    (ptr::null_mut(), None)
}

fn video_voice(state: &mut MixerState, sprite: c_uint, claim: bool) -> Option<usize> {
    for i in 0..VIDEO_VOICES {
        if state.video_sprite[i] == sprite {
            return Some(CHANNELS + i);
        }
    }
    if !claim {
        return None;
    }
    for i in 0..VIDEO_VOICES {
        if state.video_sprite[i] == 0 {
            state.video_sprite[i] = sprite;
            return Some(CHANNELS + i);
        }
    }
    None
}

// ---- Exported C-ABI API (mixer.h) ----

#[cfg(feature = "android-validation")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_validation_report(out: *mut c_char, capacity: usize) {
    if out.is_null() || capacity == 0 {
        return;
    }
    let state = MIXER.lock().unwrap();
    let rate = OUTPUT_RATE.load(Ordering::SeqCst);
    unsafe {
        libc::snprintf(
            out,
            capacity,
            c"{\"samples\":%llu,\"nonzero\":%llu,\"clipped\":%llu,\"energy\":%.12g,\"peak\":%.9g,\"rate\":%d,\"channels\":2}".as_ptr(),
            state.validation_samples as libc::c_ulonglong,
            state.validation_nonzero as libc::c_ulonglong,
            state.validation_clipped as libc::c_ulonglong,
            state.validation_energy,
            state.validation_peak,
            rate,
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_error(out: *mut c_char, capacity: usize) -> bool {
    if !HAS_FAILURE.load(Ordering::Acquire) {
        if !out.is_null() && capacity != 0 {
            unsafe { *out = 0 };
        }
        return false;
    }
    let state = MIXER.lock().unwrap();
    let failed = !state.failure.is_empty();
    unsafe {
        write_cstr(out, capacity, &state.failure);
    }
    failed
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_poll() {
    if DISCONNECTED.swap(false, Ordering::SeqCst) {
        close_output();
        open_output();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_suspend(on: bool) {
    // The callback outputs silence while held. It never advances voice
    // positions, and no UI thread waits for an AAudio control operation.
    let mut state = MIXER.lock().unwrap();
    if SUSPENDED.load(Ordering::SeqCst) != on {
        let stamp = platform::now();
        if on {
            state.suspended_at = stamp;
        } else {
            state.suspended_total += stamp - state.suspended_at;
        }
        SUSPENDED.store(on, Ordering::SeqCst);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_init(sounds: *const pack_t, streams: *const pack_t) {
    {
        let mut state = MIXER.lock().unwrap();
        #[cfg(feature = "android-validation")]
        {
            state.validation_samples = 0;
            state.validation_nonzero = 0;
            state.validation_clipped = 0;
            state.validation_energy = 0.0;
            state.validation_peak = 0.0;
        }
        state.failure.clear();
        HAS_FAILURE.store(false, Ordering::Release);
        SUSPENDED.store(false, Ordering::SeqCst);
        state.suspended_at = 0.0;
        state.suspended_total = 0.0;
        DISCONNECTED.store(false, Ordering::SeqCst);
        state.sound_pack = sounds;
        state.stream_pack = streams;
        for i in 0..VOICES {
            state.gains[i] = 1.0;
            state.voices[i].rate = 1.0;
        }
        state.stopping = false;

        let mut handles = WORKER_HANDLES.lock().unwrap();
        handles.clear();
        for _ in 0..WORKERS {
            if let Ok(h) = std::thread::Builder::new()
                .name("d64-audio".into())
                .spawn(decoder_loop)
            {
                handles.push(h);
            }
        }
        if handles.is_empty() {
            state.fail("could not start audio decoder", "worker");
        }
    }
    open_output();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_shutdown() {
    close_output();
    {
        let mut state = MIXER.lock().unwrap();
        state.stopping = true;
        state.jobs.clear();
        WAKE.notify_all();
    }
    let handles: Vec<JoinHandle<()>> = {
        let mut h = WORKER_HANDLES.lock().unwrap();
        core::mem::take(&mut *h)
    };
    for h in handles {
        let _ = h.join();
    }
    let mut to_release = Vec::new();
    let mut to_drop_prog = Vec::new();
    {
        let mut state = MIXER.lock().unwrap();
        for i in 0..VOICES {
            let (s, p) = stop_voice(&mut state, i);
            if !s.is_null() {
                to_release.push(s);
            }
            if let Some(p) = p {
                to_drop_prog.push(p);
            }
        }
        state.video_sprite = [0; VIDEO_VOICES];
        state.flash_ids = [0; FLASH_VOICES];
    }
    drop(to_drop_prog);
    {
        let mut cache = CACHE.lock().unwrap();
        for entry in cache.entries.drain(..) {
            to_release.push(entry.sound);
        }
        cache.clock = 0;
        cache.bytes = 0;
    }
    for s in to_release {
        unsafe {
            sound_release(s);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_play(
    channel: c_uint,
    name: *const c_char,
    looping: bool,
    loop_start: u32,
    loop_end: u32,
) {
    let ch = channel as usize;
    if ch >= CHANNELS {
        return;
    }
    let name_str = if name.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned())
    };
    let mut hit = name_str
        .as_deref()
        .map(|s| cached_with_rate(&cache_key_for(s, false)))
        .unwrap_or((ptr::null_mut(), 0));
    let (stopped, stopped_prog, replaced, replaced_prog);
    {
        let mut state = MIXER.lock().unwrap();
        let st = stop_voice(&mut state, ch);
        stopped = st.0;
        stopped_prog = st.1;
        let sound_pack = state.sound_pack;
        let entry = if !name.is_null() && !sound_pack.is_null() {
            unsafe { pack_find(sound_pack, name) }
        } else {
            ptr::null()
        };
        if !entry.is_null() {
            let n = name_str.as_deref().unwrap_or("");
            let rep = play_entry(
                &mut state,
                ch,
                sound_pack,
                entry,
                n,
                false,
                looping,
                loop_start,
                loop_end,
                0.0,
                hit,
            );
            replaced = rep.0;
            replaced_prog = rep.1;
            hit = (ptr::null_mut(), 0);
        } else {
            replaced = ptr::null_mut();
            replaced_prog = None;
            if let Some(n) = name_str.as_deref() {
                platform::log_info(&format!("missing sound {n}"));
                state.fail("missing sound", n);
            }
        }
    }
    drop(stopped_prog);
    drop(replaced_prog);
    unsafe {
        sound_release(stopped);
        sound_release(replaced);
        sound_release(hit.0);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_play_stream(channel: c_uint, name: *const c_char) -> u32 {
    let ch = channel as usize;
    if ch >= CHANNELS {
        return 0;
    }
    let name_str = if name.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned())
    };
    let mut hit = name_str
        .as_deref()
        .map(|s| cached_with_rate(&cache_key_for(s, true)))
        .unwrap_or((ptr::null_mut(), 0));
    let (stopped, stopped_prog, replaced, replaced_prog, extra);
    {
        let mut state = MIXER.lock().unwrap();
        let st = stop_voice(&mut state, ch);
        stopped = st.0;
        stopped_prog = st.1;
        let stream_pack = state.stream_pack;
        let entry = if !name.is_null() && !stream_pack.is_null() {
            unsafe { pack_find(stream_pack, name) }
        } else {
            ptr::null()
        };
        if !entry.is_null() {
            extra = unsafe { (*entry).extra };
            let n = name_str.as_deref().unwrap_or("");
            let rep = play_entry(
                &mut state,
                ch,
                stream_pack,
                entry,
                n,
                true,
                false,
                0,
                0,
                0.0,
                hit,
            );
            replaced = rep.0;
            replaced_prog = rep.1;
            hit = (ptr::null_mut(), 0);
        } else {
            extra = 0;
            replaced = ptr::null_mut();
            replaced_prog = None;
            if let Some(n) = name_str.as_deref() {
                platform::log_info(&format!("missing stream {n}"));
                state.fail("missing sound stream", n);
            }
        }
    }
    drop(stopped_prog);
    drop(replaced_prog);
    unsafe {
        sound_release(stopped);
        sound_release(replaced);
        sound_release(hit.0);
    }
    extra
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_pause(channel: c_uint, paused: bool) {
    let ch = channel as usize;
    if ch >= CHANNELS {
        return;
    }
    let mut state = MIXER.lock().unwrap();
    if !state.voices[ch].sound.is_null() || state.voices[ch].pending != 0 {
        pause_voice(&mut state, ch, paused);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_stop(channel: c_uint) {
    let ch = channel as usize;
    if ch >= CHANNELS {
        return;
    }
    let (old, old_prog) = {
        let mut state = MIXER.lock().unwrap();
        stop_voice(&mut state, ch)
    };
    drop(old_prog);
    unsafe {
        sound_release(old);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_break_loop(channel: c_uint) {
    let ch = channel as usize;
    if ch >= CHANNELS {
        return;
    }
    let mut state = MIXER.lock().unwrap();
    let now_active = state.active_now();
    let voice = &mut state.voices[ch];
    if voice.pending != 0 && voice.release_offset < 0.0 {
        let base = if voice.paused {
            voice.paused_at
        } else {
            now_active
        };
        voice.release_offset = (base - voice.requested - voice.paused_total).max(0.0);
    }
    if !voice.sound.is_null() && voice.looping {
        if voice.position >= voice.loop_end && voice.loop_end > voice.loop_start {
            voice.position = voice.loop_start
                + (voice.position - voice.loop_start) % (voice.loop_end - voice.loop_start);
        }
        voice.looping = false;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_position_ms(channel: c_uint) -> i32 {
    let ch = channel as usize;
    if ch >= CHANNELS {
        return -1;
    }
    let mut latency = 0.0;
    let mut have_ts = false;
    let s = STREAM.load(Ordering::SeqCst);
    let out_rate = OUTPUT_RATE.load(Ordering::SeqCst);
    if !s.is_null() && out_rate > 0 {
        unsafe {
            let mut ts_frame = 0i64;
            let mut ts_ns = 0i64;
            have_ts =
                platform::stream_get_timestamp(s, libc::CLOCK_MONOTONIC, &mut ts_frame, &mut ts_ns)
                    == AAUDIO_OK;
            let written = platform::stream_get_frames_written(s);
            let buf = platform::stream_get_buffer_size_in_frames(s);
            latency = audio_output_latency_s(
                written,
                ts_frame,
                ts_ns,
                platform::now(),
                out_rate,
                buf,
                have_ts,
            );
        }
    }
    let state = MIXER.lock().unwrap();
    let voice = &state.voices[ch];
    let sound_rate = if voice.sound.is_null() {
        0
    } else {
        unsafe { (*voice.sound).rate }
    };
    // When AAudio provides hardware presentation timestamps, `latency = written_at - now`
    // already shrinks as `now` advances; adding `(now - rendered_at)` on top would
    // double-count inter-burst elapsed time. Only interpolate in the constant-buffer fallback.
    let interp_anchor = if have_ts { 0.0 } else { voice.rendered_at };
    audio_presented_ms(
        voice.position,
        sound_rate,
        voice.rate,
        interp_anchor,
        state.active_now(),
        latency,
        voice.paused || SUSPENDED.load(Ordering::SeqCst),
        voice.pending != 0,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_gain(channel: c_uint, gain: f32) {
    let ch = channel as usize;
    let mut state = MIXER.lock().unwrap();
    if ch < CHANNELS {
        state.gains[ch] = gain;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_volume(volume: f32) {
    store_master(volume);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_stop_all() {
    let mut to_release = Vec::new();
    let mut to_drop_prog = Vec::new();
    {
        let mut state = MIXER.lock().unwrap();
        for i in 0..VOICES {
            let (s, p) = stop_voice(&mut state, i);
            if !s.is_null() {
                to_release.push(s);
            }
            if let Some(p) = p {
                to_drop_prog.push(p);
            }
        }
        state.video_sprite = [0; VIDEO_VOICES];
        state.flash_ids = [0; FLASH_VOICES];
    }
    drop(to_drop_prog);
    for s in to_release {
        unsafe {
            sound_release(s);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_duration(name: *const c_char) -> f64 {
    if name.is_null() {
        return 0.0;
    }
    let sound_pack = MIXER.lock().unwrap().sound_pack;
    if sound_pack.is_null() {
        return 0.0;
    }
    unsafe {
        let entry = pack_find(sound_pack, name);
        if entry.is_null() {
            0.0
        } else {
            wav_duration(pack_data(sound_pack, entry), (*entry).length as usize)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_play_video(sprite: c_uint, name: *const c_char, offset: f64) {
    let name_str = if name.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned())
    };
    let mut hit = name_str
        .as_deref()
        .map(|s| cached_with_rate(&cache_key_for(s, false)))
        .unwrap_or((ptr::null_mut(), 0));
    let mut stopped = ptr::null_mut();
    let mut stopped_prog = None;
    let mut replaced = ptr::null_mut();
    let mut replaced_prog = None;
    {
        let mut state = MIXER.lock().unwrap();
        let v = video_voice(&mut state, sprite, true);
        let sound_pack = state.sound_pack;
        let entry = if !name.is_null() && !sound_pack.is_null() {
            unsafe { pack_find(sound_pack, name) }
        } else {
            ptr::null()
        };
        if let Some(idx) = v {
            let st = stop_voice(&mut state, idx);
            stopped = st.0;
            stopped_prog = st.1;
            if !entry.is_null() {
                let n = name_str.as_deref().unwrap_or("");
                let rep = play_entry(
                    &mut state,
                    idx,
                    sound_pack,
                    entry,
                    n,
                    false,
                    false,
                    0,
                    0,
                    offset,
                    hit,
                );
                replaced = rep.0;
                replaced_prog = rep.1;
                hit = (ptr::null_mut(), 0);
            }
        }
    }
    drop(stopped_prog);
    drop(replaced_prog);
    unsafe {
        sound_release(stopped);
        sound_release(replaced);
        sound_release(hit.0);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_video_rate(sprite: c_uint, rate: f64, gain: f32) {
    let mut state = MIXER.lock().unwrap();
    if let Some(v) = video_voice(&mut state, sprite, false) {
        if state.voices[v].pending != 0 {
            let stamp = state.active_now();
            let pos = pending_position(&state.voices[v], stamp);
            state.voices[v].pending_offset = pos;
            state.voices[v].pending_at = stamp;
        }
        state.voices[v].rate = if rate > 0.0 { rate } else { 1.0 };
        state.gains[v] = gain;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_stop_video(sprite: c_uint) {
    let (old, old_prog) = {
        let mut state = MIXER.lock().unwrap();
        if let Some(v) = video_voice(&mut state, sprite, false) {
            let s = stop_voice(&mut state, v);
            state.video_sprite[v - CHANNELS] = 0;
            s
        } else {
            (ptr::null_mut(), None)
        }
    };
    drop(old_prog);
    unsafe {
        sound_release(old);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn audio_flash_update(id: u32, request: *const dg_flash_audio_t) {
    let mut stopped = ptr::null_mut();
    let mut stopped_prog = None;
    let mut replaced = ptr::null_mut();
    let mut replaced_prog = None;

    // Fast path: if `request` is non-null and `id` is already an active Flash voice,
    // update it in place without allocating an asset String or locking CACHE.
    let mut need_fresh = false;
    {
        let mut state = MIXER.lock().unwrap();
        let slot = state.flash_ids.iter().position(|&x| x == id);
        if request.is_null() {
            if let Some(s) = slot {
                let st = stop_voice(&mut state, CHANNELS + VIDEO_VOICES + s);
                stopped = st.0;
                stopped_prog = st.1;
                state.flash_ids[s] = 0;
            }
        } else if let Some(s) = slot {
            let index = CHANNELS + VIDEO_VOICES + s;
            unsafe {
                state.gains[index] = (*request).gain;
                pause_voice(&mut state, index, (*request).paused);
            }
        } else {
            need_fresh = true;
        }
    }

    if !need_fresh {
        drop(stopped_prog);
        unsafe {
            sound_release(stopped);
        }
        return;
    }

    let asset_info: Option<(String, *const c_char)> = unsafe {
        if !request.is_null() && !(*request).sound.is_null() && !(*(*request).sound).asset.is_null()
        {
            let ptr = (*(*request).sound).asset;
            Some((CStr::from_ptr(ptr).to_string_lossy().into_owned(), ptr))
        } else {
            None
        }
    };
    let mut hit = asset_info
        .as_ref()
        .map(|(s, _)| cached_with_rate(&cache_key_for(s, false)))
        .unwrap_or((ptr::null_mut(), 0));

    {
        let mut state = MIXER.lock().unwrap();
        let mut slot = state.flash_ids.iter().position(|&x| x == id);
        let fresh = slot.is_none();
        if fresh {
            slot = state.flash_ids.iter().position(|&x| x == 0);
        }
        if let Some(s) = slot {
            let index = CHANNELS + VIDEO_VOICES + s;
            let mut ok = true;
            if fresh {
                    let sound_pack = state.sound_pack;
                    let (asset_name, asset_ptr) = match &asset_info {
                        Some((n, p)) => (n.as_str(), *p),
                        None => ("", ptr::null()),
                    };
                    let entry = if !sound_pack.is_null() && !asset_ptr.is_null() {
                        unsafe { pack_find(sound_pack, asset_ptr) }
                    } else {
                        ptr::null()
                    };
                    if entry.is_null() {
                        state.fail("missing Flash event sound", asset_name);
                        ok = false;
                    } else {
                        let st = stop_voice(&mut state, index);
                        stopped = st.0;
                        stopped_prog = st.1;
                        state.flash_ids[s] = id;
                        unsafe {
                            let req = &*request;
                            let snd = &*req.sound;
                            let voice = &mut state.voices[index];
                            voice.flash = true;
                            voice.flash_rate = snd.rate;
                            voice.flash_start = req.start_sample;
                            voice.flash_end = req.end_sample;
                            voice.flash_loops = req.loops;
                            if !req.event.is_null() {
                                voice.event = *req.event;
                                voice.event.envelopes = ptr::null();
                                let cnt = voice.event.envelope_count as usize;
                                if cnt != 0 && !(*req.event).envelopes.is_null() {
                                    voice.envelopes = core::slice::from_raw_parts(
                                        (*req.event).envelopes,
                                        cnt,
                                    )
                                    .to_vec();
                                }
                            }
                            let offset = if snd.rate != 0 {
                                (req.position as f64) / (snd.rate as f64)
                            } else {
                                0.0
                            };
                            let rep = play_entry(
                                &mut state,
                                index,
                                sound_pack,
                                entry,
                                asset_name,
                                false,
                                false,
                                0,
                                0,
                                offset,
                                hit,
                            );
                            replaced = rep.0;
                            replaced_prog = rep.1;
                            hit = (ptr::null_mut(), 0);
                        }
                    }
                }
                if ok {
                    unsafe {
                        state.gains[index] = (*request).gain;
                        pause_voice(&mut state, index, (*request).paused);
                    }
                }
            } else {
                state.fail("concurrent Flash event sound capacity exceeded", "");
            }
    }
    drop(stopped_prog);
    drop(replaced_prog);
    unsafe {
        sound_release(stopped);
        sound_release(replaced);
        sound_release(hit.0);
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use core::mem::size_of;
    use std::sync::atomic::AtomicUsize;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    // ---- test_audio_release.c assertions ----

    #[test]
    fn pending_decode_release_latency_and_presented_position() {
        let p = audio_start_position(600, 60, true, 120, 360, 7.25, -1.0);
        assert!(p.looping && p.position == 195.0);
        let p = audio_start_position(600, 60, true, 120, 360, 8.25, 7.25);
        assert!(!p.looping && p.position == 255.0);
        let p = audio_start_position(600, 60, true, 120, 360, 14.0, 7.25);
        assert!(!p.looping && p.position == 600.0);
        let p = audio_start_position(600, 60, true, 120, 360, 1.5, 0.5);
        assert!(!p.looping && p.position == 90.0);
        let p = audio_start_position(600, 60, true, 0, 0, 12.0, 11.0);
        assert!(!p.looping && p.position == 120.0 && p.loop_start == 0.0 && p.loop_end == 600.0);
        let p = audio_start_position(600, 60, true, 120, 1000, 10.5, -1.0);
        assert!(p.looping && p.position == 150.0 && p.loop_end == 600.0);
        let p = audio_start_position(600, 60, false, 120, 360, 8.25, 7.25);
        assert!(!p.looping && p.position == 495.0);

        // Output pipeline latency from AAudio timestamps and buffer fallback.
        let lat = audio_output_latency_s(4800, 2400, 1_000_000_000, 1.020, 48000, 384, true);
        assert!(lat > 0.029 && lat < 0.031);
        let fallback = audio_output_latency_s(0, 0, 0, 1.0, 48000, 960, false);
        assert!(fallback > 0.019 && fallback < 0.021);
        assert_eq!(
            audio_output_latency_s(96000, 0, 0, 0.0, 48000, 384, true),
            0.5
        );

        // Presented playback position holds at 0 while decoding or inside initial pipeline delay.
        assert_eq!(audio_presented_ms(0.0, 0, 1.0, 0.0, 1.0, 0.030, false, true), 0);
        assert_eq!(audio_presented_ms(0.0, 0, 1.0, 0.0, 1.0, 0.030, false, false), -1);
        assert_eq!(audio_presented_ms(480.0, 48000, 1.0, 1.0, 1.0, 0.030, false, false), 0);
        let ms = audio_presented_ms(24000.0, 48000, 1.0, 1.0, 1.010, 0.030, false, false);
        assert!((479..=481).contains(&ms));
        let paused_ms = audio_presented_ms(24000.0, 48000, 1.0, 1.0, 1.050, 0.030, true, false);
        assert!((469..=471).contains(&paused_ms));
    }

    // ---- test_android_mixer.c & test_android_validation_audio.c assertions ----

    static FAKE_STAMP: Mutex<f64> = Mutex::new(0.0);
    static TRIAL: AtomicUsize = AtomicUsize::new(0);

    fn fake_now() -> f64 {
        *FAKE_STAMP.lock().unwrap()
    }

    fn set_stamp(v: f64) {
        *FAKE_STAMP.lock().unwrap() = v;
    }

    fn alloc_test_sound(rate: u32, channels: u32, frames: u32, sample: i16) -> *mut sound_t {
        unsafe {
            let s = libc::calloc(1, size_of::<sound_t>()) as *mut sound_t;
            assert!(!s.is_null());
            let pcm = libc::calloc((frames as usize) * (channels as usize), size_of::<i16>())
                as *mut i16;
            assert!(!pcm.is_null());
            for i in 0..(frames as usize) * (channels as usize) {
                *pcm.add(i) = sample;
            }
            (*s).rate = rate;
            (*s).channels = channels;
            (*s).frames = frames;
            (*s).pcm = pcm;
            (*s).references = AtomicI32::new(1);
            s
        }
    }

    unsafe fn mock_is_wav(_: *const u8, _: usize) -> bool {
        false
    }
    unsafe fn mock_decode_wav(_: *const u8, _: usize) -> *mut sound_t {
        ptr::null_mut()
    }
    unsafe fn mock_source_bounds(s: *mut sound_t, _: *const u8, _: usize) -> *mut sound_t {
        s
    }
    unsafe fn mock_decode_media(
        _: c_int,
        _: u64,
        _: u64,
        _: *mut c_char,
        _: usize,
    ) -> *mut sound_t {
        let trial = TRIAL.load(Ordering::SeqCst);
        unsafe {
            match trial {
                0 => {
                    audio_suspend(true);
                    set_stamp(30.0);
                }
                1 => {
                    set_stamp(1.0);
                    audio_pause(0, true);
                    audio_suspend(true);
                    set_stamp(31.0);
                    audio_suspend(false);
                    set_stamp(33.0);
                    audio_pause(0, false);
                    set_stamp(34.0);
                }
                2 => {
                    set_stamp(2.0);
                    MIXER.lock().unwrap().video_sprite[0] = 19;
                    audio_video_rate(19, 2.0, 1.0);
                    set_stamp(3.0);
                    audio_suspend(true);
                    set_stamp(33.0);
                    audio_suspend(false);
                    set_stamp(34.0);
                }
                3 => {
                    audio_stop(0);
                    set_stamp(30.0);
                }
                4 => set_stamp(10.0),
                5 => set_stamp(0.6),
                6 => set_stamp(0.2),
                _ => {}
            }
        }
        MIXER.lock().unwrap().stopping = true;
        let frames = match trial {
            4 => 10,
            6 => 10 * 100,
            0 => 5 * 100,
            _ => 60 * 100,
        };
        alloc_test_sound(100, 1, frames, 10000)
    }

    fn reset_mixer_and_cache() {
        STREAM.store(ptr::null_mut(), Ordering::SeqCst);
        SUSPENDED.store(false, Ordering::SeqCst);
        DISCONNECTED.store(false, Ordering::SeqCst);
        store_master(1.0);
        let mut to_release = Vec::new();
        let mut to_drop_prog = Vec::new();
        {
            let mut state = MIXER.lock().unwrap();
            for i in 0..VOICES {
                let (s, p) = stop_voice(&mut state, i);
                if !s.is_null() {
                    to_release.push(s);
                }
                if let Some(p) = p {
                    to_drop_prog.push(p);
                }
                state.voices[i] = Voice::default();
                state.gains[i] = 1.0;
            }
            state.jobs.clear();
            state.video_sprite = [0; VIDEO_VOICES];
            state.flash_ids = [0; FLASH_VOICES];
            state.suspended_at = 0.0;
            state.suspended_total = 0.0;
            state.stopping = false;
            state.failure.clear();
        HAS_FAILURE.store(false, Ordering::Release);
            #[cfg(feature = "android-validation")]
            {
                state.validation_samples = 0;
                state.validation_nonzero = 0;
                state.validation_clipped = 0;
                state.validation_energy = 0.0;
                state.validation_peak = 0.0;
            }
        }
        {
            let mut cache = CACHE.lock().unwrap();
            for e in cache.entries.drain(..) {
                to_release.push(e.sound);
            }
            cache.clock = 0;
            cache.bytes = 0;
        }
        for s in to_release {
            unsafe {
                sound_release(s);
            }
        }
    }

    #[test]
    fn mixer_pending_decode_priority_limiter_and_validation() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset_mixer_and_cache();

        platform::set_clock_shim(Some(fake_now));
        platform::set_decode_shims(Some(platform::DecodeShims {
            is_wav: mock_is_wav,
            decode_wav: mock_decode_wav,
            decode_media: mock_decode_media,
            sound_source_bounds: mock_source_bounds,
        }));

        let pack = pack_t {
            asset: ptr::null_mut(),
            fd: 1,
            base: 0,
            blob: ptr::null(),
            bytes: 0,
            entries: ptr::null_mut(),
            count: 0,
            names: ptr::null_mut(),
        };
        {
            let mut state = MIXER.lock().unwrap();
            state.sound_pack = &pack;
            state.stream_pack = &pack;
        }
        OUTPUT_RATE.store(100, Ordering::SeqCst);

        for trial in 0..7usize {
            TRIAL.store(trial, Ordering::SeqCst);
            set_stamp(0.0);
            let v = if trial == 2 { CHANNELS } else { 0 };
            {
                let mut state = MIXER.lock().unwrap();
                state.stopping = false;
                state.suspended_total = 0.0;
                state.suspended_at = 0.0;
                SUSPENDED.store(false, Ordering::SeqCst);
                state.voices[v] = Voice {
                    pending: 1,
                    rate: 1.0,
                    release_offset: -1.0,
                    ..Voice::default()
                };
                state.gains[v] = 1.0;
                state.jobs.clear();
                state.jobs.push(Job {
                    voice: v,
                    token: 1,
                    bytes: ptr::null(),
                    offset: 0,
                    length: 0,
                    looping: false,
                    stream: trial == 5,
                    loop_start: 0,
                    loop_end: 0,
                    name: String::from("pending.opus"),
                });
            }

            decoder_loop();

            if trial == 3 {
                assert!(MIXER.lock().unwrap().voices[v].sound.is_null());
            } else {
                {
                    let state = MIXER.lock().unwrap();
                    assert!(!state.voices[v].sound.is_null());
                    let expected_pos = match trial {
                        0 | 4 | 5 | 6 => 0.0,
                        1 => 200.0,
                        _ => 600.0,
                    };
                    assert_eq!(state.voices[v].position, expected_pos, "trial={trial}");
                }
                if trial == 5 {
                    let hit = cached("stream:pending.opus");
                    assert!(!hit.is_null());
                    unsafe {
                        sound_release(hit);
                    }
                }
                if trial == 0 {
                    let mut out = [0.0f32; 20];
                    unsafe {
                        render(ptr::null_mut(), ptr::null_mut(), out.as_mut_ptr().cast(), 10);
                    }
                    assert!(out.iter().all(|&x| x == 0.0));
                    assert_eq!(MIXER.lock().unwrap().voices[v].position, 0.0);
                    unsafe {
                        audio_suspend(false);
                        render(ptr::null_mut(), ptr::null_mut(), out.as_mut_ptr().cast(), 10);
                    }
                    assert!(out[0] > 0.3);
                    assert_eq!(MIXER.lock().unwrap().voices[v].position, 10.0);
                    assert_eq!(unsafe { audio_position_ms(0) }, 100);
                }
            }

            reset_mixer_and_cache();
            assert_eq!(unsafe { audio_position_ms(0) }, -1);
            {
                let mut state = MIXER.lock().unwrap();
                state.sound_pack = &pack;
                state.stream_pack = &pack;
            }
        }

        // Priority scheduling: non-looping thunder runs ahead of looping atmo; stale dropped.
        {
            let mut state = MIXER.lock().unwrap();
            state.voices[7].pending = 10;
            state.voices[1].pending = 11;
            state.voices[0].pending = 99;
            state.jobs.push(Job {
                voice: 7,
                token: 10,
                bytes: ptr::null(),
                offset: 0,
                length: 377393,
                looping: true,
                stream: false,
                loop_start: 0,
                loop_end: 0,
                name: String::from("atmo"),
            });
            state.jobs.push(Job {
                voice: 0,
                token: 12,
                bytes: ptr::null(),
                offset: 0,
                length: 1000,
                looping: false,
                stream: false,
                loop_start: 0,
                loop_end: 0,
                name: String::from("stale"),
            });
            state.jobs.push(Job {
                voice: 1,
                token: 11,
                bytes: ptr::null(),
                offset: 0,
                length: 110885,
                looping: false,
                stream: false,
                loop_start: 0,
                loop_end: 0,
                name: String::from("thunder"),
            });
            let first = take_job(&mut state).unwrap();
            assert_eq!(first.name, "thunder");
            let second = take_job(&mut state).unwrap();
            assert_eq!(second.name, "atmo");
            assert!(take_job(&mut state).is_none());
            state.voices[7].pending = 0;
            state.voices[1].pending = 0;
            state.voices[0].pending = 0;
        }

        // Soft-knee limiter prevents hard clipping when loud voices sum > 1.0.
        {
            let loud0 = alloc_test_sound(100, 1, 10, 32767);
            let loud1 = alloc_test_sound(100, 1, 10, 32767);
            {
                let mut state = MIXER.lock().unwrap();
                state.voices[0].sound = loud0;
                state.voices[0].rate = 1.0;
                state.voices[1].sound = loud1;
                state.voices[1].rate = 1.0;
                state.gains[0] = 1.0;
                state.gains[1] = 1.0;
            }
            let mut mixed = [0.0f32; 20];
            unsafe {
                render(ptr::null_mut(), ptr::null_mut(), mixed.as_mut_ptr().cast(), 10);
            }
            assert!(mixed[0] > 0.9 && mixed[0] < 1.0);
        }

        // Validation probe assertions (test_android_validation_audio.c) when enabled.
        #[cfg(feature = "android-validation")]
        {
            reset_mixer_and_cache();
            let mut output = [0.0f32; 20];
            unsafe {
                render(ptr::null_mut(), ptr::null_mut(), output.as_mut_ptr().cast(), 10);
            }
            {
                let state = MIXER.lock().unwrap();
                assert_eq!(state.validation_samples, 20);
                assert_eq!(state.validation_nonzero, 0);
                assert_eq!(state.validation_energy, 0.0);
            }

            let impulse = alloc_test_sound(OUTPUT_RATE.load(Ordering::SeqCst) as u32, 1, 1, 16384);
            {
                let mut state = MIXER.lock().unwrap();
                state.voices[0].sound = impulse;
                state.voices[0].rate = 1.0;
                state.gains[0] = 1.0;
            }
            store_master(1.0);
            unsafe {
                render(ptr::null_mut(), ptr::null_mut(), output.as_mut_ptr().cast(), 10);
            }
            {
                let state = MIXER.lock().unwrap();
                assert_eq!(state.validation_samples, 40);
                assert_eq!(state.validation_nonzero, 2);
                assert_eq!(state.validation_energy, 0.5);
                assert_eq!(state.validation_peak, 0.5);
            }
            let mut report = [0 as c_char; 512];
            unsafe {
                audio_validation_report(report.as_mut_ptr(), report.len());
                let text = CStr::from_ptr(report.as_ptr()).to_str().unwrap();
                assert!(text.contains("\"nonzero\":2"), "report={text}");
                assert!(text.contains("\"energy\":0.5"), "report={text}");
            }
        }

        reset_mixer_and_cache();
        platform::set_clock_shim(None);
        platform::set_decode_shims(None);
    }

    // ---- test_android_audio_output.c assertions ----

    struct AAudioMockState {
        mode: u32,
        closed: u32,
        deleted: u32,
        perf_requested: i32,
        sharing_requested: i32,
        buffer_size_set: i32,
    }

    static AAUDIO_MOCK: Mutex<AAudioMockState> = Mutex::new(AAudioMockState {
        mode: 0,
        closed: 0,
        deleted: 0,
        perf_requested: 0,
        sharing_requested: 0,
        buffer_size_set: 0,
    });

    const FAKE_BUILDER: *mut AAudioStreamBuilder = 0x4000 as *mut AAudioStreamBuilder;
    const FAKE_DEVICE: *mut AAudioStream = 0x5000 as *mut AAudioStream;

    unsafe fn mock_create_builder(out: *mut *mut AAudioStreamBuilder) -> aaudio_result_t {
        let mode = AAUDIO_MOCK.lock().unwrap().mode;
        unsafe {
            *out = if mode == 1 { ptr::null_mut() } else { FAKE_BUILDER };
        }
        if mode == 1 { -1 } else { AAUDIO_OK }
    }
    unsafe fn mock_set_sharing(_: *mut AAudioStreamBuilder, m: i32) {
        AAUDIO_MOCK.lock().unwrap().sharing_requested = m;
    }
    unsafe fn mock_set_perf(_: *mut AAudioStreamBuilder, m: i32) {
        AAUDIO_MOCK.lock().unwrap().perf_requested = m;
    }
    unsafe fn mock_open_stream(
        _: *mut AAudioStreamBuilder,
        out: *mut *mut AAudioStream,
    ) -> aaudio_result_t {
        let mode = AAUDIO_MOCK.lock().unwrap().mode;
        unsafe {
            *out = if mode == 2 { ptr::null_mut() } else { FAKE_DEVICE };
        }
        if mode == 2 { -2 } else { AAUDIO_OK }
    }
    unsafe fn mock_get_rate(_: *mut AAudioStream) -> i32 {
        if AAUDIO_MOCK.lock().unwrap().mode == 3 {
            0
        } else {
            48000
        }
    }
    unsafe fn mock_get_perf(_: *mut AAudioStream) -> i32 {
        AAUDIO_MOCK.lock().unwrap().perf_requested
    }
    unsafe fn mock_get_burst(_: *mut AAudioStream) -> i32 {
        192
    }
    unsafe fn mock_get_cap(_: *mut AAudioStream) -> i32 {
        1920
    }
    unsafe fn mock_set_buf(_: *mut AAudioStream, n: i32) -> aaudio_result_t {
        AAUDIO_MOCK.lock().unwrap().buffer_size_set = n;
        n
    }
    unsafe fn mock_get_buf(_: *mut AAudioStream) -> i32 {
        let b = AAUDIO_MOCK.lock().unwrap().buffer_size_set;
        if b != 0 { b } else { 384 }
    }
    unsafe fn mock_request_start(_: *mut AAudioStream) -> aaudio_result_t {
        if AAUDIO_MOCK.lock().unwrap().mode == 4 {
            -4
        } else {
            AAUDIO_OK
        }
    }
    unsafe fn mock_close(s: *mut AAudioStream) -> aaudio_result_t {
        assert_eq!(s, FAKE_DEVICE);
        AAUDIO_MOCK.lock().unwrap().closed += 1;
        AAUDIO_OK
    }
    unsafe fn mock_delete_builder(b: *mut AAudioStreamBuilder) -> aaudio_result_t {
        assert_eq!(b, FAKE_BUILDER);
        AAUDIO_MOCK.lock().unwrap().deleted += 1;
        AAUDIO_OK
    }

    #[test]
    fn aaudio_output_failures_and_low_latency_setup() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset_mixer_and_cache();

        platform::set_aaudio_shims(Some(platform::AAudioShims {
            create_stream_builder: mock_create_builder,
            builder_set_sharing_mode: mock_set_sharing,
            builder_set_performance_mode: mock_set_perf,
            builder_open_stream: mock_open_stream,
            builder_delete: mock_delete_builder,
            stream_get_sample_rate: mock_get_rate,
            stream_get_performance_mode: mock_get_perf,
            stream_get_frames_per_burst: mock_get_burst,
            stream_get_buffer_capacity_in_frames: mock_get_cap,
            stream_set_buffer_size_in_frames: mock_set_buf,
            stream_get_buffer_size_in_frames: mock_get_buf,
            stream_request_start: mock_request_start,
            stream_close: mock_close,
            ..platform::AAudioShims::default()
        }));

        let expected = ["", "create", "open", "sample rate", "start"];
        for mode in 0..=4u32 {
            MIXER.lock().unwrap().failure.clear();
            HAS_FAILURE.store(false, Ordering::Release);
            STREAM.store(ptr::null_mut(), Ordering::SeqCst);
            *AAUDIO_MOCK.lock().unwrap() = AAudioMockState {
                mode,
                closed: 0,
                deleted: 0,
                perf_requested: 0,
                sharing_requested: 0,
                buffer_size_set: 0,
            };

            open_output();

            let mut error = [0 as c_char; 512];
            let has_err = unsafe { audio_error(error.as_mut_ptr(), error.len()) };
            let err_str = unsafe { CStr::from_ptr(error.as_ptr()) }.to_str().unwrap();
            assert_eq!(has_err, mode != 0);
            assert!(
                err_str.contains(expected[mode as usize]),
                "mode={mode} err={err_str:?}"
            );
            assert_eq!(!STREAM.load(Ordering::SeqCst).is_null(), mode == 0);
            let st = AAUDIO_MOCK.lock().unwrap();
            assert_eq!(st.deleted, u32::from(mode != 1));
            assert_eq!(st.closed, u32::from(mode == 3 || mode == 4));
            if mode == 0 {
                assert_eq!(st.sharing_requested, AAUDIO_SHARING_MODE_SHARED);
                assert_eq!(st.perf_requested, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
                assert_eq!(st.buffer_size_set, 384);
            }
        }

        STREAM.store(ptr::null_mut(), Ordering::SeqCst);
        platform::set_aaudio_shims(None);
    }

    #[test]
    fn hardware_timestamp_position_does_not_double_count_inter_burst_time() {
        let _guard = TEST_LOCK.lock().unwrap();
        reset_mixer_and_cache();

        static FAKE_NOW_MS: AtomicI32 = AtomicI32::new(10_000);
        fn fake_now() -> f64 {
            f64::from(FAKE_NOW_MS.load(Ordering::SeqCst)) / 1000.0
        }
        unsafe fn fake_ts(
            _s: *mut AAudioStream,
            _clock: libc::clockid_t,
            frame: *mut i64,
            ns: *mut i64,
        ) -> aaudio_result_t {
            unsafe {
                *frame = 48_000;
                *ns = 10_000_000_000; // 10.000 s
            }
            AAUDIO_OK
        }
        unsafe fn fake_written(_s: *mut AAudioStream) -> i64 {
            // 1920 frames (40 ms) ahead of frame 48_000 => written_at = 10.040 s
            49_920
        }
        unsafe fn fake_buf(_s: *mut AAudioStream) -> i32 {
            1920
        }

        platform::set_clock_shim(Some(fake_now));
        platform::set_aaudio_shims(Some(platform::AAudioShims {
            stream_get_timestamp: fake_ts,
            stream_get_frames_written: fake_written,
            stream_get_buffer_size_in_frames: fake_buf,
            ..platform::AAudioShims::default()
        }));

        let s = alloc_test_sound(48_000, 1, 96_000, 0);
        OUTPUT_RATE.store(48_000, Ordering::SeqCst);
        STREAM.store(1usize as *mut AAudioStream, Ordering::SeqCst);
        {
            let mut state = MIXER.lock().unwrap();
            state.voices[0].sound = s;
            state.voices[0].position = 48_000.0; // mixed up to 1.000 s
            state.voices[0].rate = 1.0;
            state.voices[0].rendered_at = 10.000;
        }

        // At t = 10.000 s: latency = 40 ms => presented = 960 ms.
        FAKE_NOW_MS.store(10_000, Ordering::SeqCst);
        let p0 = unsafe { audio_position_ms(0) };
        assert!((p0 - 960).abs() <= 1, "at t=10.000 expected 960ms, got {p0}");

        // 20 ms later (t = 10.020 s, before next burst): must advance by +20 ms (to 980 ms),
        // NOT +40 ms (which happened when interp_s double-counted against hardware timestamp latency).
        FAKE_NOW_MS.store(10_020, Ordering::SeqCst);
        let p1 = unsafe { audio_position_ms(0) };
        assert!((p1 - 980).abs() <= 1, "at t=10.020 expected 980ms, got {p1}");

        reset_mixer_and_cache();
        platform::set_aaudio_shims(None);
        platform::set_clock_shim(None);
    }
}
