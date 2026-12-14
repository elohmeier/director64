//! Audio decoding for the Android TV host: WAV, Ogg Opus source-grid metadata,
//! and MediaCodec (`AMediaExtractor` / `AMediaCodec` / `AMediaFormat`) decoding.
//!
//! C-ABI compatible with `platforms/android/jni/decode.h` and
//! `platforms/android/jni/opus_source.h`.

#![allow(non_camel_case_types)]

use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
use core::mem::size_of;
use core::ptr;
use core::sync::atomic::{AtomicI32, Ordering};

/// Decoded sound buffer: 16-bit signed PCM, interleaved, one or two channels.
///
/// Layout matches `sound_t` in `platforms/android/jni/decode.h`. Allocated via
/// `libc::calloc`/`libc::malloc` so C and Rust callers share identical lifetime
/// semantics.
#[repr(C)]
pub struct sound_t {
    pub pcm: *mut i16,
    pub frames: u32,
    pub channels: c_uint,
    pub rate: c_uint,
    pub references: AtomicI32,
}

pub type media_status_t = c_int;

#[repr(C)]
pub struct AMediaCodec {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct AMediaExtractor {
    _unused: [u8; 0],
}

#[repr(C)]
pub struct AMediaFormat {
    _unused: [u8; 0],
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct AMediaCodecBufferInfo {
    pub offset: i32,
    pub size: i32,
    pub presentation_time_us: i64,
    pub flags: u32,
}

pub const AMEDIA_OK: media_status_t = 0;
pub const AMEDIACODEC_INFO_TRY_AGAIN_LATER: isize = -1;
pub const AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
pub const AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;
pub const AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM: u32 = 4;

#[cfg(target_os = "android")]
const ANDROID_LOG_INFO: c_int = 4;

// ---- NDK MediaCodec / MediaExtractor / MediaFormat bindings ----

#[cfg(target_os = "android")]
mod ndk {
    use super::*;

    #[link(name = "log")]
    unsafe extern "C" {
        fn __android_log_print(
            prio: c_int,
            tag: *const c_char,
            fmt: *const c_char,
            ...
        ) -> c_int;
    }

    #[link(name = "mediandk")]
    unsafe extern "C" {
        static AMEDIAFORMAT_KEY_MIME: *const c_char;
        static AMEDIAFORMAT_KEY_CHANNEL_COUNT: *const c_char;
        static AMEDIAFORMAT_KEY_SAMPLE_RATE: *const c_char;

        fn AMediaExtractor_new() -> *mut AMediaExtractor;
        fn AMediaExtractor_setDataSourceFd(
            ex: *mut AMediaExtractor,
            fd: c_int,
            offset: i64,
            length: i64,
        ) -> media_status_t;
        fn AMediaExtractor_getTrackCount(ex: *mut AMediaExtractor) -> usize;
        fn AMediaExtractor_getTrackFormat(
            ex: *mut AMediaExtractor,
            idx: usize,
        ) -> *mut AMediaFormat;
        fn AMediaExtractor_selectTrack(ex: *mut AMediaExtractor, idx: usize) -> media_status_t;
        fn AMediaExtractor_readSampleData(
            ex: *mut AMediaExtractor,
            buffer: *mut u8,
            capacity: usize,
        ) -> isize;
        fn AMediaExtractor_getSampleTime(ex: *mut AMediaExtractor) -> i64;
        fn AMediaExtractor_advance(ex: *mut AMediaExtractor) -> bool;
        fn AMediaExtractor_delete(ex: *mut AMediaExtractor) -> media_status_t;

        fn AMediaCodec_createDecoderByType(mime_type: *const c_char) -> *mut AMediaCodec;
        fn AMediaCodec_configure(
            codec: *mut AMediaCodec,
            format: *const AMediaFormat,
            surface: *mut c_void,
            crypto: *mut c_void,
            flags: u32,
        ) -> media_status_t;
        fn AMediaCodec_start(codec: *mut AMediaCodec) -> media_status_t;
        fn AMediaCodec_stop(codec: *mut AMediaCodec) -> media_status_t;
        fn AMediaCodec_delete(codec: *mut AMediaCodec) -> media_status_t;
        fn AMediaCodec_dequeueInputBuffer(codec: *mut AMediaCodec, timeout_us: i64) -> isize;
        fn AMediaCodec_getInputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            out_size: *mut usize,
        ) -> *mut u8;
        fn AMediaCodec_queueInputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            offset: libc::c_long,
            size: usize,
            time: u64,
            flags: u32,
        ) -> media_status_t;
        fn AMediaCodec_dequeueOutputBuffer(
            codec: *mut AMediaCodec,
            info: *mut AMediaCodecBufferInfo,
            timeout_us: i64,
        ) -> isize;
        fn AMediaCodec_getOutputFormat(codec: *mut AMediaCodec) -> *mut AMediaFormat;
        fn AMediaCodec_getOutputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            out_size: *mut usize,
        ) -> *mut u8;
        fn AMediaCodec_releaseOutputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            render: bool,
        ) -> media_status_t;

        fn AMediaFormat_getString(
            format: *mut AMediaFormat,
            name: *const c_char,
            out: *mut *const c_char,
        ) -> bool;
        fn AMediaFormat_getInt32(
            format: *mut AMediaFormat,
            name: *const c_char,
            out: *mut i32,
        ) -> bool;
        fn AMediaFormat_delete(format: *mut AMediaFormat) -> media_status_t;
    }

    pub unsafe fn log_info(msg: &CStr) {
        unsafe {
            __android_log_print(
                ANDROID_LOG_INFO,
                c"director64".as_ptr(),
                c"%s".as_ptr(),
                msg.as_ptr(),
            );
        }
    }

    pub unsafe fn key_mime() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_MIME }
    }
    pub unsafe fn key_channel_count() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_CHANNEL_COUNT }
    }
    pub unsafe fn key_sample_rate() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_SAMPLE_RATE }
    }

    pub unsafe fn realloc_pcm(ptr: *mut c_void, bytes: usize) -> *mut c_void {
        unsafe { libc::realloc(ptr, bytes) }
    }

    pub unsafe fn extractor_new() -> *mut AMediaExtractor {
        unsafe { AMediaExtractor_new() }
    }
    pub unsafe fn extractor_set_data_source_fd(
        ex: *mut AMediaExtractor,
        fd: c_int,
        offset: i64,
        length: i64,
    ) -> media_status_t {
        unsafe { AMediaExtractor_setDataSourceFd(ex, fd, offset, length) }
    }
    pub unsafe fn extractor_get_track_count(ex: *mut AMediaExtractor) -> usize {
        unsafe { AMediaExtractor_getTrackCount(ex) }
    }
    pub unsafe fn extractor_get_track_format(
        ex: *mut AMediaExtractor,
        idx: usize,
    ) -> *mut AMediaFormat {
        unsafe { AMediaExtractor_getTrackFormat(ex, idx) }
    }
    pub unsafe fn extractor_select_track(ex: *mut AMediaExtractor, idx: usize) -> media_status_t {
        unsafe { AMediaExtractor_selectTrack(ex, idx) }
    }
    pub unsafe fn extractor_read_sample_data(
        ex: *mut AMediaExtractor,
        buffer: *mut u8,
        capacity: usize,
    ) -> isize {
        unsafe { AMediaExtractor_readSampleData(ex, buffer, capacity) }
    }
    pub unsafe fn extractor_get_sample_time(ex: *mut AMediaExtractor) -> i64 {
        unsafe { AMediaExtractor_getSampleTime(ex) }
    }
    pub unsafe fn extractor_advance(ex: *mut AMediaExtractor) -> bool {
        unsafe { AMediaExtractor_advance(ex) }
    }
    pub unsafe fn extractor_delete(ex: *mut AMediaExtractor) -> media_status_t {
        unsafe { AMediaExtractor_delete(ex) }
    }

    pub unsafe fn codec_create_decoder_by_type(mime: *const c_char) -> *mut AMediaCodec {
        unsafe { AMediaCodec_createDecoderByType(mime) }
    }
    pub unsafe fn codec_configure(
        codec: *mut AMediaCodec,
        format: *const AMediaFormat,
        surface: *mut c_void,
        crypto: *mut c_void,
        flags: u32,
    ) -> media_status_t {
        unsafe { AMediaCodec_configure(codec, format, surface, crypto, flags) }
    }
    pub unsafe fn codec_start(codec: *mut AMediaCodec) -> media_status_t {
        unsafe { AMediaCodec_start(codec) }
    }
    pub unsafe fn codec_stop(codec: *mut AMediaCodec) -> media_status_t {
        unsafe { AMediaCodec_stop(codec) }
    }
    pub unsafe fn codec_delete(codec: *mut AMediaCodec) -> media_status_t {
        unsafe { AMediaCodec_delete(codec) }
    }
    pub unsafe fn codec_dequeue_input_buffer(
        codec: *mut AMediaCodec,
        timeout_us: i64,
    ) -> isize {
        unsafe { AMediaCodec_dequeueInputBuffer(codec, timeout_us) }
    }
    pub unsafe fn codec_get_input_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        unsafe { AMediaCodec_getInputBuffer(codec, idx, out_size) }
    }
    pub unsafe fn codec_queue_input_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        offset: libc::c_long,
        size: usize,
        time: u64,
        flags: u32,
    ) -> media_status_t {
        unsafe { AMediaCodec_queueInputBuffer(codec, idx, offset, size, time, flags) }
    }
    pub unsafe fn codec_dequeue_output_buffer(
        codec: *mut AMediaCodec,
        info: *mut AMediaCodecBufferInfo,
        timeout_us: i64,
    ) -> isize {
        unsafe { AMediaCodec_dequeueOutputBuffer(codec, info, timeout_us) }
    }
    pub unsafe fn codec_get_output_format(codec: *mut AMediaCodec) -> *mut AMediaFormat {
        unsafe { AMediaCodec_getOutputFormat(codec) }
    }
    pub unsafe fn codec_get_output_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        unsafe { AMediaCodec_getOutputBuffer(codec, idx, out_size) }
    }
    pub unsafe fn codec_release_output_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        render: bool,
    ) -> media_status_t {
        unsafe { AMediaCodec_releaseOutputBuffer(codec, idx, render) }
    }

    pub unsafe fn format_get_string(
        format: *mut AMediaFormat,
        name: *const c_char,
        out: *mut *const c_char,
    ) -> bool {
        unsafe { AMediaFormat_getString(format, name, out) }
    }
    pub unsafe fn format_get_int32(
        format: *mut AMediaFormat,
        name: *const c_char,
        out: *mut i32,
    ) -> bool {
        unsafe { AMediaFormat_getInt32(format, name, out) }
    }
    pub unsafe fn format_delete(format: *mut AMediaFormat) -> media_status_t {
        unsafe { AMediaFormat_delete(format) }
    }
}

#[cfg(not(target_os = "android"))]
pub mod ndk {
    //! Pluggable NDK MediaCodec/MediaExtractor/MediaFormat shim for non-Android
    //! host builds and contract tests (matching `tests/native/android_stubs/media/`).

    use super::*;
    use std::sync::RwLock;

    #[derive(Copy, Clone)]
    pub struct MediaNdkShims {
        pub realloc_pcm: unsafe fn(*mut c_void, usize) -> *mut c_void,
        pub extractor_new: unsafe fn() -> *mut AMediaExtractor,
        pub extractor_set_data_source_fd:
            unsafe fn(*mut AMediaExtractor, c_int, i64, i64) -> media_status_t,
        pub extractor_get_track_count: unsafe fn(*mut AMediaExtractor) -> usize,
        pub extractor_get_track_format: unsafe fn(*mut AMediaExtractor, usize) -> *mut AMediaFormat,
        pub extractor_select_track: unsafe fn(*mut AMediaExtractor, usize) -> media_status_t,
        pub extractor_read_sample_data: unsafe fn(*mut AMediaExtractor, *mut u8, usize) -> isize,
        pub extractor_get_sample_time: unsafe fn(*mut AMediaExtractor) -> i64,
        pub extractor_advance: unsafe fn(*mut AMediaExtractor) -> bool,
        pub extractor_delete: unsafe fn(*mut AMediaExtractor) -> media_status_t,
        pub codec_create_decoder_by_type: unsafe fn(*const c_char) -> *mut AMediaCodec,
        pub codec_configure: unsafe fn(
            *mut AMediaCodec,
            *const AMediaFormat,
            *mut c_void,
            *mut c_void,
            u32,
        ) -> media_status_t,
        pub codec_start: unsafe fn(*mut AMediaCodec) -> media_status_t,
        pub codec_stop: unsafe fn(*mut AMediaCodec) -> media_status_t,
        pub codec_delete: unsafe fn(*mut AMediaCodec) -> media_status_t,
        pub codec_dequeue_input_buffer: unsafe fn(*mut AMediaCodec, i64) -> isize,
        pub codec_get_input_buffer: unsafe fn(*mut AMediaCodec, usize, *mut usize) -> *mut u8,
        pub codec_queue_input_buffer:
            unsafe fn(*mut AMediaCodec, usize, libc::c_long, usize, u64, u32) -> media_status_t,
        pub codec_dequeue_output_buffer:
            unsafe fn(*mut AMediaCodec, *mut AMediaCodecBufferInfo, i64) -> isize,
        pub codec_get_output_format: unsafe fn(*mut AMediaCodec) -> *mut AMediaFormat,
        pub codec_get_output_buffer: unsafe fn(*mut AMediaCodec, usize, *mut usize) -> *mut u8,
        pub codec_release_output_buffer: unsafe fn(*mut AMediaCodec, usize, bool) -> media_status_t,
        pub format_get_string:
            unsafe fn(*mut AMediaFormat, *const c_char, *mut *const c_char) -> bool,
        pub format_get_int32: unsafe fn(*mut AMediaFormat, *const c_char, *mut i32) -> bool,
        pub format_delete: unsafe fn(*mut AMediaFormat) -> media_status_t,
    }

    unsafe fn default_realloc_pcm(p: *mut c_void, bytes: usize) -> *mut c_void {
        unsafe { libc::realloc(p, bytes) }
    }
    unsafe fn default_extractor_new() -> *mut AMediaExtractor {
        ptr::null_mut()
    }
    unsafe fn default_set_data_source_fd(
        _: *mut AMediaExtractor,
        _: c_int,
        _: i64,
        _: i64,
    ) -> media_status_t {
        -1
    }
    unsafe fn default_get_track_count(_: *mut AMediaExtractor) -> usize {
        0
    }
    unsafe fn default_get_track_format(_: *mut AMediaExtractor, _: usize) -> *mut AMediaFormat {
        ptr::null_mut()
    }
    unsafe fn default_select_track(_: *mut AMediaExtractor, _: usize) -> media_status_t {
        -1
    }
    unsafe fn default_read_sample_data(_: *mut AMediaExtractor, _: *mut u8, _: usize) -> isize {
        -1
    }
    unsafe fn default_get_sample_time(_: *mut AMediaExtractor) -> i64 {
        0
    }
    unsafe fn default_advance(_: *mut AMediaExtractor) -> bool {
        false
    }
    unsafe fn default_extractor_delete(_: *mut AMediaExtractor) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn default_create_decoder(_: *const c_char) -> *mut AMediaCodec {
        ptr::null_mut()
    }
    unsafe fn default_configure(
        _: *mut AMediaCodec,
        _: *const AMediaFormat,
        _: *mut c_void,
        _: *mut c_void,
        _: u32,
    ) -> media_status_t {
        -1
    }
    unsafe fn default_codec_ok(_: *mut AMediaCodec) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn default_dequeue_input(_: *mut AMediaCodec, _: i64) -> isize {
        AMEDIACODEC_INFO_TRY_AGAIN_LATER
    }
    unsafe fn default_get_buffer(
        _: *mut AMediaCodec,
        _: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        if !out_size.is_null() {
            unsafe {
                *out_size = 0;
            }
        }
        ptr::null_mut()
    }
    unsafe fn default_queue_input(
        _: *mut AMediaCodec,
        _: usize,
        _: libc::c_long,
        _: usize,
        _: u64,
        _: u32,
    ) -> media_status_t {
        -1
    }
    unsafe fn default_dequeue_output(
        _: *mut AMediaCodec,
        _: *mut AMediaCodecBufferInfo,
        _: i64,
    ) -> isize {
        AMEDIACODEC_INFO_TRY_AGAIN_LATER
    }
    unsafe fn default_get_output_format(_: *mut AMediaCodec) -> *mut AMediaFormat {
        ptr::null_mut()
    }
    unsafe fn default_release_output(_: *mut AMediaCodec, _: usize, _: bool) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn default_get_string(
        _: *mut AMediaFormat,
        _: *const c_char,
        _: *mut *const c_char,
    ) -> bool {
        false
    }
    unsafe fn default_get_int32(_: *mut AMediaFormat, _: *const c_char, _: *mut i32) -> bool {
        false
    }
    unsafe fn default_format_delete(_: *mut AMediaFormat) -> media_status_t {
        AMEDIA_OK
    }

    impl Default for MediaNdkShims {
        fn default() -> Self {
            Self {
                realloc_pcm: default_realloc_pcm,
                extractor_new: default_extractor_new,
                extractor_set_data_source_fd: default_set_data_source_fd,
                extractor_get_track_count: default_get_track_count,
                extractor_get_track_format: default_get_track_format,
                extractor_select_track: default_select_track,
                extractor_read_sample_data: default_read_sample_data,
                extractor_get_sample_time: default_get_sample_time,
                extractor_advance: default_advance,
                extractor_delete: default_extractor_delete,
                codec_create_decoder_by_type: default_create_decoder,
                codec_configure: default_configure,
                codec_start: default_codec_ok,
                codec_stop: default_codec_ok,
                codec_delete: default_codec_ok,
                codec_dequeue_input_buffer: default_dequeue_input,
                codec_get_input_buffer: default_get_buffer,
                codec_queue_input_buffer: default_queue_input,
                codec_dequeue_output_buffer: default_dequeue_output,
                codec_get_output_format: default_get_output_format,
                codec_get_output_buffer: default_get_buffer,
                codec_release_output_buffer: default_release_output,
                format_get_string: default_get_string,
                format_get_int32: default_get_int32,
                format_delete: default_format_delete,
            }
        }
    }

    static SHIMS: RwLock<Option<MediaNdkShims>> = RwLock::new(None);

    pub fn set_shims(shims: Option<MediaNdkShims>) {
        *SHIMS.write().unwrap() = shims;
    }

    fn current() -> MediaNdkShims {
        SHIMS.read().unwrap().unwrap_or_default()
    }

    pub unsafe fn log_info(_msg: &CStr) {}

    pub unsafe fn key_mime() -> *const c_char {
        c"mime".as_ptr()
    }
    pub unsafe fn key_channel_count() -> *const c_char {
        c"channels".as_ptr()
    }
    pub unsafe fn key_sample_rate() -> *const c_char {
        c"rate".as_ptr()
    }

    pub unsafe fn realloc_pcm(ptr: *mut c_void, bytes: usize) -> *mut c_void {
        unsafe { (current().realloc_pcm)(ptr, bytes) }
    }
    pub unsafe fn extractor_new() -> *mut AMediaExtractor {
        unsafe { (current().extractor_new)() }
    }
    pub unsafe fn extractor_set_data_source_fd(
        ex: *mut AMediaExtractor,
        fd: c_int,
        offset: i64,
        length: i64,
    ) -> media_status_t {
        unsafe { (current().extractor_set_data_source_fd)(ex, fd, offset, length) }
    }
    pub unsafe fn extractor_get_track_count(ex: *mut AMediaExtractor) -> usize {
        unsafe { (current().extractor_get_track_count)(ex) }
    }
    pub unsafe fn extractor_get_track_format(
        ex: *mut AMediaExtractor,
        idx: usize,
    ) -> *mut AMediaFormat {
        unsafe { (current().extractor_get_track_format)(ex, idx) }
    }
    pub unsafe fn extractor_select_track(ex: *mut AMediaExtractor, idx: usize) -> media_status_t {
        unsafe { (current().extractor_select_track)(ex, idx) }
    }
    pub unsafe fn extractor_read_sample_data(
        ex: *mut AMediaExtractor,
        buffer: *mut u8,
        capacity: usize,
    ) -> isize {
        unsafe { (current().extractor_read_sample_data)(ex, buffer, capacity) }
    }
    pub unsafe fn extractor_get_sample_time(ex: *mut AMediaExtractor) -> i64 {
        unsafe { (current().extractor_get_sample_time)(ex) }
    }
    pub unsafe fn extractor_advance(ex: *mut AMediaExtractor) -> bool {
        unsafe { (current().extractor_advance)(ex) }
    }
    pub unsafe fn extractor_delete(ex: *mut AMediaExtractor) -> media_status_t {
        unsafe { (current().extractor_delete)(ex) }
    }
    pub unsafe fn codec_create_decoder_by_type(mime: *const c_char) -> *mut AMediaCodec {
        unsafe { (current().codec_create_decoder_by_type)(mime) }
    }
    pub unsafe fn codec_configure(
        codec: *mut AMediaCodec,
        format: *const AMediaFormat,
        surface: *mut c_void,
        crypto: *mut c_void,
        flags: u32,
    ) -> media_status_t {
        unsafe { (current().codec_configure)(codec, format, surface, crypto, flags) }
    }
    pub unsafe fn codec_start(codec: *mut AMediaCodec) -> media_status_t {
        unsafe { (current().codec_start)(codec) }
    }
    pub unsafe fn codec_stop(codec: *mut AMediaCodec) -> media_status_t {
        unsafe { (current().codec_stop)(codec) }
    }
    pub unsafe fn codec_delete(codec: *mut AMediaCodec) -> media_status_t {
        unsafe { (current().codec_delete)(codec) }
    }
    pub unsafe fn codec_dequeue_input_buffer(
        codec: *mut AMediaCodec,
        timeout_us: i64,
    ) -> isize {
        unsafe { (current().codec_dequeue_input_buffer)(codec, timeout_us) }
    }
    pub unsafe fn codec_get_input_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        unsafe { (current().codec_get_input_buffer)(codec, idx, out_size) }
    }
    pub unsafe fn codec_queue_input_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        offset: libc::c_long,
        size: usize,
        time: u64,
        flags: u32,
    ) -> media_status_t {
        unsafe { (current().codec_queue_input_buffer)(codec, idx, offset, size, time, flags) }
    }
    pub unsafe fn codec_dequeue_output_buffer(
        codec: *mut AMediaCodec,
        info: *mut AMediaCodecBufferInfo,
        timeout_us: i64,
    ) -> isize {
        unsafe { (current().codec_dequeue_output_buffer)(codec, info, timeout_us) }
    }
    pub unsafe fn codec_get_output_format(codec: *mut AMediaCodec) -> *mut AMediaFormat {
        unsafe { (current().codec_get_output_format)(codec) }
    }
    pub unsafe fn codec_get_output_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        unsafe { (current().codec_get_output_buffer)(codec, idx, out_size) }
    }
    pub unsafe fn codec_release_output_buffer(
        codec: *mut AMediaCodec,
        idx: usize,
        render: bool,
    ) -> media_status_t {
        unsafe { (current().codec_release_output_buffer)(codec, idx, render) }
    }
    pub unsafe fn format_get_string(
        format: *mut AMediaFormat,
        name: *const c_char,
        out: *mut *const c_char,
    ) -> bool {
        unsafe { (current().format_get_string)(format, name, out) }
    }
    pub unsafe fn format_get_int32(
        format: *mut AMediaFormat,
        name: *const c_char,
        out: *mut i32,
    ) -> bool {
        unsafe { (current().format_get_int32)(format, name, out) }
    }
    pub unsafe fn format_delete(format: *mut AMediaFormat) -> media_status_t {
        unsafe { (current().format_delete)(format) }
    }
}

// ---- Reference-counted sound buffer ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sound_retain(s: *mut sound_t) -> *mut sound_t {
    if !s.is_null() {
        unsafe {
            (*s).references.fetch_add(1, Ordering::SeqCst);
        }
    }
    s
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sound_release(s: *mut sound_t) {
    if !s.is_null() {
        unsafe {
            if (*s).references.fetch_sub(1, Ordering::SeqCst) == 1 {
                libc::free((*s).pcm.cast());
                libc::free(s.cast());
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sound_bytes(s: *const sound_t) -> usize {
    if s.is_null() {
        return 0;
    }
    unsafe { ((*s).frames as usize) * ((*s).channels as usize) * 2 }
}

/// Allocates a new ref-counted `sound_t` with `frames` frames of interleaved
/// 16-bit PCM (at least 1 frame allocated to match `decode.c`).
pub fn new_sound(channels: c_uint, rate: c_uint, frames: u32) -> *mut sound_t {
    if channels == 0 || (frames as usize) > usize::MAX / (channels as usize) / 2 {
        return ptr::null_mut();
    }
    unsafe {
        let s = libc::calloc(1, size_of::<sound_t>()) as *mut sound_t;
        if s.is_null() {
            return ptr::null_mut();
        }
        let alloc_frames = if frames != 0 { frames as usize } else { 1 };
        let pcm = libc::malloc(alloc_frames * (channels as usize) * 2) as *mut i16;
        if pcm.is_null() {
            libc::free(s.cast());
            return ptr::null_mut();
        }
        (*s).pcm = pcm;
        (*s).channels = channels;
        (*s).rate = rate;
        (*s).frames = frames;
        (*s).references = AtomicI32::new(1);
        s
    }
}

// ---- Opus source-grid metadata (opus_source.h) ----

#[inline]
fn read_u32_le(p: &[u8]) -> u32 {
    u32::from_le_bytes([p[0], p[1], p[2], p[3]])
}

#[inline]
fn read_u16_le(p: &[u8]) -> u16 {
    u16::from_le_bytes([p[0], p[1]])
}

fn opus_number(slice: &[u8], key: &[u8]) -> Option<u32> {
    if slice.len() <= key.len() || !slice.starts_with(key) {
        return None;
    }
    let mut value: u64 = 0;
    for &b in &slice[key.len()..] {
        if !b.is_ascii_digit() {
            return None;
        }
        value = value * 10 + (b - b'0') as u64;
        if value > u32::MAX as u64 {
            return None;
        }
    }
    Some(value as u32)
}

/// Parses `D64_SOURCE_RATE` and `D64_SOURCE_FRAMES` converter tags from an
/// Ogg Opus `OpusTags` comment page.
pub fn opus_source_slice(data: &[u8]) -> Option<(u32, u32)> {
    let mut rate: u32 = 0;
    let mut frames: u32 = 0;
    let mut have_rate = false;
    let mut have_frames = false;
    let length = data.len();
    let mut at = 0usize;
    while length.saturating_sub(at) >= 27 {
        if &data[at..at + 4] != b"OggS" {
            return None;
        }
        let body = at + 27 + data[at + 26] as usize;
        if body > length {
            return None;
        }
        let mut size: usize = 0;
        for &seg in &data[at + 27..body] {
            size += seg as usize;
        }
        if size > length - body {
            return None;
        }
        let end = body + size;
        if size >= 16 && &data[body..body + 8] == b"OpusTags" {
            let mut p = body + 8;
            let vendor = read_u32_le(&data[p..p + 4]) as usize;
            p += 4;
            if vendor > end - p {
                return None;
            }
            p += vendor;
            if end - p < 4 {
                return None;
            }
            let count = read_u32_le(&data[p..p + 4]);
            p += 4;
            for _ in 0..count {
                if end - p < 4 {
                    return None;
                }
                let n = read_u32_le(&data[p..p + 4]) as usize;
                p += 4;
                if n > end - p {
                    return None;
                }
                let entry = &data[p..p + n];
                if let Some(v) = opus_number(entry, b"D64_SOURCE_RATE=") {
                    rate = v;
                    have_rate = true;
                }
                if let Some(v) = opus_number(entry, b"D64_SOURCE_FRAMES=") {
                    frames = v;
                    have_frames = true;
                }
                p += n;
            }
            return if have_rate && have_frames && rate > 0 {
                Some((rate, frames))
            } else {
                None
            };
        }
        at = end;
    }
    None
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn opus_source(
    data: *const u8,
    length: usize,
    rate: *mut u32,
    frames: *mut u32,
) -> bool {
    if data.is_null() {
        return false;
    }
    let slice = unsafe { core::slice::from_raw_parts(data, length) };
    if let Some((r, f)) = opus_source_slice(slice) {
        unsafe {
            if !rate.is_null() {
                *rate = r;
            }
            if !frames.is_null() {
                *frames = f;
            }
        }
        true
    } else {
        false
    }
}

// ---- In-process Ogg Opus decoding (zero-IPC, progressive) ----

/// Returns true when `data` begins with an Ogg page containing an `OpusHead` packet.
pub fn is_ogg_opus_slice(data: &[u8]) -> bool {
    data.len() >= 47 && &data[0..4] == b"OggS" && &data[28..36] == b"OpusHead"
}

pub unsafe fn is_ogg_opus(data: *const u8, length: usize) -> bool {
    if data.is_null() || length < 47 {
        return false;
    }
    is_ogg_opus_slice(unsafe { core::slice::from_raw_parts(data, length) })
}

struct OggPacketIter<'a> {
    data: &'a [u8],
    page_at: usize,
    seg_table_at: usize,
    seg_idx: usize,
    seg_count: usize,
    body_at: usize,
    partial: Vec<u8>,
}

impl<'a> OggPacketIter<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            page_at: 0,
            seg_table_at: 0,
            seg_idx: 0,
            seg_count: 0,
            body_at: 0,
            partial: Vec::new(),
        }
    }

    fn next_packet(&mut self) -> Result<Option<&[u8]>, &'static str> {
        self.partial.clear();
        loop {
            if self.seg_idx >= self.seg_count {
                if self.page_at >= self.data.len() {
                    if !self.partial.is_empty() {
                        return Err("truncated Ogg Opus packet");
                    }
                    return Ok(None);
                }
                if self.data.len() - self.page_at < 27
                    || &self.data[self.page_at..self.page_at + 4] != b"OggS"
                {
                    return Err("invalid Ogg page header");
                }
                let segs = self.data[self.page_at + 26] as usize;
                let seg_table = self.page_at + 27;
                let body = seg_table + segs;
                if body > self.data.len() {
                    return Err("truncated Ogg segment table");
                }
                let mut body_len = 0usize;
                for &s in &self.data[seg_table..body] {
                    body_len += s as usize;
                }
                if body_len > self.data.len() - body {
                    return Err("truncated Ogg page body");
                }
                self.seg_table_at = seg_table;
                self.seg_idx = 0;
                self.seg_count = segs;
                self.body_at = body;
                self.page_at = body + body_len;
            }
            let len = self.data[self.seg_table_at + self.seg_idx] as usize;
            self.seg_idx += 1;
            let chunk_start = self.body_at;
            let chunk_end = chunk_start + len;
            self.body_at = chunk_end;
            if len < 255 && self.partial.is_empty() {
                return Ok(Some(&self.data[chunk_start..chunk_end]));
            }
            self.partial.extend_from_slice(&self.data[chunk_start..chunk_end]);
            if len < 255 {
                return Ok(Some(self.partial.as_slice()));
            }
        }
    }
}

/// Progressive in-process Ogg Opus decoder yielding 48 kHz signed 16-bit PCM frames.
pub struct OggOpusDecoder<'a> {
    iter: OggPacketIter<'a>,
    decoder: fabric_opus::MultistreamDecoder,
    in_channels: usize,
    pub out_channels: u32,
    pub source_rate: u32,
    pub total_frames: u32,
    skip_remaining: usize,
    gain: f32,
    written: u32,
    decoded_any: bool,
}

impl<'a> OggOpusDecoder<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, &'static str> {
        if !is_ogg_opus_slice(data) {
            return Err("not Ogg Opus");
        }
        let mut iter = OggPacketIter::new(data);
        let head = {
            let head_pkt = iter
                .next_packet()?
                .ok_or("missing OpusHead packet")?;
            fabric_opus::OpusHead::parse(head_pkt).map_err(|_| "invalid OpusHead")?
        };
        let decoder =
            fabric_opus::MultistreamDecoder::new(&head).map_err(|_| "unsupported Opus layout")?;
        let in_channels = decoder.channels();
        if in_channels == 0 {
            return Err("zero-channel Opus stream");
        }
        let out_channels = (in_channels as u32).min(2);
        let (source_rate, total_frames) = if let Some((sr, sf)) = opus_source_slice(data) {
            let frames_48k = ((u64::from(sf) * 48000 + u64::from(sr) / 2) / u64::from(sr))
                .min(u64::from(u32::MAX)) as u32;
            (sr, frames_48k.max(1))
        } else {
            let dur_s = ogg_opus_duration(data);
            let frames_48k = (dur_s * 48000.0).round().max(1.0) as u32;
            (48000, frames_48k)
        };
        // Skip optional OpusTags packet (packet 1 in RFC 7845).
        let _tags = iter.next_packet()?;
        let gain = if head.output_gain != 0 {
            head.gain()
        } else {
            1.0
        };
        Ok(Self {
            iter,
            decoder,
            in_channels,
            out_channels,
            source_rate,
            total_frames,
            skip_remaining: usize::from(head.pre_skip),
            gain,
            written: 0,
            decoded_any: false,
        })
    }

    pub fn written_frames(&self) -> u32 {
        self.written
    }

    /// Decode packets directly into `pcm` (sized `total_frames * out_channels`)
    /// until at least `target_frames` have been written or the stream ends.
    /// Returns `Ok(true)` if more packets remain, `Ok(false)` at EOS.
    pub unsafe fn decode_into(
        &mut self,
        pcm: *mut i16,
        target_frames: u32,
    ) -> Result<bool, &'static str> {
        let out_ch = self.out_channels as usize;
        let in_ch = self.in_channels;
        let cap = self.total_frames;
        let apply_gain = (self.gain - 1.0).abs() > 1e-7;
        while self.written < target_frames.min(cap) {
            let Some(pkt) = self.iter.next_packet()? else {
                return if self.decoded_any || self.total_frames == 0 {
                    Ok(false)
                } else {
                    Err("empty Ogg Opus stream")
                };
            };
            if pkt.starts_with(b"OpusTags") || pkt.starts_with(b"OpusHead") {
                continue;
            }
            let samples = self
                .decoder
                .decode(pkt)
                .map_err(|_| "corrupt Opus packet")?;
            self.decoded_any = true;
            let frame_count = samples.len() / in_ch;
            let skip = self.skip_remaining.min(frame_count);
            self.skip_remaining -= skip;
            let usable = frame_count - skip;
            let take = usable.min((cap - self.written) as usize);
            for i in 0..take {
                let src_base = (skip + i) * in_ch;
                let dst_base = (self.written as usize + i) * out_ch;
                for c in 0..out_ch {
                    let mut v = samples[src_base + c];
                    if apply_gain {
                        v *= self.gain;
                    }
                    let s = (v * 32767.0f32).clamp(-32768.0, 32767.0) as i16;
                    unsafe {
                        *pcm.add(dst_base + c) = s;
                    }
                }
            }
            self.written += take as u32;
            if self.written >= cap {
                return Ok(false);
            }
        }
        Ok(self.written < cap)
    }
}

/// Full synchronous Ogg Opus decode into a 48 kHz `sound_t` (no Binder IPC).
pub fn decode_ogg_opus_full(data: &[u8]) -> Result<(*mut sound_t, u32), &'static str> {
    let mut dec = OggOpusDecoder::open(data)?;
    let sound = new_sound(dec.out_channels, 48000, dec.total_frames);
    if sound.is_null() {
        return Err("could not allocate Opus PCM buffer");
    }
    let pcm = unsafe { (*sound).pcm };
    match unsafe { dec.decode_into(pcm, dec.total_frames) } {
        Ok(_) => {
            if dec.written < dec.total_frames {
                unsafe {
                    (*sound).frames = dec.written;
                }
            }
            Ok((sound, dec.source_rate))
        }
        Err(e) => {
            unsafe {
                sound_release(sound);
            }
            Err(e)
        }
    }
}

// ---- WAV parsing & decoding ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn is_wav(data: *const u8, length: usize) -> bool {
    if data.is_null() || length < 12 {
        return false;
    }
    let bytes = unsafe { core::slice::from_raw_parts(data, length) };
    &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE"
}

struct Wav<'a> {
    channels: c_uint,
    rate: c_uint,
    bits: c_uint,
    data: &'a [u8],
}

fn parse_wav(bytes: &[u8]) -> Option<Wav<'_>> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut code: c_uint = 0;
    let mut channels: c_uint = 0;
    let mut rate: c_uint = 0;
    let mut bits: c_uint = 0;
    let mut data: Option<&[u8]> = None;

    let mut at = 12usize;
    let length = bytes.len();
    while length - at >= 8 {
        let size = read_u32_le(&bytes[at + 4..at + 8]) as usize;
        let body = at + 8;
        if size > length - body {
            return None;
        }
        if &bytes[at..at + 4] == b"fmt " && size >= 16 {
            code = read_u16_le(&bytes[body..body + 2]) as c_uint;
            channels = read_u16_le(&bytes[body + 2..body + 4]) as c_uint;
            rate = read_u32_le(&bytes[body + 4..body + 8]) as c_uint;
            bits = read_u16_le(&bytes[body + 14..body + 16]) as c_uint;
        } else if &bytes[at..at + 4] == b"data" {
            data = Some(&bytes[body..body + size]);
        }
        at = body + size;
        if (size & 1) != 0 && at < length {
            at += 1;
        }
    }
    let data = data?;
    if code == 1 && (bits == 8 || bits == 16) && (1..=2).contains(&channels) && rate != 0 {
        Some(Wav {
            channels,
            rate,
            bits,
            data,
        })
    } else {
        None
    }
}

/// An Ogg Opus file's length: the last page's granule position (48 kHz samples)
/// less the header's pre-skip.
fn ogg_opus_duration(data: &[u8]) -> f64 {
    if data.len() < 64 || &data[0..4] != b"OggS" || &data[28..36] != b"OpusHead" {
        return 0.0;
    }
    let pre_skip = (data[38] as i64) | ((data[39] as i64) << 8);
    let mut at = data.len() - 27;
    while at > 0 {
        if &data[at..at + 4] == b"OggS" {
            let granule = i64::from_le_bytes([
                data[at + 6],
                data[at + 7],
                data[at + 8],
                data[at + 9],
                data[at + 10],
                data[at + 11],
                data[at + 12],
                data[at + 13],
            ]);
            return if granule > pre_skip {
                (granule - pre_skip) as f64 / 48000.0
            } else {
                0.0
            };
        }
        at -= 1;
    }
    0.0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wav_duration(data: *const u8, length: usize) -> f64 {
    if data.is_null() {
        return 0.0;
    }
    let bytes = unsafe { core::slice::from_raw_parts(data, length) };
    if let Some((rate, frames)) = opus_source_slice(bytes) {
        return (frames as f64) / (rate as f64);
    }
    match parse_wav(bytes) {
        Some(wav) => {
            let stride = (wav.bits / 8 * wav.channels) as usize;
            ((wav.data.len() / stride) as f64) / (wav.rate as f64)
        }
        None => ogg_opus_duration(bytes),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn sound_source_bounds(
    sound: *mut sound_t,
    data: *const u8,
    length: usize,
) -> *mut sound_t {
    if sound.is_null() || data.is_null() {
        return sound;
    }
    let bytes = unsafe { core::slice::from_raw_parts(data, length) };
    let Some((rate, frames)) = opus_source_slice(bytes) else {
        return sound;
    };
    unsafe {
        if rate == (*sound).rate && frames == (*sound).frames {
            return sound;
        }
        // Restore source-rate samples so authored loops and Flash envelopes retain
        // their sample units. Platform Opus output normally runs at 48 kHz.
        let ch = (*sound).channels as usize;
        let out = new_sound((*sound).channels, rate, frames);
        if !out.is_null() && (*sound).frames != 0 {
            let src_frames = (*sound).frames;
            let src_rate = (*sound).rate as f64;
            let dst_rate = rate as f64;
            for i in 0..frames {
                let position = (i as f64) * src_rate / dst_rate;
                let left = if position < src_frames as f64 {
                    position as u32
                } else {
                    src_frames - 1
                };
                let right = if left + 1 < src_frames {
                    left + 1
                } else {
                    left
                };
                let mut fraction = position - (left as f64);
                if fraction > 1.0 {
                    fraction = 1.0;
                }
                for c in 0..ch {
                    let a = *(*sound).pcm.add((left as usize) * ch + c) as i32;
                    let b = *(*sound).pcm.add((right as usize) * ch + c) as i32;
                    let val = (a as f64 + (b - a) as f64 * fraction) as i16;
                    *(*out).pcm.add((i as usize) * ch + c) = val;
                }
            }
        }
        sound_release(sound);
        out
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn decode_wav(data: *const u8, length: usize) -> *mut sound_t {
    if data.is_null() {
        return ptr::null_mut();
    }
    let bytes = unsafe { core::slice::from_raw_parts(data, length) };
    let Some(wav) = parse_wav(bytes) else {
        return ptr::null_mut();
    };
    let stride = (wav.bits / 8 * wav.channels) as usize;
    let frames = (wav.data.len() / stride) as u32;
    let s = new_sound(wav.channels, wav.rate, frames);
    if s.is_null() {
        return ptr::null_mut();
    }
    let samples = (frames as usize) * (wav.channels as usize);
    unsafe {
        if wav.bits == 16 {
            for i in 0..samples {
                *(*s).pcm.add(i) = read_u16_le(&wav.data[i * 2..i * 2 + 2]) as i16;
            }
        } else {
            for i in 0..samples {
                *(*s).pcm.add(i) = (((wav.data[i] as i32) - 128) * 256) as i16;
            }
        }
    }
    s
}

// ---- MediaCodec ----

struct Growing {
    pcm: *mut i16,
    frames: usize,
    cap: usize,
}

impl Growing {
    fn new() -> Self {
        Self {
            pcm: ptr::null_mut(),
            frames: 0,
            cap: 0,
        }
    }

    unsafe fn append_bytes(
        &mut self,
        src: *const u8,
        count: usize,
        in_channels: usize,
        out_channels: usize,
    ) -> bool {
        if out_channels == 0
            || count > usize::MAX - self.frames
            || self.frames + count > u32::MAX as usize
            || self.frames + count > usize::MAX / out_channels / size_of::<i16>()
        {
            return false;
        }
        let needed = self.frames + count;
        if needed > self.cap {
            let mut cap = if self.cap != 0 { self.cap } else { 65536 };
            while cap < needed {
                if cap > usize::MAX / 2 / out_channels / size_of::<i16>() {
                    cap = needed;
                    break;
                }
                cap *= 2;
            }
            let grown = unsafe {
                ndk::realloc_pcm(self.pcm.cast(), cap * out_channels * size_of::<i16>())
            } as *mut i16;
            if grown.is_null() {
                return false;
            }
            self.pcm = grown;
            self.cap = cap;
        }
        unsafe {
            if in_channels == out_channels {
                ptr::copy_nonoverlapping(
                    src,
                    self.pcm.add(self.frames * out_channels).cast::<u8>(),
                    count * out_channels * size_of::<i16>(),
                );
            } else {
                for i in 0..count {
                    for c in 0..out_channels {
                        let byte_off = (i * in_channels + c) * size_of::<i16>();
                        let sample = ptr::read_unaligned(src.add(byte_off).cast::<i16>());
                        *self.pcm.add((self.frames + i) * out_channels + c) = sample;
                    }
                }
            }
        }
        self.frames += count;
        true
    }

    unsafe fn append_i16(&mut self, src: &[i16], count: usize, channels: usize) -> bool {
        unsafe { self.append_bytes(src.as_ptr().cast::<u8>(), count, channels, channels) }
    }
}

unsafe fn write_error_cstr(error: *mut c_char, capacity: usize, msg: &CStr) {
    if capacity == 0 || error.is_null() {
        return;
    }
    let bytes = msg.to_bytes();
    let copy_len = bytes.len().min(capacity - 1);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), error.cast::<u8>(), copy_len);
        *error.add(copy_len) = 0;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn decode_media(
    fd: c_int,
    offset: u64,
    length: u64,
    error: *mut c_char,
    error_capacity: usize,
) -> *mut sound_t {
    unsafe {
        if error_capacity != 0 && !error.is_null() {
            *error = 0;
        }
        let extractor = ndk::extractor_new();
        let mut codec: *mut AMediaCodec = ptr::null_mut();
        let mut format: *mut AMediaFormat = ptr::null_mut();
        let mut out = Growing::new();
        let mut channels: i32 = 0;
        let mut rate: i32 = 0;
        let mut encoding: i32 = 2;
        let mut result: *mut sound_t = ptr::null_mut();
        let mut failure: &CStr = c"could not open audio media";
        let mut completed = false;

        'done: {
            if extractor.is_null()
                || ndk::extractor_set_data_source_fd(extractor, fd, offset as i64, length as i64)
                    != AMEDIA_OK
            {
                break 'done;
            }
            let track_count = ndk::extractor_get_track_count(extractor);
            for i in 0..track_count {
                let f = ndk::extractor_get_track_format(extractor, i);
                let mut mime: *const c_char = ptr::null();
                if !f.is_null()
                    && ndk::format_get_string(f, ndk::key_mime(), &mut mime)
                    && !mime.is_null()
                    && CStr::from_ptr(mime).to_bytes().starts_with(b"audio/")
                {
                    ndk::extractor_select_track(extractor, i);
                    codec = ndk::codec_create_decoder_by_type(mime);
                    format = f;
                    break;
                }
                if !f.is_null() {
                    ndk::format_delete(f);
                }
            }
            failure = c"could not configure audio decoder";
            if codec.is_null()
                || ndk::codec_configure(codec, format, ptr::null_mut(), ptr::null_mut(), 0)
                    != AMEDIA_OK
                || ndk::codec_start(codec) != AMEDIA_OK
            {
                break 'done;
            }
            ndk::format_get_int32(format, ndk::key_channel_count(), &mut channels);
            ndk::format_get_int32(format, ndk::key_sample_rate(), &mut rate);

            let mut input_done = false;
            let mut idle: u32 = 0;
            'finished: while idle < 1000 {
                let mut progressed = false;
                // Pipeline: saturate all immediately available input buffers without blocking
                // instead of ping-ponging one 20 ms packet per cross-process round-trip.
                while !input_done {
                    let inp = ndk::codec_dequeue_input_buffer(codec, 0);
                    if inp == AMEDIACODEC_INFO_TRY_AGAIN_LATER {
                        break;
                    }
                    if inp < 0 {
                        failure = c"audio decoder input failed";
                        break 'done;
                    }
                    progressed = true;
                    let mut cap: usize = 0;
                    let buffer = ndk::codec_get_input_buffer(codec, inp as usize, &mut cap);
                    if buffer.is_null() || cap == 0 {
                        failure = c"audio decoder supplied no input buffer";
                        break 'done;
                    }
                    let size = ndk::extractor_read_sample_data(extractor, buffer, cap);
                    let queued = if size < 0 {
                        input_done = true;
                        ndk::codec_queue_input_buffer(
                            codec,
                            inp as usize,
                            0,
                            0,
                            0,
                            AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM,
                        )
                    } else {
                        let sample_time = ndk::extractor_get_sample_time(extractor) as u64;
                        let q = ndk::codec_queue_input_buffer(
                            codec,
                            inp as usize,
                            0,
                            size as usize,
                            sample_time,
                            0,
                        );
                        ndk::extractor_advance(extractor);
                        q
                    };
                    if queued != AMEDIA_OK {
                        failure = c"audio decoder rejected an input packet";
                        break 'done;
                    }
                }
                // Drain all immediately available output buffers; only wait briefly when
                // neither input nor output made progress this round.
                loop {
                    let mut info = AMediaCodecBufferInfo::default();
                    let index = ndk::codec_dequeue_output_buffer(
                        codec,
                        &mut info,
                        if progressed { 0 } else { 2000 },
                    );
                    if index == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED {
                        let f = ndk::codec_get_output_format(codec);
                        if !f.is_null() {
                            ndk::format_get_int32(f, ndk::key_channel_count(), &mut channels);
                            ndk::format_get_int32(f, ndk::key_sample_rate(), &mut rate);
                            ndk::format_get_int32(f, c"pcm-encoding".as_ptr(), &mut encoding);
                            ndk::format_delete(f);
                        }
                        progressed = true;
                        continue;
                    }
                    if index == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED {
                        progressed = true;
                        continue;
                    }
                    if index == AMEDIACODEC_INFO_TRY_AGAIN_LATER {
                        break;
                    }
                    if index < 0 {
                        failure = c"audio decoder output failed";
                        break 'done;
                    }
                    progressed = true;
                    let mut cap: usize = 0;
                    let buffer = ndk::codec_get_output_buffer(codec, index as usize, &mut cap);
                    let valid = info.size >= 0
                        && info.offset >= 0
                        && (info.offset as usize) <= cap
                        && (info.size as usize) <= cap - (info.offset as usize);
                    let mut appended = true;
                    if info.size > 0
                        && (!valid
                            || buffer.is_null()
                            || channels <= 0
                            || rate <= 0
                            || (encoding != 2 && encoding != 4))
                    {
                        ndk::codec_release_output_buffer(codec, index as usize, false);
                        failure = c"audio decoder returned invalid PCM";
                        break 'done;
                    }
                    if info.size > 0 {
                        let ch = channels as usize;
                        let keep = ch.min(2);
                        let base = buffer.add(info.offset as usize);
                        if encoding == 4 {
                            // 32-bit float PCM
                            let count = (info.size as usize) / 4 / ch;
                            let mut converted = [0i16; 1024 * 2];
                            let mut done = 0usize;
                            while done < count {
                                let n = (count - done).min(1024);
                                for i in 0..n {
                                    for c in 0..keep {
                                        let sample_off = ((done + i) * ch + c) * 4;
                                        let f = ptr::read_unaligned(base.add(sample_off).cast::<f32>());
                                        let v = f * 32767.0f32;
                                        let clamped = v.clamp(-32768.0, 32767.0);
                                        converted[i * keep + c] = clamped as i16;
                                    }
                                }
                                if !out.append_i16(&converted, n, keep) {
                                    appended = false;
                                    break;
                                }
                                done += n;
                            }
                        } else {
                            let count = (info.size as usize) / 2 / ch;
                            appended = out.append_bytes(base, count, ch, keep);
                        }
                    }
                    ndk::codec_release_output_buffer(codec, index as usize, false);
                    if !appended {
                        failure = c"out of memory decoding complete audio";
                        break 'done;
                    }
                    if (info.flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) != 0 {
                        completed = true;
                        break 'finished;
                    }
                }
                if progressed {
                    idle = 0;
                } else {
                    idle += 1;
                }
            }

            if !completed {
                failure = c"audio decoder timed out before end of stream";
                break 'done;
            }
            failure = c"audio decoder produced no sound";
            if out.frames != 0 && rate > 0 && channels > 0 {
                result = libc::calloc(1, size_of::<sound_t>()) as *mut sound_t;
                if result.is_null() {
                    failure = c"out of memory allocating decoded sound";
                } else {
                    (*result).pcm = out.pcm;
                    out.pcm = ptr::null_mut();
                    (*result).frames = out.frames as u32;
                    (*result).channels = if channels > 2 { 2 } else { channels as c_uint };
                    (*result).rate = rate as c_uint;
                    (*result).references = AtomicI32::new(1);
                }
            } else {
                ndk::log_info(c"media decode produced no sound");
            }
        }

        if result.is_null() {
            write_error_cstr(error, error_capacity, failure);
        }
        libc::free(out.pcm.cast());
        if !codec.is_null() {
            ndk::codec_stop(codec);
            ndk::codec_delete(codec);
        }
        if !format.is_null() {
            ndk::format_delete(format);
        }
        if !extractor.is_null() {
            ndk::extractor_delete(extractor);
        }
        result
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const MODE_COMPLETE: i32 = 0;
    const MODE_TIMEOUT: i32 = 1;
    const MODE_FLOAT_COMPLETE: i32 = 2;
    const MODE_BAD_BUFFER: i32 = 3;
    const MODE_INPUT_ERROR: i32 = 4;
    const MODE_PIPELINE: i32 = 5;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    struct MockState {
        mode: i32,
        allocation_fails: bool,
        output_count: i32,
        released: i32,
        deleted: i32,
        samples_left: i32,
        queued_before_out: i32,
        input_done: bool,
    }

    static MOCK: Mutex<MockState> = Mutex::new(MockState {
        mode: 0,
        allocation_fails: false,
        output_count: 0,
        released: 0,
        deleted: 0,
        samples_left: 0,
        queued_before_out: 0,
        input_done: false,
    });

    static PCM: [i16; 4] = [-32768, -1, 0, 32767];
    static FLOATING: [f32; 4] = [-1.0, 0.0, 1.0, 0.5];

    const FAKE_EXTRACTOR: *mut AMediaExtractor = 0x1000 as *mut AMediaExtractor;
    const FAKE_CODEC: *mut AMediaCodec = 0x2000 as *mut AMediaCodec;
    const FAKE_FORMAT: *mut AMediaFormat = 0x3000 as *mut AMediaFormat;

    unsafe fn mock_realloc(p: *mut c_void, bytes: usize) -> *mut c_void {
        if MOCK.lock().unwrap().allocation_fails {
            ptr::null_mut()
        } else {
            unsafe { libc::realloc(p, bytes) }
        }
    }
    unsafe fn mock_extractor_new() -> *mut AMediaExtractor {
        FAKE_EXTRACTOR
    }
    unsafe fn mock_set_data_source_fd(
        _: *mut AMediaExtractor,
        _: c_int,
        _: i64,
        _: i64,
    ) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn mock_get_track_count(_: *mut AMediaExtractor) -> usize {
        1
    }
    unsafe fn mock_get_track_format(_: *mut AMediaExtractor, _: usize) -> *mut AMediaFormat {
        FAKE_FORMAT
    }
    unsafe fn mock_select_track(_: *mut AMediaExtractor, _: usize) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn mock_read_sample_data(_: *mut AMediaExtractor, _: *mut u8, _: usize) -> isize {
        let mut st = MOCK.lock().unwrap();
        if st.samples_left > 0 {
            st.samples_left -= 1;
            4
        } else {
            -1
        }
    }
    unsafe fn mock_get_sample_time(_: *mut AMediaExtractor) -> i64 {
        0
    }
    unsafe fn mock_advance(_: *mut AMediaExtractor) -> bool {
        MOCK.lock().unwrap().samples_left > 0
    }
    unsafe fn mock_extractor_delete(_: *mut AMediaExtractor) -> media_status_t {
        MOCK.lock().unwrap().deleted += 1;
        AMEDIA_OK
    }
    unsafe fn mock_create_decoder(_: *const c_char) -> *mut AMediaCodec {
        FAKE_CODEC
    }
    unsafe fn mock_configure(
        _: *mut AMediaCodec,
        _: *const AMediaFormat,
        _: *mut c_void,
        _: *mut c_void,
        _: u32,
    ) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn mock_codec_start(_: *mut AMediaCodec) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn mock_codec_stop(_: *mut AMediaCodec) -> media_status_t {
        AMEDIA_OK
    }
    unsafe fn mock_codec_delete(_: *mut AMediaCodec) -> media_status_t {
        MOCK.lock().unwrap().deleted += 1;
        AMEDIA_OK
    }
    unsafe fn mock_dequeue_input(_: *mut AMediaCodec, timeout_us: i64) -> isize {
        assert_eq!(timeout_us, 0);
        if MOCK.lock().unwrap().input_done {
            -1
        } else {
            0
        }
    }
    unsafe fn mock_get_input_buffer(
        _: *mut AMediaCodec,
        _: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        unsafe {
            *out_size = size_of_val(&PCM);
        }
        PCM.as_ptr() as *mut u8
    }
    unsafe fn mock_queue_input(
        _: *mut AMediaCodec,
        _: usize,
        _: libc::c_long,
        _: usize,
        _: u64,
        flags: u32,
    ) -> media_status_t {
        let mut st = MOCK.lock().unwrap();
        if st.output_count == 0 {
            st.queued_before_out += 1;
        }
        if (flags & AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM) != 0 {
            st.input_done = true;
        }
        if st.mode == MODE_INPUT_ERROR {
            -1
        } else {
            AMEDIA_OK
        }
    }
    unsafe fn mock_dequeue_output(
        _: *mut AMediaCodec,
        info: *mut AMediaCodecBufferInfo,
        _: i64,
    ) -> isize {
        let mut st = MOCK.lock().unwrap();
        let prev = st.output_count;
        st.output_count += 1;
        if prev == 0 {
            return AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED;
        }
        if st.mode == MODE_TIMEOUT && st.output_count > 2 {
            return AMEDIACODEC_INFO_TRY_AGAIN_LATER;
        }
        let size = if st.mode == MODE_FLOAT_COMPLETE {
            size_of_val(&FLOATING) as i32
        } else {
            size_of_val(&PCM) as i32
        };
        let flags = if st.mode == MODE_TIMEOUT {
            0
        } else {
            AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM
        };
        let offset = if st.mode == MODE_BAD_BUFFER { 100 } else { 0 };
        unsafe {
            *info = AMediaCodecBufferInfo {
                offset,
                size,
                presentation_time_us: 0,
                flags,
            };
        }
        0
    }
    unsafe fn mock_get_output_format(_: *mut AMediaCodec) -> *mut AMediaFormat {
        FAKE_FORMAT
    }
    unsafe fn mock_get_output_buffer(
        _: *mut AMediaCodec,
        _: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        let mode = MOCK.lock().unwrap().mode;
        if mode == MODE_FLOAT_COMPLETE {
            unsafe {
                *out_size = size_of_val(&FLOATING);
            }
            FLOATING.as_ptr() as *mut u8
        } else {
            unsafe {
                *out_size = size_of_val(&PCM);
            }
            PCM.as_ptr() as *mut u8
        }
    }
    unsafe fn mock_release_output(_: *mut AMediaCodec, _: usize, _: bool) -> media_status_t {
        MOCK.lock().unwrap().released += 1;
        AMEDIA_OK
    }
    unsafe fn mock_format_get_string(
        _: *mut AMediaFormat,
        _: *const c_char,
        out: *mut *const c_char,
    ) -> bool {
        unsafe {
            *out = c"audio/opus".as_ptr();
        }
        true
    }
    unsafe fn mock_format_get_int32(
        _: *mut AMediaFormat,
        key: *const c_char,
        out: *mut i32,
    ) -> bool {
        let key_bytes = unsafe { CStr::from_ptr(key) }.to_bytes();
        let mode = MOCK.lock().unwrap().mode;
        let val = if key_bytes == b"channels" {
            2
        } else if key_bytes == b"rate" {
            22050
        } else if mode == MODE_FLOAT_COMPLETE {
            4
        } else {
            2
        };
        unsafe {
            *out = val;
        }
        true
    }
    unsafe fn mock_format_delete(_: *mut AMediaFormat) -> media_status_t {
        MOCK.lock().unwrap().deleted += 1;
        AMEDIA_OK
    }

    fn install_mock_shims() {
        ndk::set_shims(Some(ndk::MediaNdkShims {
            realloc_pcm: mock_realloc,
            extractor_new: mock_extractor_new,
            extractor_set_data_source_fd: mock_set_data_source_fd,
            extractor_get_track_count: mock_get_track_count,
            extractor_get_track_format: mock_get_track_format,
            extractor_select_track: mock_select_track,
            extractor_read_sample_data: mock_read_sample_data,
            extractor_get_sample_time: mock_get_sample_time,
            extractor_advance: mock_advance,
            extractor_delete: mock_extractor_delete,
            codec_create_decoder_by_type: mock_create_decoder,
            codec_configure: mock_configure,
            codec_start: mock_codec_start,
            codec_stop: mock_codec_stop,
            codec_delete: mock_codec_delete,
            codec_dequeue_input_buffer: mock_dequeue_input,
            codec_get_input_buffer: mock_get_input_buffer,
            codec_queue_input_buffer: mock_queue_input,
            codec_dequeue_output_buffer: mock_dequeue_output,
            codec_get_output_format: mock_get_output_format,
            codec_get_output_buffer: mock_get_output_buffer,
            codec_release_output_buffer: mock_release_output,
            format_get_string: mock_format_get_string,
            format_get_int32: mock_format_get_int32,
            format_delete: mock_format_delete,
        }));
    }

    fn write16(buf: &mut [u8], val: u32) {
        buf[0] = val as u8;
        buf[1] = (val >> 8) as u8;
    }

    fn write32(buf: &mut [u8], val: u32) {
        write16(&mut buf[0..2], val);
        write16(&mut buf[2..4], val >> 16);
    }

    fn run_pcm_exhaustive(bits: u32) {
        let samples = if bits == 8 { 256usize } else { 65536usize };
        let bytes = samples * (bits as usize / 8);
        let mut wav = vec![0u8; 44 + bytes];
        wav[0..4].copy_from_slice(b"RIFF");
        write32(&mut wav[4..8], (36 + bytes) as u32);
        wav[8..16].copy_from_slice(b"WAVEfmt ");
        write32(&mut wav[16..20], 16);
        write16(&mut wav[20..22], 1);
        write16(&mut wav[22..24], 2);
        write32(&mut wav[24..28], 22050);
        write16(&mut wav[34..36], bits);
        wav[36..40].copy_from_slice(b"data");
        write32(&mut wav[40..44], bytes as u32);
        for i in 0..samples {
            if bits == 8 {
                wav[44 + i] = i as u8;
            } else {
                write16(&mut wav[44 + i * 2..46 + i * 2], i as u32);
            }
        }
        unsafe {
            assert!(is_wav(wav.as_ptr(), wav.len()));
            let dur = wav_duration(wav.as_ptr(), wav.len());
            assert!((dur - (samples as f64 / 2.0) / 22050.0).abs() < 1e-12);
            let s = decode_wav(wav.as_ptr(), wav.len());
            assert!(!s.is_null());
            assert_eq!((*s).frames as usize, samples / 2);
            assert_eq!((*s).channels, 2);
            assert_eq!((*s).rate, 22050);
            for i in 0..samples {
                let expected = if bits == 8 {
                    ((i as i32 - 128) * 256) as i16
                } else {
                    i as i16
                };
                assert_eq!(*(*s).pcm.add(i), expected);
            }
            assert_eq!(sound_bytes(s), samples * 2);
            sound_release(s);
        }
    }

    #[test]
    fn exhaustive_pcm_8_and_16() {
        run_pcm_exhaustive(8);
        run_pcm_exhaustive(16);
    }

    #[test]
    fn mediacodec_eos_float_timeout_oom_invalid_and_pipeline() {
        let _guard = TEST_LOCK.lock().unwrap();
        install_mock_shims();

        for i in 0..7 {
            let mode = match i {
                5 => MODE_COMPLETE,
                6 => MODE_PIPELINE,
                other => other,
            };
            let allocation_fails = i == 5;
            {
                let mut st = MOCK.lock().unwrap();
                *st = MockState {
                    mode,
                    allocation_fails,
                    output_count: 0,
                    released: 0,
                    deleted: 0,
                    samples_left: if mode == MODE_PIPELINE { 4 } else { 0 },
                    queued_before_out: 0,
                    input_done: false,
                };
            }
            let mut error = [0 as c_char; 160];
            let s = unsafe { decode_media(3, 0, 100, error.as_mut_ptr(), error.len()) };
            let err_str = unsafe { CStr::from_ptr(error.as_ptr()) }.to_str().unwrap();

            if (mode == MODE_COMPLETE || mode == MODE_PIPELINE) && !allocation_fails {
                assert!(!s.is_null());
                assert!(err_str.is_empty());
                unsafe {
                    assert_eq!((*s).frames, 2);
                    let got = core::slice::from_raw_parts((*s).pcm, 4);
                    assert_eq!(got, &PCM);
                }
                if mode == MODE_PIPELINE {
                    assert_eq!(MOCK.lock().unwrap().queued_before_out, 5);
                }
            } else if mode == MODE_FLOAT_COMPLETE {
                assert!(!s.is_null());
                assert!(err_str.is_empty());
                unsafe {
                    assert_eq!((*s).frames, 2);
                    assert_eq!(*(*s).pcm.add(0), -32767);
                    assert_eq!(*(*s).pcm.add(2), 32767);
                }
            } else {
                assert!(s.is_null());
                assert!(!err_str.is_empty());
                let expected = if allocation_fails {
                    "memory"
                } else if mode == MODE_TIMEOUT {
                    "end of stream"
                } else if mode == MODE_INPUT_ERROR {
                    "input packet"
                } else {
                    "invalid PCM"
                };
                assert!(
                    err_str.contains(expected),
                    "mode={mode} oom={allocation_fails} err={err_str:?} expected={expected:?}"
                );
            }

            let st = MOCK.lock().unwrap();
            assert_eq!(st.deleted, 3 + i32::from(mode != MODE_INPUT_ERROR));
            if mode != MODE_INPUT_ERROR {
                assert_eq!(st.released, 1);
            }
            unsafe {
                sound_release(s);
            }
        }
        ndk::set_shims(None);
    }

    fn build_ogg_page(granule: i64, payload: &[u8]) -> Vec<u8> {
        let mut segments = Vec::new();
        let mut rem = payload.len();
        while rem >= 255 {
            segments.push(255u8);
            rem -= 255;
        }
        segments.push(rem as u8);
        let mut page = Vec::with_capacity(27 + segments.len() + payload.len());
        page.extend_from_slice(b"OggS");
        page.push(0); // version
        page.push(0); // header type
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&1u32.to_le_bytes()); // serial
        page.extend_from_slice(&0u32.to_le_bytes()); // sequence
        page.extend_from_slice(&0u32.to_le_bytes()); // checksum
        page.push(segments.len() as u8);
        page.extend_from_slice(&segments);
        page.extend_from_slice(payload);
        page
    }

    fn build_synthetic_opus(pre_skip: u16, granule: i64, tags: &[&str]) -> Vec<u8> {
        let mut head = Vec::new();
        head.extend_from_slice(b"OpusHead");
        head.push(1); // version
        head.push(2); // channels
        head.extend_from_slice(&pre_skip.to_le_bytes());
        head.extend_from_slice(&48000u32.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.push(0);

        let mut comment = Vec::new();
        comment.extend_from_slice(b"OpusTags");
        let vendor = b"director64";
        comment.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        comment.extend_from_slice(vendor);
        comment.extend_from_slice(&(tags.len() as u32).to_le_bytes());
        for tag in tags {
            let b = tag.as_bytes();
            comment.extend_from_slice(&(b.len() as u32).to_le_bytes());
            comment.extend_from_slice(b);
        }

        let mut ogg = build_ogg_page(0, &head);
        ogg.extend_from_slice(&build_ogg_page(0, &comment));
        ogg.extend_from_slice(&build_ogg_page(granule, &[0xFC, 0xFF, 0xFE]));
        ogg
    }

    #[test]
    fn opus_source_framing_and_bounds() {
        let ogg = build_synthetic_opus(
            312,
            48312,
            &["D64_SOURCE_RATE=22050", "D64_SOURCE_FRAMES=7789"],
        );
        let mut rate = 0u32;
        let mut frames = 0u32;
        unsafe {
            assert!(opus_source(ogg.as_ptr(), ogg.len(), &mut rate, &mut frames));
            assert_eq!((rate, frames), (22050, 7789));
            assert_eq!(
                wav_duration(ogg.as_ptr(), ogg.len()),
                7789.0 / 22050.0
            );
            // Truncation never yields trusted source metadata.
            for n in 0..60.min(ogg.len()) {
                assert!(!opus_source(ogg.as_ptr(), n, &mut rate, &mut frames));
            }
            let decoded = new_sound(2, 48000, ((frames as u64) * 48000 / (rate as u64) + 1) as u32);
            assert!(!decoded.is_null());
            for i in 0..(*decoded).frames as usize {
                *(*decoded).pcm.add(i * 2) = 1234;
                *(*decoded).pcm.add(i * 2 + 1) = -2345;
            }
            let bounded = sound_source_bounds(decoded, ogg.as_ptr(), ogg.len());
            assert!(!bounded.is_null());
            assert_eq!((*bounded).rate, 22050);
            assert_eq!((*bounded).frames, 7789);
            for i in 0..7789usize {
                assert_eq!(*(*bounded).pcm.add(i * 2), 1234);
                assert_eq!(*(*bounded).pcm.add(i * 2 + 1), -2345);
            }
            sound_release(bounded);
        }

        // Without D64_SOURCE_* tags, wav_duration falls back to Ogg granule - pre_skip.
        let untagged = build_synthetic_opus(312, 48312, &["ENCODER=test"]);
        unsafe {
            assert!(!opus_source(
                untagged.as_ptr(),
                untagged.len(),
                &mut rate,
                &mut frames
            ));
            assert!((wav_duration(untagged.as_ptr(), untagged.len()) - 1.0).abs() < 1e-12);
        }

        // Zero rate or malformed digits rejected.
        let zero_rate = build_synthetic_opus(0, 48000, &["D64_SOURCE_RATE=0", "D64_SOURCE_FRAMES=10"]);
        assert_eq!(opus_source_slice(&zero_rate), None);
        let bad_digits =
            build_synthetic_opus(0, 48000, &["D64_SOURCE_RATE=22050a", "D64_SOURCE_FRAMES=10"]);
        assert_eq!(opus_source_slice(&bad_digits), None);
        let overflow = build_synthetic_opus(
            0,
            48000,
            &["D64_SOURCE_RATE=22050", "D64_SOURCE_FRAMES=99999999999"],
        );
        assert_eq!(opus_source_slice(&overflow), None);
    }

    #[test]
    fn ogg_opus_progressive_decoder_matches_full_decode() {
        // 120 ms 440 Hz sine wave encoded as Ogg Opus (6 packets, pre_skip=312, granule=6072 -> 5760 frames @ 48 kHz).
        const OGG_440HZ: &[u8] = &[
            79, 103, 103, 83, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 132, 77, 65, 116, 0, 0, 0, 0, 29,
            239, 158, 183, 1, 19, 79, 112, 117, 115, 72, 101, 97, 100, 1, 1, 56, 1, 128, 187, 0,
            0, 0, 0, 0, 79, 103, 103, 83, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 132, 77, 65, 116, 1, 0,
            0, 0, 8, 173, 183, 141, 1, 62, 79, 112, 117, 115, 84, 97, 103, 115, 13, 0, 0, 0, 76,
            97, 118, 102, 54, 50, 46, 49, 50, 46, 49, 48, 51, 1, 0, 0, 0, 29, 0, 0, 0, 101, 110,
            99, 111, 100, 101, 114, 61, 76, 97, 118, 99, 54, 50, 46, 50, 56, 46, 49, 48, 51, 32,
            108, 105, 98, 111, 112, 117, 115, 79, 103, 103, 83, 0, 4, 184, 23, 0, 0, 0, 0, 0, 0,
            132, 77, 65, 116, 2, 0, 0, 0, 191, 253, 101, 36, 7, 69, 59, 50, 55, 50, 50, 32, 120,
            130, 1, 183, 108, 71, 36, 234, 2, 70, 111, 250, 182, 3, 140, 129, 52, 214, 232, 94,
            1, 235, 27, 177, 94, 239, 201, 120, 24, 242, 10, 179, 33, 65, 204, 209, 166, 159,
            225, 138, 155, 134, 157, 107, 129, 234, 4, 158, 235, 64, 138, 43, 71, 80, 40, 9, 208,
            70, 83, 0, 116, 77, 182, 159, 122, 195, 244, 0, 249, 120, 163, 63, 247, 172, 152,
            133, 3, 92, 38, 10, 87, 159, 138, 242, 141, 61, 108, 133, 76, 192, 19, 234, 65, 182,
            97, 231, 119, 251, 119, 20, 204, 88, 117, 175, 53, 18, 199, 247, 11, 33, 5, 120, 91,
            225, 70, 120, 178, 245, 226, 125, 143, 181, 120, 250, 105, 41, 211, 203, 120, 155,
            163, 18, 81, 69, 0, 172, 227, 81, 155, 115, 33, 188, 239, 145, 135, 253, 198, 134,
            36, 102, 52, 73, 200, 183, 216, 96, 236, 174, 25, 13, 122, 134, 200, 146, 14, 95,
            133, 149, 73, 130, 133, 221, 70, 62, 246, 148, 41, 139, 120, 155, 163, 17, 180, 28,
            191, 82, 40, 129, 123, 57, 150, 185, 100, 125, 174, 112, 23, 212, 222, 223, 112, 86,
            149, 57, 16, 91, 21, 15, 206, 209, 74, 18, 18, 195, 207, 66, 15, 151, 80, 44, 166,
            245, 105, 87, 205, 247, 211, 91, 206, 181, 68, 149, 2, 120, 155, 163, 95, 117, 156,
            252, 73, 51, 191, 113, 173, 143, 118, 124, 217, 0, 199, 97, 40, 66, 252, 204, 89,
            219, 122, 229, 46, 136, 78, 192, 143, 94, 28, 118, 221, 133, 126, 19, 112, 59, 217,
            48, 22, 121, 185, 93, 201, 2, 157, 120, 155, 163, 23, 75, 221, 182, 148, 155, 4, 201,
            241, 181, 122, 102, 222, 15, 216, 99, 35, 36, 118, 240, 29, 213, 13, 41, 110, 74, 19,
            125, 173, 73, 155, 105, 207, 74, 92, 219, 176, 223, 219, 25, 59, 253, 116, 152, 131,
            234, 164, 120, 6, 106, 230, 131, 249, 76, 84, 28, 222, 169, 95, 254, 104, 248, 185,
            225, 51, 114, 193, 21, 113, 72, 170, 128, 164, 46, 66, 245, 83, 1, 126,
        ];
        assert!(is_ogg_opus_slice(OGG_440HZ));
        let mut dec = OggOpusDecoder::open(OGG_440HZ).expect("open valid Ogg Opus");
        assert_eq!(dec.out_channels, 1);
        assert_eq!(dec.total_frames, 5760);

        let mut prog_pcm = vec![0i16; dec.total_frames as usize];
        let more = unsafe { dec.decode_into(prog_pcm.as_mut_ptr(), 1920) }.expect("prime chunk");
        assert!(more, "should have remaining packets after 40 ms prime");
        assert!(dec.written_frames() >= 1920 && dec.written_frames() < 5760);
        let more = unsafe { dec.decode_into(prog_pcm.as_mut_ptr(), dec.total_frames) }
            .expect("rest of stream");
        assert!(!more);
        assert_eq!(dec.written_frames(), 5760);

        let peak = prog_pcm.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 3000, "expected audible 440 Hz tone, got peak={peak}");

        let (full, sr) = decode_ogg_opus_full(OGG_440HZ).expect("full decode");
        assert_eq!(sr, 48000);
        unsafe {
            assert_eq!((*full).frames, 5760);
            let full_slice = core::slice::from_raw_parts((*full).pcm, 5760);
            assert_eq!(full_slice, prog_pcm.as_slice());
            sound_release(full);
        }
    }
}
