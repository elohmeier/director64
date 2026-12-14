//! Director digital video player for Android (MediaCodec + AImageReader).
//!
//! Port of `platforms/android/jni/video.c` and `platforms/android/jni/video.h`.
//! One player per runtime-assigned host identity (sprite). The runtime tells
//! each player its time every service step; the player decodes with MediaCodec
//! up to the frame for that time and keeps it for the compositor (either as
//! planar YUV420 for GPU conversion or as BT.601 RGBA8888), and plays the
//! movie's sound in step with it.

#![allow(
    non_camel_case_types,
    non_snake_case,
    non_upper_case_globals,
    dead_code,
    clippy::missing_safety_doc
)]

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char, c_int, c_long, c_uint, c_void};
use core::ptr::{self, null, null_mut};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use director64_runtime::c_abi::wc_video_yuv_t;

// ---- Cross-module C-ABI types matching packs.h, json.h, mixer.h ----

pub use crate::packs::{AAsset, pack_entry_t, pack_t};
use crate::packs::pack_find;

#[inline]
unsafe fn pack_data(pack: *const pack_t, entry: *const pack_entry_t) -> *const u8 {
    unsafe { (*pack).blob.add((*entry).offset as usize) }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct json_token_t {
    pub r#type: c_int,
    pub start: usize,
    pub end: usize,
    pub size: c_uint,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct json_t {
    pub text: *const c_char,
    pub tokens: *mut json_token_t,
    pub count: c_uint,
}

unsafe extern "C" {
    fn json_parse(j: *mut json_t, text: *const c_char, length: usize) -> bool;
    fn json_free(j: *mut json_t);
    fn json_next(j: *const json_t, index: c_uint) -> c_uint;
    fn json_get(j: *const json_t, index: c_uint, key: *const c_char) -> c_uint;
    fn json_item(j: *const json_t, index: c_uint, n: c_uint) -> c_uint;
    fn json_number(j: *const json_t, index: c_uint) -> f64;
    fn json_string(j: *const json_t, index: c_uint, out: *mut c_char, cap: usize) -> usize;

    fn audio_duration(name: *const c_char) -> f64;
    fn audio_play_video(sprite: c_uint, name: *const c_char, offset: f64);
    fn audio_video_rate(sprite: c_uint, rate: f64, gain: f32);
    fn audio_stop_video(sprite: c_uint);
}

// ---- NDK MediaCodec / AImageReader types and constants ----

pub type media_status_t = c_int;

#[repr(C)]
pub struct AMediaCodec {
    pub _unused: c_int,
}

#[repr(C)]
pub struct AMediaFormat {
    pub _unused: c_int,
}

#[repr(C)]
pub struct AImageReader {
    pub _unused: c_int,
}

#[repr(C)]
pub struct AImage {
    pub _unused: c_int,
}

#[repr(C)]
pub struct ANativeWindow {
    pub _unused: c_int,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct AMediaCodecBufferInfo {
    pub offset: i32,
    pub size: i32,
    pub presentationTimeUs: i64,
    pub flags: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
pub struct AImageCropRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

const AMEDIA_OK: media_status_t = 0;
const AMEDIACODEC_INFO_TRY_AGAIN_LATER: isize = -1;
const AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED: isize = -2;
const AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED: isize = -3;
const AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE: media_status_t = -30001;
const AIMAGE_FORMAT_YUV_420_888: i32 = 35;

const ANDROID_LOG_ERROR: c_int = 6;

// ---- Platform MediaCodec / ImageReader backend ----

#[cfg(target_os = "android")]
mod media {
    use super::*;

    #[link(name = "log")]
    unsafe extern "C" {
        pub fn __android_log_print(
            prio: c_int,
            tag: *const c_char,
            fmt: *const c_char,
            ...
        ) -> c_int;
    }

    #[link(name = "mediandk")]
    unsafe extern "C" {
        pub static AMEDIAFORMAT_KEY_MIME: *const c_char;
        pub static AMEDIAFORMAT_KEY_WIDTH: *const c_char;
        pub static AMEDIAFORMAT_KEY_HEIGHT: *const c_char;
        pub static AMEDIAFORMAT_KEY_MAX_INPUT_SIZE: *const c_char;

        pub fn AImageReader_new(
            width: i32,
            height: i32,
            format: i32,
            max_images: i32,
            reader: *mut *mut AImageReader,
        ) -> media_status_t;
        pub fn AImageReader_getWindow(
            reader: *mut AImageReader,
            window: *mut *mut ANativeWindow,
        ) -> media_status_t;
        pub fn AImageReader_delete(reader: *mut AImageReader);
        pub fn AImageReader_acquireLatestImage(
            reader: *mut AImageReader,
            image: *mut *mut AImage,
        ) -> media_status_t;

        pub fn AImage_getWidth(image: *const AImage, width: *mut i32) -> media_status_t;
        pub fn AImage_getHeight(image: *const AImage, height: *mut i32) -> media_status_t;
        pub fn AImage_getCropRect(
            image: *const AImage,
            rect: *mut AImageCropRect,
        ) -> media_status_t;
        pub fn AImage_getPlaneData(
            image: *const AImage,
            plane_idx: c_int,
            data: *mut *mut u8,
            data_length: *mut c_int,
        ) -> media_status_t;
        pub fn AImage_getPlaneRowStride(
            image: *const AImage,
            plane_idx: c_int,
            row_stride: *mut c_int,
        ) -> media_status_t;
        pub fn AImage_getPlanePixelStride(
            image: *const AImage,
            plane_idx: c_int,
            pixel_stride: *mut c_int,
        ) -> media_status_t;
        pub fn AImage_getTimestamp(image: *const AImage, timestamp_ns: *mut i64) -> media_status_t;
        pub fn AImage_delete(image: *mut AImage);

        pub fn AMediaFormat_new() -> *mut AMediaFormat;
        pub fn AMediaFormat_setString(
            format: *mut AMediaFormat,
            name: *const c_char,
            value: *const c_char,
        );
        pub fn AMediaFormat_setInt32(format: *mut AMediaFormat, name: *const c_char, value: i32);
        pub fn AMediaFormat_delete(format: *mut AMediaFormat) -> media_status_t;

        pub fn AMediaCodec_createDecoderByType(mime_type: *const c_char) -> *mut AMediaCodec;
        pub fn AMediaCodec_configure(
            codec: *mut AMediaCodec,
            format: *const AMediaFormat,
            surface: *mut ANativeWindow,
            crypto: *mut c_void,
            flags: u32,
        ) -> media_status_t;
        pub fn AMediaCodec_start(codec: *mut AMediaCodec) -> media_status_t;
        pub fn AMediaCodec_stop(codec: *mut AMediaCodec) -> media_status_t;
        pub fn AMediaCodec_delete(codec: *mut AMediaCodec) -> media_status_t;
        pub fn AMediaCodec_flush(codec: *mut AMediaCodec) -> media_status_t;
        pub fn AMediaCodec_dequeueInputBuffer(codec: *mut AMediaCodec, timeout_us: i64) -> isize;
        pub fn AMediaCodec_getInputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            out_size: *mut usize,
        ) -> *mut u8;
        pub fn AMediaCodec_queueInputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            offset: c_long,
            size: usize,
            time: u64,
            flags: u32,
        ) -> media_status_t;
        pub fn AMediaCodec_dequeueOutputBuffer(
            codec: *mut AMediaCodec,
            info: *mut AMediaCodecBufferInfo,
            timeout_us: i64,
        ) -> isize;
        pub fn AMediaCodec_releaseOutputBuffer(
            codec: *mut AMediaCodec,
            idx: usize,
            render: bool,
        ) -> media_status_t;
    }

    pub unsafe fn key_mime() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_MIME }
    }
    pub unsafe fn key_width() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_WIDTH }
    }
    pub unsafe fn key_height() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_HEIGHT }
    }
    pub unsafe fn key_max_input_size() -> *const c_char {
        unsafe { AMEDIAFORMAT_KEY_MAX_INPUT_SIZE }
    }

    pub unsafe fn log_error(msg: &str) {
        let mut buf = [0u8; 320];
        let n = msg.len().min(buf.len() - 1);
        buf[..n].copy_from_slice(&msg.as_bytes()[..n]);
        buf[n] = 0;
        unsafe {
            __android_log_print(
                ANDROID_LOG_ERROR,
                c"director64".as_ptr(),
                c"%s".as_ptr(),
                buf.as_ptr() as *const c_char,
            );
        }
    }
}

#[cfg(not(target_os = "android"))]
mod media {
    use super::*;
    use std::sync::Mutex;

    #[derive(Clone)]
    pub struct MockState {
        pub ready_pts: [i64; 32],
        pub image_pts: i64,
        pub remaining: c_int,
        pub cursor: c_int,
        pub released: c_int,
        pub displayed: c_int,
        pub output_error: c_int,
        pub input_error: c_int,
        pub input_available: c_int,
        pub input_buf_cap: usize,
        pub input_queue_error: bool,
        pub queued_inputs: usize,
        pub image_ready: bool,
        pub bad_plane: bool,
        pub flushes: c_int,
        pub flush_error: bool,
        pub img_width: i32,
        pub img_height: i32,
        pub crop: AImageCropRect,
        pub plane_data: [Vec<u8>; 3],
        pub row_stride: [c_int; 3],
        pub pixel_stride: [c_int; 3],
        pub input_buf: Vec<u8>,
        pub configure_fail: bool,
    }

    impl Default for MockState {
        fn default() -> Self {
            Self {
                ready_pts: [0; 32],
                image_pts: 0,
                remaining: 0,
                cursor: 0,
                released: 0,
                displayed: 0,
                output_error: 0,
                input_error: 0,
                input_available: 0,
                input_buf_cap: 1024,
                input_queue_error: false,
                queued_inputs: 0,
                image_ready: false,
                bad_plane: false,
                flushes: 0,
                flush_error: false,
                img_width: 1,
                img_height: 1,
                crop: AImageCropRect {
                    left: 0,
                    top: 0,
                    right: 1,
                    bottom: 1,
                },
                plane_data: [vec![128], vec![128], vec![128]],
                row_stride: [1, 1, 1],
                pixel_stride: [1, 1, 1],
                input_buf: vec![0; 1024],
                configure_fail: false,
            }
        }
    }

    pub static MOCK: Mutex<Option<MockState>> = Mutex::new(None);

    // Dummy singleton objects for non-null handles in mock mode.
    static mut DUMMY_CODEC: AMediaCodec = AMediaCodec { _unused: 0 };
    static mut DUMMY_FORMAT: AMediaFormat = AMediaFormat { _unused: 0 };
    static mut DUMMY_READER: AImageReader = AImageReader { _unused: 0 };
    static mut DUMMY_WINDOW: ANativeWindow = ANativeWindow { _unused: 0 };
    static mut DUMMY_IMAGE: AImage = AImage { _unused: 0 };

    pub fn with_mock<R>(f: impl FnOnce(&mut MockState) -> R) -> R {
        let mut guard = MOCK.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.get_or_insert_with(MockState::default);
        f(state)
    }

    pub fn reset_mock() {
        let mut guard = MOCK.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(MockState::default());
    }

    pub unsafe fn key_mime() -> *const c_char {
        c"mime".as_ptr()
    }
    pub unsafe fn key_width() -> *const c_char {
        c"width".as_ptr()
    }
    pub unsafe fn key_height() -> *const c_char {
        c"height".as_ptr()
    }
    pub unsafe fn key_max_input_size() -> *const c_char {
        c"max-input-size".as_ptr()
    }

    pub unsafe fn log_error(_msg: &str) {}

    pub unsafe fn AImageReader_new(
        _width: i32,
        _height: i32,
        _format: i32,
        _max_images: i32,
        reader: *mut *mut AImageReader,
    ) -> media_status_t {
        if with_mock(|m| m.configure_fail) {
            return -1;
        }
        unsafe {
            *reader = ptr::addr_of_mut!(DUMMY_READER);
        }
        AMEDIA_OK
    }

    pub unsafe fn AImageReader_getWindow(
        _reader: *mut AImageReader,
        window: *mut *mut ANativeWindow,
    ) -> media_status_t {
        unsafe {
            *window = ptr::addr_of_mut!(DUMMY_WINDOW);
        }
        AMEDIA_OK
    }

    pub unsafe fn AImageReader_delete(_reader: *mut AImageReader) {}

    pub unsafe fn AImageReader_acquireLatestImage(
        _reader: *mut AImageReader,
        image: *mut *mut AImage,
    ) -> media_status_t {
        with_mock(|m| {
            if !m.image_ready {
                return AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE;
            }
            m.image_ready = false;
            unsafe {
                *image = ptr::addr_of_mut!(DUMMY_IMAGE);
            }
            AMEDIA_OK
        })
    }

    pub unsafe fn AImage_getWidth(_image: *const AImage, width: *mut i32) -> media_status_t {
        with_mock(|m| unsafe {
            *width = m.img_width;
        });
        AMEDIA_OK
    }

    pub unsafe fn AImage_getHeight(_image: *const AImage, height: *mut i32) -> media_status_t {
        with_mock(|m| unsafe {
            *height = m.img_height;
        });
        AMEDIA_OK
    }

    pub unsafe fn AImage_getCropRect(
        _image: *const AImage,
        rect: *mut AImageCropRect,
    ) -> media_status_t {
        with_mock(|m| unsafe {
            *rect = m.crop;
        });
        AMEDIA_OK
    }

    pub unsafe fn AImage_getPlaneData(
        _image: *const AImage,
        plane_idx: c_int,
        data: *mut *mut u8,
        data_length: *mut c_int,
    ) -> media_status_t {
        with_mock(|m| {
            let idx = plane_idx as usize;
            if idx >= 3 {
                return -1;
            }
            unsafe {
                *data = m.plane_data[idx].as_mut_ptr();
                *data_length = if m.bad_plane {
                    0
                } else {
                    m.plane_data[idx].len() as c_int
                };
            }
            AMEDIA_OK
        })
    }

    pub unsafe fn AImage_getPlaneRowStride(
        _image: *const AImage,
        plane_idx: c_int,
        row_stride: *mut c_int,
    ) -> media_status_t {
        with_mock(|m| {
            let idx = plane_idx as usize;
            if idx >= 3 {
                return -1;
            }
            unsafe {
                *row_stride = m.row_stride[idx];
            }
            AMEDIA_OK
        })
    }

    pub unsafe fn AImage_getPlanePixelStride(
        _image: *const AImage,
        plane_idx: c_int,
        pixel_stride: *mut c_int,
    ) -> media_status_t {
        with_mock(|m| {
            let idx = plane_idx as usize;
            if idx >= 3 {
                return -1;
            }
            unsafe {
                *pixel_stride = m.pixel_stride[idx];
            }
            AMEDIA_OK
        })
    }

    pub unsafe fn AImage_getTimestamp(
        _image: *const AImage,
        timestamp_ns: *mut i64,
    ) -> media_status_t {
        with_mock(|m| unsafe {
            *timestamp_ns = m.image_pts * 1000;
        });
        AMEDIA_OK
    }

    pub unsafe fn AImage_delete(_image: *mut AImage) {}

    pub unsafe fn AMediaFormat_new() -> *mut AMediaFormat {
        ptr::addr_of_mut!(DUMMY_FORMAT)
    }
    pub unsafe fn AMediaFormat_setString(
        _format: *mut AMediaFormat,
        _name: *const c_char,
        _value: *const c_char,
    ) {
    }
    pub unsafe fn AMediaFormat_setInt32(
        _format: *mut AMediaFormat,
        _name: *const c_char,
        _value: i32,
    ) {
    }
    pub unsafe fn AMediaFormat_delete(_format: *mut AMediaFormat) -> media_status_t {
        AMEDIA_OK
    }

    pub unsafe fn AMediaCodec_createDecoderByType(_mime_type: *const c_char) -> *mut AMediaCodec {
        if with_mock(|m| m.configure_fail) {
            return null_mut();
        }
        ptr::addr_of_mut!(DUMMY_CODEC)
    }

    pub unsafe fn AMediaCodec_configure(
        _codec: *mut AMediaCodec,
        _format: *const AMediaFormat,
        _surface: *mut ANativeWindow,
        _crypto: *mut c_void,
        _flags: u32,
    ) -> media_status_t {
        AMEDIA_OK
    }
    pub unsafe fn AMediaCodec_start(_codec: *mut AMediaCodec) -> media_status_t {
        AMEDIA_OK
    }
    pub unsafe fn AMediaCodec_stop(_codec: *mut AMediaCodec) -> media_status_t {
        AMEDIA_OK
    }
    pub unsafe fn AMediaCodec_delete(_codec: *mut AMediaCodec) -> media_status_t {
        AMEDIA_OK
    }

    pub unsafe fn AMediaCodec_flush(_codec: *mut AMediaCodec) -> media_status_t {
        with_mock(|m| {
            m.flushes += 1;
            if m.flush_error { -10000 } else { AMEDIA_OK }
        })
    }

    pub unsafe fn AMediaCodec_dequeueInputBuffer(
        _codec: *mut AMediaCodec,
        _timeout_us: i64,
    ) -> isize {
        with_mock(|m| {
            if m.input_error != 0 {
                return -10000;
            }
            if m.input_available > 0 {
                m.input_available -= 1;
                return 0;
            }
            AMEDIACODEC_INFO_TRY_AGAIN_LATER
        })
    }

    pub unsafe fn AMediaCodec_getInputBuffer(
        _codec: *mut AMediaCodec,
        _idx: usize,
        out_size: *mut usize,
    ) -> *mut u8 {
        with_mock(|m| {
            if m.input_buf.len() < m.input_buf_cap {
                m.input_buf.resize(m.input_buf_cap, 0);
            }
            unsafe {
                if !out_size.is_null() {
                    *out_size = m.input_buf_cap;
                }
            }
            if m.input_buf_cap == 0 {
                null_mut()
            } else {
                m.input_buf.as_mut_ptr()
            }
        })
    }

    pub unsafe fn AMediaCodec_queueInputBuffer(
        _codec: *mut AMediaCodec,
        _idx: usize,
        _offset: c_long,
        _size: usize,
        _time: u64,
        _flags: u32,
    ) -> media_status_t {
        with_mock(|m| {
            if m.input_queue_error {
                return -10000;
            }
            m.queued_inputs += 1;
            AMEDIA_OK
        })
    }

    pub unsafe fn AMediaCodec_dequeueOutputBuffer(
        _codec: *mut AMediaCodec,
        info: *mut AMediaCodecBufferInfo,
        _timeout_us: i64,
    ) -> isize {
        with_mock(|m| {
            if m.output_error != 0 {
                return -10000;
            }
            if m.remaining == 0 {
                return AMEDIACODEC_INFO_TRY_AGAIN_LATER;
            }
            m.remaining -= 1;
            let idx = m.cursor;
            m.cursor += 1;
            unsafe {
                *info = AMediaCodecBufferInfo {
                    offset: 0,
                    size: 0,
                    presentationTimeUs: m.ready_pts[idx as usize],
                    flags: 0,
                };
            }
            idx as isize
        })
    }

    pub unsafe fn AMediaCodec_releaseOutputBuffer(
        _codec: *mut AMediaCodec,
        idx: usize,
        show: bool,
    ) -> media_status_t {
        with_mock(|m| {
            m.released += 1;
            if show {
                m.displayed += 1;
                m.image_pts = m.ready_pts[idx];
                m.image_ready = true;
            }
            AMEDIA_OK
        })
    }
}

// ---- Player state & constants ----

const PLAYERS: usize = 8;
const IMAGES: i32 = 4;
const PUMP_BUFFERS: usize = 8;
// Detect silent MediaCodec starvation (e.g. hardware decoder rejecting
// unsupported profiles without returning a dequeue error).
const STARVE_FED_MIN: c_uint = 15;
const STARVE_PUMPS_MIN: c_uint = 180;

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct video_chunk_t {
    microseconds: i64,
    key: bool,
    offset: u32,
    size: u32,
}

#[repr(C)]
struct player_t {
    width: c_uint,
    height: c_uint,
    max_frame_size: u32,
    data: *const u8,
    frames: *mut video_chunk_t,
    count: c_uint,
    codec: *mut AMediaCodec,
    reader: *mut AImageReader,
    mime: *const c_char,
    fed: c_int,
    wanted: c_int,
    fed_since_seek: c_uint,
    starved_pumps: c_uint,
    shown_at: i64,
    floor_at: i64,
    pixels: *mut u32,
    y_plane: *mut u8,
    u_plane: *mut u8,
    v_plane: *mut u8,
    yuv_w: c_uint,
    yuv_h: c_uint,
    frame_rev: c_uint,
    yuv_valid: bool,
    pixels_valid: bool,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct entry_t {
    sprite: c_uint,
    player: *mut player_t,
    asset: [c_char; 64],
    sound: [c_char; 64],
    audio_duration: f64,
    serial: c_uint,
    open: bool,
    playing: bool,
}

impl entry_t {
    const fn empty() -> Self {
        Self {
            sprite: 0,
            player: null_mut(),
            asset: [0; 64],
            sound: [0; 64],
            audio_duration: -1.0,
            serial: 0,
            open: false,
            playing: false,
        }
    }
}

struct SyncCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for SyncCell<T> {}

struct VideoState {
    pack: *const pack_t,
    entries: [entry_t; PLAYERS],
    revision: c_uint,
    failure: [c_char; 256],
}

impl VideoState {
    const fn new() -> Self {
        Self {
            pack: null(),
            entries: [entry_t::empty(); PLAYERS],
            revision: 0,
            failure: [0; 256],
        }
    }
}

static STATE: SyncCell<VideoState> = SyncCell(UnsafeCell::new(VideoState::new()));
static STAT_FED: AtomicU64 = AtomicU64::new(0);
static STAT_DECODED: AtomicU64 = AtomicU64::new(0);
static STAT_ACTIVE: AtomicU32 = AtomicU32::new(0);

#[inline]
unsafe fn state_mut() -> *mut VideoState {
    STATE.0.get()
}

#[inline]
unsafe fn failure_is_set() -> bool {
    unsafe { (*state_mut()).failure[0] != 0 }
}

unsafe fn set_failure(msg: &str) {
    unsafe {
        let dst = &mut (*state_mut()).failure;
        let bytes = msg.as_bytes();
        let n = bytes.len().min(dst.len() - 1);
        for i in 0..n {
            dst[i] = bytes[i] as c_char;
        }
        dst[n] = 0;
    }
}

unsafe fn copy_cstr(dst: &mut [c_char], src: *const c_char) {
    if dst.is_empty() {
        return;
    }
    if src.is_null() {
        dst[0] = 0;
        return;
    }
    unsafe {
        let mut i = 0;
        while i + 1 < dst.len() {
            let b = *src.add(i);
            dst[i] = b;
            if b == 0 {
                return;
            }
            i += 1;
        }
        dst[i] = 0;
    }
}

unsafe fn cstr_to_str<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    unsafe { CStr::from_ptr(p).to_str().unwrap_or("") }
}

// ---- Container parsing & codec configuration ----

// The importer's container: a u32 header length, a JSON header {codec,
// width, height, frames: [[microseconds, key, offset, size]]}, the chunks.
unsafe fn parse(p: *mut player_t, bytes: *const u8, length: u32) -> bool {
    if length < 4 || bytes.is_null() {
        return false;
    }
    unsafe {
        let header = (*bytes as u32)
            | ((*bytes.add(1) as u32) << 8)
            | ((*bytes.add(2) as u32) << 16)
            | ((*bytes.add(3) as u32) << 24);
        if header > length - 4 {
            return false;
        }
        let mut json = json_t {
            text: null(),
            tokens: null_mut(),
            count: 0,
        };
        if !json_parse(&mut json, bytes.add(4) as *const c_char, header as usize) {
            return false;
        }
        let mut codec = [0 as c_char; 32];
        json_string(
            &json,
            json_get(&json, 0, c"codec".as_ptr()),
            codec.as_mut_ptr(),
            codec.len(),
        );
        let codec_str = cstr_to_str(codec.as_ptr());
        (*p).mime = if codec_str == "vp8" {
            c"video/x-vnd.on2.vp8".as_ptr()
        } else if codec_str.starts_with("avc1") {
            c"video/avc".as_ptr()
        } else if codec_str.starts_with("vp09") {
            c"video/x-vnd.on2.vp9".as_ptr()
        } else {
            null()
        };
        (*p).width = json_number(&json, json_get(&json, 0, c"width".as_ptr())) as c_uint;
        (*p).height = json_number(&json, json_get(&json, 0, c"height".as_ptr())) as c_uint;
        let frames = json_get(&json, 0, c"frames".as_ptr());
        (*p).count = if frames != 0 {
            (*json.tokens.add(frames as usize)).size
        } else {
            0
        };
        let alloc_count = if (*p).count != 0 {
            (*p).count as usize
        } else {
            1
        };
        (*p).frames = libc::calloc(alloc_count, size_of::<video_chunk_t>()) as *mut video_chunk_t;
        (*p).data = bytes.add(4 + header as usize);
        let data_length = length - 4 - header;
        let mut ok = !(*p).mime.is_null() && !(*p).frames.is_null() && (*p).count != 0;
        let mut at = frames + 1;
        let mut i: c_uint = 0;
        while ok && i < (*p).count {
            let c = (*p).frames.add(i as usize);
            (*c).microseconds = json_number(&json, json_item(&json, at, 0)) as i64;
            (*c).key = json_number(&json, json_item(&json, at, 1)) != 0.0;
            (*c).offset = json_number(&json, json_item(&json, at, 2)) as u32;
            (*c).size = json_number(&json, json_item(&json, at, 3)) as u32;
            ok = (*c).size != 0
                && (*c).offset <= data_length
                && (*c).size <= data_length - (*c).offset
                && (*c).microseconds >= 0
                && (i == 0
                    || (*c).microseconds > (*(*p).frames.add((i - 1) as usize)).microseconds);
            if ok && (*c).size > (*p).max_frame_size {
                (*p).max_frame_size = (*c).size;
            }
            i += 1;
            at = json_next(&json, at);
        }
        json_free(&mut json);
        ok
    }
}

unsafe fn configure(p: *mut player_t) -> bool {
    unsafe {
        // An H.264 header may leave the size at 0; the first frame sets it.
        let width = if (*p).width != 0 {
            (*p).width as i32
        } else {
            320
        };
        let height = if (*p).height != 0 {
            (*p).height as i32
        } else {
            240
        };
        if media::AImageReader_new(
            width,
            height,
            AIMAGE_FORMAT_YUV_420_888,
            IMAGES,
            &mut (*p).reader,
        ) != AMEDIA_OK
        {
            return false;
        }
        let mut window: *mut ANativeWindow = null_mut();
        if media::AImageReader_getWindow((*p).reader, &mut window) != AMEDIA_OK || window.is_null()
        {
            return false;
        }
        (*p).codec = media::AMediaCodec_createDecoderByType((*p).mime);
        if (*p).codec.is_null() {
            return false;
        }
        let format = media::AMediaFormat_new();
        if format.is_null() {
            return false;
        }
        media::AMediaFormat_setString(format, media::key_mime(), (*p).mime);
        media::AMediaFormat_setInt32(format, media::key_width(), width);
        media::AMediaFormat_setInt32(format, media::key_height(), height);
        let max_input = if (*p).max_frame_size > 65536 {
            (*p).max_frame_size.min(i32::MAX as u32) as i32
        } else {
            65536
        };
        media::AMediaFormat_setInt32(format, media::key_max_input_size(), max_input);
        let ok = media::AMediaCodec_configure((*p).codec, format, window, null_mut(), 0)
            == AMEDIA_OK
            && media::AMediaCodec_start((*p).codec) == AMEDIA_OK;
        media::AMediaFormat_delete(format);
        ok
    }
}

unsafe fn destroy(p: *mut player_t) {
    if p.is_null() {
        return;
    }
    unsafe {
        if !(*p).codec.is_null() {
            media::AMediaCodec_stop((*p).codec);
            media::AMediaCodec_delete((*p).codec);
        }
        if !(*p).reader.is_null() {
            media::AImageReader_delete((*p).reader);
        }
        libc::free((*p).frames.cast());
        libc::free((*p).pixels.cast());
        libc::free((*p).y_plane.cast());
        libc::free((*p).u_plane.cast());
        libc::free((*p).v_plane.cast());
        libc::free(p.cast());
    }
}

unsafe fn create(bytes: *const u8, length: u32) -> *mut player_t {
    unsafe {
        let p = libc::calloc(1, size_of::<player_t>()) as *mut player_t;
        if p.is_null() {
            return null_mut();
        }
        (*p).fed = -1;
        (*p).wanted = -1;
        (*p).shown_at = -1;
        if !parse(p, bytes, length) || !configure(p) {
            destroy(p);
            return null_mut();
        }
        p
    }
}

// ---- YUV420 extraction & BT.601 limited-range RGBA conversion ----

#[inline]
fn clamp8(v: i32) -> u8 {
    if v < 0 {
        0
    } else if v > 255 {
        255
    } else {
        v as u8
    }
}

#[inline]
fn yuv_to_rgba(y: u8, u: u8, v: u8) -> u32 {
    let c = (y as i32 - 16) * 298;
    let d = u as i32 - 128;
    let e = v as i32 - 128;
    (clamp8((c + 409 * e + 128) >> 8) as u32)
        | ((clamp8((c - 100 * d - 208 * e + 128) >> 8) as u32) << 8)
        | ((clamp8((c + 516 * d + 128) >> 8) as u32) << 16)
        | 0xff00_0000
}

unsafe fn convert(p: *mut player_t, image: *mut AImage) -> bool {
    unsafe {
        let mut width: i32 = 0;
        let mut height: i32 = 0;
        if media::AImage_getWidth(image, &mut width) != AMEDIA_OK
            || media::AImage_getHeight(image, &mut height) != AMEDIA_OK
        {
            return false;
        }
        let mut crop = AImageCropRect {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        if media::AImage_getCropRect(image, &mut crop) != AMEDIA_OK
            || crop.left < 0
            || crop.top < 0
            || crop.right > width
            || crop.bottom > height
        {
            return false;
        }
        width = crop.right - crop.left;
        height = crop.bottom - crop.top;
        if width <= 0 || height <= 0 || (width as usize) > usize::MAX / 4 / (height as usize) {
            return false;
        }
        let mut planes: [*mut u8; 3] = [null_mut(); 3];
        let mut lengths: [c_int; 3] = [0; 3];
        let mut rows: [c_int; 3] = [0; 3];
        let mut pixels: [c_int; 3] = [0; 3];
        for i in 0..3 {
            if media::AImage_getPlaneData(image, i as c_int, &mut planes[i], &mut lengths[i])
                != AMEDIA_OK
                || media::AImage_getPlaneRowStride(image, i as c_int, &mut rows[i]) != AMEDIA_OK
                || media::AImage_getPlanePixelStride(image, i as c_int, &mut pixels[i])
                    != AMEDIA_OK
                || planes[i].is_null()
                || lengths[i] <= 0
                || rows[i] <= 0
                || pixels[i] <= 0
            {
                return false;
            }
            let divisor: u64 = if i != 0 { 2 } else { 1 };
            let last: u64 = (((crop.bottom - 1) as u32 as u64) / divisor)
                * (rows[i] as u32 as u64)
                + (((crop.right - 1) as u32 as u64) / divisor) * (pixels[i] as u32 as u64);
            if last >= lengths[i] as u32 as u64 {
                return false;
            }
        }
        let y_stride = pixels[0];
        let u_stride = pixels[1];
        let v_stride = pixels[2];

        #[cfg(feature = "android-gl")]
        if y_stride == 1 && (crop.left & 1) == 0 && (crop.top & 1) == 0 {
            let uw = (width as c_uint + 1) / 2;
            let uh = (height as c_uint + 1) / 2;
            if (*p).yuv_w != width as c_uint
                || (*p).yuv_h != height as c_uint
                || (*p).y_plane.is_null()
                || (*p).u_plane.is_null()
                || (*p).v_plane.is_null()
            {
                libc::free((*p).y_plane.cast());
                libc::free((*p).u_plane.cast());
                libc::free((*p).v_plane.cast());
                (*p).y_plane = libc::malloc((width as usize) * (height as usize)) as *mut u8;
                (*p).u_plane = libc::malloc((uw as usize) * (uh as usize)) as *mut u8;
                (*p).v_plane = libc::malloc((uw as usize) * (uh as usize)) as *mut u8;
                if (*p).y_plane.is_null() || (*p).u_plane.is_null() || (*p).v_plane.is_null() {
                    libc::free((*p).y_plane.cast());
                    libc::free((*p).u_plane.cast());
                    libc::free((*p).v_plane.cast());
                    (*p).y_plane = null_mut();
                    (*p).u_plane = null_mut();
                    (*p).v_plane = null_mut();
                    (*p).yuv_w = 0;
                    (*p).yuv_h = 0;
                    return false;
                }
                (*p).yuv_w = width as c_uint;
                (*p).yuv_h = height as c_uint;
            }
            (*p).width = width as c_uint;
            (*p).height = height as c_uint;
            for y in 0..height as usize {
                ptr::copy_nonoverlapping(
                    planes[0].add((crop.top as usize + y) * (rows[0] as usize) + crop.left as usize),
                    (*p).y_plane.add(y * (width as usize)),
                    width as usize,
                );
            }
            let cx0 = (crop.left as usize) / 2;
            let cy0 = (crop.top as usize) / 2;
            let uw_usize = uw as usize;
            let uh_usize = uh as usize;
            let us = u_stride as usize;
            let vs = v_stride as usize;
            for y in 0..uh_usize {
                let ur = planes[1].add((cy0 + y) * (rows[1] as usize) + cx0 * us);
                let vr = planes[2].add((cy0 + y) * (rows[2] as usize) + cx0 * vs);
                let ud = (*p).u_plane.add(y * uw_usize);
                let vd = (*p).v_plane.add(y * uw_usize);
                if us == 1 && vs == 1 {
                    ptr::copy_nonoverlapping(ur, ud, uw_usize);
                    ptr::copy_nonoverlapping(vr, vd, uw_usize);
                } else if us == 2 && vs == 2 && vr == ur.add(1) {
                    let mut x = 0usize;
                    #[cfg(target_arch = "aarch64")]
                    {
                        use core::arch::aarch64::*;
                        while x + 16 <= uw_usize {
                            let pair = vld2q_u8(ur.add(x * 2));
                            vst1q_u8(ud.add(x), pair.0);
                            vst1q_u8(vd.add(x), pair.1);
                            x += 16;
                        }
                    }
                    while x < uw_usize {
                        *ud.add(x) = *ur.add(x * 2);
                        *vd.add(x) = *ur.add(x * 2 + 1);
                        x += 1;
                    }
                } else if us == 2 && vs == 2 && ur == vr.add(1) {
                    let mut x = 0usize;
                    #[cfg(target_arch = "aarch64")]
                    {
                        use core::arch::aarch64::*;
                        while x + 16 <= uw_usize {
                            let pair = vld2q_u8(vr.add(x * 2));
                            vst1q_u8(vd.add(x), pair.0);
                            vst1q_u8(ud.add(x), pair.1);
                            x += 16;
                        }
                    }
                    while x < uw_usize {
                        *vd.add(x) = *vr.add(x * 2);
                        *ud.add(x) = *vr.add(x * 2 + 1);
                        x += 1;
                    }
                } else {
                    if us == 1 {
                        ptr::copy_nonoverlapping(ur, ud, uw_usize);
                    } else {
                        for x in 0..uw_usize {
                            *ud.add(x) = *ur.add(x * us);
                        }
                    }
                    if vs == 1 {
                        ptr::copy_nonoverlapping(vr, vd, uw_usize);
                    } else {
                        for x in 0..uw_usize {
                            *vd.add(x) = *vr.add(x * vs);
                        }
                    }
                }
            }
            (*p).yuv_valid = true;
            (*p).pixels_valid = false;
            return true;
        }

        if width as c_uint != (*p).width || height as c_uint != (*p).height || (*p).pixels.is_null()
        {
            libc::free((*p).pixels.cast());
            (*p).width = width as c_uint;
            (*p).height = height as c_uint;
            (*p).pixels = libc::malloc((width as usize) * (height as usize) * 4) as *mut u32;
            if (*p).pixels.is_null() {
                return false;
            }
        }
        let ys = y_stride as usize;
        let us = u_stride as usize;
        let vs = v_stride as usize;
        for y in 0..height {
            let yrow = planes[0]
                .add(((crop.top + y) as usize) * (rows[0] as usize) + (crop.left as usize) * ys);
            let cy = ((crop.top + y) / 2) as usize;
            let urow = planes[1].add(cy * (rows[1] as usize));
            let vrow = planes[2].add(cy * (rows[2] as usize));
            let out = (*p).pixels.add((y as usize) * (width as usize));
            if y_stride == 1 {
                let mut x: i32 = 0;
                if (crop.left & 1) != 0 && x < width {
                    let cx = (crop.left / 2) as usize;
                    *out = yuv_to_rgba(*yrow, *urow.add(cx * us), *vrow.add(cx * vs));
                    x = 1;
                }
                let cx = ((crop.left + x) / 2) as usize;
                let mut up = urow.add(cx * us);
                let mut vp = vrow.add(cx * vs);
                while x + 1 < width {
                    let d = *up as i32 - 128;
                    let e = *vp as i32 - 128;
                    let r_add = 409 * e + 128;
                    let g_add = -100 * d - 208 * e + 128;
                    let b_add = 516 * d + 128;
                    let c0 = (*yrow.add(x as usize) as i32 - 16) * 298;
                    let c1 = (*yrow.add((x + 1) as usize) as i32 - 16) * 298;
                    *out.add(x as usize) = (clamp8((c0 + r_add) >> 8) as u32)
                        | ((clamp8((c0 + g_add) >> 8) as u32) << 8)
                        | ((clamp8((c0 + b_add) >> 8) as u32) << 16)
                        | 0xff00_0000;
                    *out.add((x + 1) as usize) = (clamp8((c1 + r_add) >> 8) as u32)
                        | ((clamp8((c1 + g_add) >> 8) as u32) << 8)
                        | ((clamp8((c1 + b_add) >> 8) as u32) << 16)
                        | 0xff00_0000;
                    x += 2;
                    up = up.add(us);
                    vp = vp.add(vs);
                }
                if x < width {
                    *out.add(x as usize) = yuv_to_rgba(*yrow.add(x as usize), *up, *vp);
                }
            } else {
                for x in 0..width {
                    let cx = ((crop.left + x) / 2) as usize;
                    *out.add(x as usize) = yuv_to_rgba(
                        *yrow.add((x as usize) * ys),
                        *urow.add(cx * us),
                        *vrow.add(cx * vs),
                    );
                }
            }
        }
        (*p).pixels_valid = true;
        (*p).yuv_valid = false;
        true
    }
}

// ---- Bounded decoder pump & seek ----

// Decode bounded work per service opportunity. A slow decoder still presents
// its newest completed frame; requiring an exact moving target starves video.
unsafe fn pump(p: *mut player_t) {
    unsafe {
        if p.is_null() || (*p).codec.is_null() || (*p).wanted < 0 || failure_is_set() {
            return;
        }
        for _ in 0..PUMP_BUFFERS {
            if (*p).fed >= (*p).wanted {
                break;
            }
            let in_idx = media::AMediaCodec_dequeueInputBuffer((*p).codec, 0);
            if in_idx == AMEDIACODEC_INFO_TRY_AGAIN_LATER {
                break;
            }
            if in_idx < 0 {
                set_failure(&format!("Video decoder input failed ({in_idx})"));
                return;
            }
            let mut cap: usize = 0;
            let buffer = media::AMediaCodec_getInputBuffer((*p).codec, in_idx as usize, &mut cap);
            let c = (*p).frames.add(((*p).fed + 1) as usize);
            if buffer.is_null() || ((*c).size as usize) > cap {
                set_failure("Video frame exceeds decoder input capacity");
                return;
            }
            ptr::copy_nonoverlapping(
                (*p).data.add((*c).offset as usize),
                buffer,
                (*c).size as usize,
            );
            if media::AMediaCodec_queueInputBuffer(
                (*p).codec,
                in_idx as usize,
                0,
                (*c).size as usize,
                (*c).microseconds as u64,
                0,
            ) != AMEDIA_OK
            {
                set_failure("Video decoder rejected an encoded frame");
                return;
            }
            (*p).fed += 1;
            (*p).fed_since_seek += 1;
            STAT_FED.fetch_add(1, Ordering::Relaxed);
        }

        let mut newest: isize = -1;
        let mut newest_at: i64 = (*p).shown_at;
        for _ in 0..PUMP_BUFFERS {
            let mut info = AMediaCodecBufferInfo::default();
            let out = media::AMediaCodec_dequeueOutputBuffer((*p).codec, &mut info, 0);
            if out == AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED
                || out == AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED
            {
                continue;
            }
            if out == AMEDIACODEC_INFO_TRY_AGAIN_LATER {
                break;
            }
            if out < 0 {
                set_failure(&format!("Video decoder output failed ({out})"));
                break;
            }
            let wanted_pts = (*(*p).frames.add((*p).wanted as usize)).microseconds;
            let eligible = info.presentationTimeUs >= (*p).floor_at
                && info.presentationTimeUs <= wanted_pts
                && info.presentationTimeUs > newest_at;
            let mut discard = out;
            if eligible {
                discard = newest;
                newest = out;
                newest_at = info.presentationTimeUs;
            }
            if discard >= 0
                && media::AMediaCodec_releaseOutputBuffer((*p).codec, discard as usize, false)
                    != AMEDIA_OK
            {
                set_failure("Video decoder could not release an output frame");
            }
        }
        if newest >= 0
            && media::AMediaCodec_releaseOutputBuffer(
                (*p).codec,
                newest as usize,
                !failure_is_set(),
            ) != AMEDIA_OK
        {
            set_failure("Video decoder could not present an output frame");
        }
        if failure_is_set() {
            return;
        }

        let mut image: *mut AImage = null_mut();
        let acquired = media::AImageReader_acquireLatestImage((*p).reader, &mut image);
        if acquired == AMEDIA_IMGREADER_NO_BUFFER_AVAILABLE {
            if (*p).fed_since_seek >= STARVE_FED_MIN && (*p).shown_at < 0 {
                (*p).starved_pumps += 1;
                if (*p).starved_pumps >= STARVE_PUMPS_MIN {
                    let mime = if !(*p).mime.is_null() {
                        cstr_to_str((*p).mime)
                    } else {
                        "unknown"
                    };
                    let log_msg = format!(
                        "video decoder stalled: {} frames fed, 0 decoded ({mime})",
                        (*p).fed_since_seek
                    );
                    media::log_error(&log_msg);
                    set_failure(&format!(
                        "Video decoder produced no output after {} fed frames ({mime})",
                        (*p).fed_since_seek
                    ));
                }
            }
            return;
        }
        if acquired != AMEDIA_OK || image.is_null() {
            set_failure(&format!("Video image reader failed ({acquired})"));
            return;
        }
        let mut timestamp: i64 = -1;
        if media::AImage_getTimestamp(image, &mut timestamp) != AMEDIA_OK {
            set_failure("Video image has no presentation timestamp");
        } else {
            // Surface images can arrive after a flush. Their timestamps must belong
            // to this seek, and must never move the displayed picture backwards.
            let at = timestamp / 1000;
            let wanted_pts = (*(*p).frames.add((*p).wanted as usize)).microseconds;
            if at >= (*p).floor_at && at <= wanted_pts && at > (*p).shown_at {
                if convert(p, image) {
                    (*p).shown_at = at;
                    (*p).starved_pumps = 0;
                    let st = state_mut();
                    (*st).revision = (*st).revision.wrapping_add(1);
                    (*p).frame_rev = (*st).revision;
                    STAT_DECODED.fetch_add(1, Ordering::Relaxed);
                } else {
                    set_failure("Invalid video image planes or allocation failure");
                }
            }
        }
        media::AImage_delete(image);
    }
}

// The last frame at or before `microseconds`.
unsafe fn frame_at(p: *const player_t, microseconds: i64) -> c_int {
    unsafe {
        let mut lo: c_int = 0;
        let mut hi: c_int = (*p).count as c_int - 1;
        let mut found: c_int = -1;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            if (*(*p).frames.add(mid as usize)).microseconds <= microseconds {
                found = mid;
                lo = mid + 1;
            } else {
                hi = mid - 1;
            }
        }
        found
    }
}

unsafe fn seek(p: *mut player_t, time600: f64, discontinuity: bool) {
    unsafe {
        let target = frame_at(p, (time600 * 1e6 / 600.0 + 0.5) as i64);
        if target >= 0 && (target != (*p).wanted || discontinuity) {
            let previous = (*p).wanted;
            (*p).wanted = target;
            // Far jumps and rewinds restart from the keyframe before the target;
            // near ones decode forward from where the decoder is.
            if discontinuity || target < previous || target > previous + 30 {
                let mut key = target;
                while key > 0 && !(*(*p).frames.add(key as usize)).key {
                    key -= 1;
                }
                if media::AMediaCodec_flush((*p).codec) != AMEDIA_OK {
                    set_failure("Video decoder seek failed");
                    return;
                }
                (*p).fed = key - 1;
                (*p).fed_since_seek = 0;
                (*p).starved_pumps = 0;
                (*p).floor_at = (*(*p).frames.add(target as usize)).microseconds;
                (*p).shown_at = -1;
                libc::free((*p).pixels.cast());
                (*p).pixels = null_mut();
                (*p).pixels_valid = false;
                (*p).yuv_valid = false;
                let st = state_mut();
                (*st).revision = (*st).revision.wrapping_add(1);
            }
        }
        pump(p);
    }
}

unsafe fn find(sprite: c_uint) -> *mut entry_t {
    unsafe {
        let st = state_mut();
        for i in 0..PLAYERS {
            if (*st).entries[i].open && (*st).entries[i].sprite == sprite {
                return &mut (*st).entries[i];
            }
        }
        null_mut()
    }
}

unsafe fn refresh_active_count() {
    unsafe {
        let st = state_mut();
        let mut count: u32 = 0;
        for i in 0..PLAYERS {
            if (*st).entries[i].open && !(*st).entries[i].player.is_null() {
                count += 1;
            }
        }
        STAT_ACTIVE.store(count, Ordering::Relaxed);
    }
}

unsafe fn close_entry(e: *mut entry_t) {
    unsafe {
        destroy((*e).player);
        if (*e).sound[0] != 0 {
            audio_stop_video((*e).sprite);
        }
        *e = entry_t::empty();
        let st = state_mut();
        (*st).revision = (*st).revision.wrapping_add(1);
        refresh_active_count();
    }
}

unsafe fn materialize_rgba(p: *mut player_t) -> bool {
    unsafe {
        if (*p).pixels_valid && !(*p).pixels.is_null() {
            return true;
        }
        if !(*p).yuv_valid
            || (*p).y_plane.is_null()
            || (*p).u_plane.is_null()
            || (*p).v_plane.is_null()
            || (*p).width == 0
            || (*p).height == 0
        {
            return false;
        }
        if (*p).pixels.is_null() {
            (*p).pixels = libc::malloc(((*p).width as usize) * ((*p).height as usize) * 4) as *mut u32;
            if (*p).pixels.is_null() {
                return false;
            }
        }
        let w = (*p).width as usize;
        let h = (*p).height as usize;
        let uw = (w + 1) / 2;
        for y in 0..h {
            let yr = (*p).y_plane.add(y * w);
            let ur = (*p).u_plane.add((y >> 1) * uw);
            let vr = (*p).v_plane.add((y >> 1) * uw);
            let out = (*p).pixels.add(y * w);
            for x in 0..w {
                *out.add(x) = yuv_to_rgba(*yr.add(x), *ur.add(x >> 1), *vr.add(x >> 1));
            }
        }
        (*p).pixels_valid = true;
        true
    }
}

// ---- Exported C ABI (video.h) ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_init(videos: *const pack_t) {
    unsafe {
        let st = state_mut();
        (*st).pack = videos;
        (*st).failure[0] = 0;
        STAT_FED.store(0, Ordering::Relaxed);
        STAT_DECODED.store(0, Ordering::Relaxed);
        STAT_ACTIVE.store(0, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_update(
    sprite: c_uint,
    asset: *const c_char,
    sound: *const c_char,
    time600: f64,
    rate: f64,
    serial: c_uint,
    gain: f32,
) {
    unsafe {
        let mut e = find(sprite);
        if asset.is_null() {
            if !e.is_null() {
                close_entry(e);
            }
            return;
        }
        let next_sound = if !sound.is_null() {
            sound
        } else {
            c"".as_ptr()
        };
        if !e.is_null()
            && (libc::strcmp((*e).asset.as_ptr(), asset) != 0
                || libc::strcmp((*e).sound.as_ptr(), next_sound) != 0)
        {
            close_entry(e);
            e = null_mut();
        }
        if e.is_null() {
            let st = state_mut();
            for i in 0..PLAYERS {
                if !(*st).entries[i].open {
                    e = &mut (*st).entries[i];
                    break;
                }
            }
            if e.is_null() {
                set_failure(&format!(
                    "Concurrent video player capacity exceeded ({PLAYERS})"
                ));
                return;
            }
            *e = entry_t::empty();
            (*e).open = true;
            (*e).sprite = sprite;
            (*e).serial = u32::MAX;
            copy_cstr(&mut (*e).asset, asset);
            copy_cstr(&mut (*e).sound, next_sound);
            let entry = if *asset != 0 {
                pack_find((*st).pack, asset)
            } else {
                null()
            };
            if !entry.is_null() {
                (*e).player = create(pack_data((*st).pack, entry), (*entry).length);
                if (*e).player.is_null() {
                    let asset_str = cstr_to_str(asset);
                    media::log_error(&format!("video {asset_str} could not be played"));
                    set_failure(&format!("Video {asset_str} could not be decoded"));
                }
            } else if *asset != 0 {
                let asset_str = cstr_to_str(asset);
                media::log_error(&format!("missing video {asset_str}"));
                set_failure(&format!("Missing video asset {asset_str}"));
            }
            refresh_active_count();
        }
        if !(*e).player.is_null() {
            seek((*e).player, time600, (*e).serial != serial);
        }
        // The movie's sound: started (or re-seeked) when it plays and the time
        // jumped, stopped when it stops, pitched by the rate.
        if (*e).sound[0] != 0 {
            if (*e).audio_duration < 0.0 {
                (*e).audio_duration = audio_duration((*e).sound.as_ptr());
            }
            let play = rate > 0.0 && (time600 / 600.0) < (*e).audio_duration;
            if play && (!(*e).playing || (*e).serial != serial) {
                audio_play_video(sprite, (*e).sound.as_ptr(), time600 / 600.0);
            } else if !play && (*e).playing {
                audio_stop_video(sprite);
            }
            if play {
                audio_video_rate(sprite, rate, gain);
            }
            (*e).playing = play;
        }
        (*e).serial = serial;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_frame(
    sprite: c_uint,
    out: *mut u32,
    cap: u32,
    width: *mut c_uint,
    height: *mut c_uint,
) -> bool {
    unsafe {
        let e = find(sprite);
        let p = if !e.is_null() { (*e).player } else { null_mut() };
        if p.is_null()
            || (*p).width == 0
            || (*p).height == 0
            || ((*p).width as u64) * ((*p).height as u64) > cap as u64
        {
            return false;
        }
        if !materialize_rgba(p) {
            return false;
        }
        ptr::copy_nonoverlapping(
            (*p).pixels,
            out,
            ((*p).width as usize) * ((*p).height as usize),
        );
        *width = (*p).width;
        *height = (*p).height;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_yuv(sprite: c_uint, out: *mut wc_video_yuv_t) -> bool {
    unsafe {
        let e = find(sprite);
        let p = if !e.is_null() { (*e).player } else { null_mut() };
        if p.is_null()
            || !(*p).yuv_valid
            || (*p).y_plane.is_null()
            || (*p).u_plane.is_null()
            || (*p).v_plane.is_null()
            || (*p).width == 0
            || (*p).height == 0
        {
            return false;
        }
        let uw = ((*p).width + 1) / 2;
        *out = wc_video_yuv_t {
            y: (*p).y_plane,
            u: (*p).u_plane,
            v: (*p).v_plane,
            width: (*p).width,
            height: (*p).height,
            y_stride: (*p).width,
            u_stride: uw,
            v_stride: uw,
            revision: (*p).frame_rev,
        };
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_revision() -> c_uint {
    unsafe {
        let st = state_mut();
        for i in 0..PLAYERS {
            if (*st).entries[i].open {
                pump((*st).entries[i].player);
            }
        }
        (*st).revision
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_close_all() {
    unsafe {
        let st = state_mut();
        for i in 0..PLAYERS {
            if (*st).entries[i].open {
                close_entry(&mut (*st).entries[i]);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_error() -> *const c_char {
    unsafe { (*state_mut()).failure.as_ptr() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn video_validation_report(out: *mut c_char, cap: usize) {
    if out.is_null() || cap == 0 {
        return;
    }
    let active = STAT_ACTIVE.load(Ordering::Relaxed);
    let fed = STAT_FED.load(Ordering::Relaxed);
    let decoded = STAT_DECODED.load(Ordering::Relaxed);
    let s = format!("{{\"active\":{active},\"fed\":{fed},\"decoded\":{decoded}}}");
    let bytes = s.as_bytes();
    let n = bytes.len().min(cap - 1);
    unsafe {
        for i in 0..n {
            *out.add(i) = bytes[i] as c_char;
        }
        *out.add(n) = 0;
    }
}

// ---- Unit tests (ported from tests/native/test_android_video.c) ----

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn reset_all() {
        media::reset_mock();
        unsafe {
            let st = state_mut();
            *st = VideoState::new();
            STAT_FED.store(0, Ordering::Relaxed);
            STAT_DECODED.store(0, Ordering::Relaxed);
            STAT_ACTIVE.store(0, Ordering::Relaxed);
        }
    }

    fn ready(at: i64) {
        media::with_mock(|m| {
            m.cursor = 0;
            m.remaining = 1;
            m.ready_pts[0] = at;
        });
    }

    fn current_error() -> String {
        unsafe { cstr_to_str(video_error()).to_owned() }
    }

    fn clear_failure() {
        unsafe {
            (*state_mut()).failure[0] = 0;
        }
    }

    fn new_test_player(codec: *mut AMediaCodec, frames: *mut video_chunk_t, count: c_uint) -> player_t {
        player_t {
            width: 0,
            height: 0,
            max_frame_size: 0,
            data: null(),
            frames,
            count,
            codec,
            reader: null_mut(),
            mime: null(),
            fed: 0,
            wanted: 0,
            fed_since_seek: 0,
            starved_pumps: 0,
            shown_at: -1,
            floor_at: 0,
            pixels: null_mut(),
            y_plane: null_mut(),
            u_plane: null_mut(),
            v_plane: null_mut(),
            yuv_w: 0,
            yuv_h: 0,
            frame_rev: 0,
            yuv_valid: false,
            pixels_valid: false,
        }
    }

    unsafe fn free_player_buffers(p: &mut player_t) {
        unsafe {
            libc::free(p.pixels.cast());
            libc::free(p.y_plane.cast());
            libc::free(p.u_plane.cast());
            libc::free(p.v_plane.cast());
            p.pixels = null_mut();
            p.y_plane = null_mut();
            p.u_plane = null_mut();
            p.v_plane = null_mut();
        }
    }

    #[test]
    fn android_video_delayed_output_catchup_seek_fences_and_errors() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();

        let mut codec = AMediaCodec { _unused: 0 };
        let mut frames = [video_chunk_t::default(); 40];
        for (i, frame) in frames.iter_mut().enumerate() {
            frame.microseconds = (i as i64) * 40000;
        }
        frames[0].key = true;

        let mut p = new_test_player(&mut codec, frames.as_mut_ptr(), 40);

        unsafe {
            // Legal decoder output one frame behind must continue presenting while playing.
            for i in 1..10 {
                p.wanted = i;
                p.fed = i;
                ready(((i - 1) as i64) * 40000);
                pump(&mut p);
                assert_eq!(p.shown_at, ((i - 1) as i64) * 40000);
            }
            let (released, displayed) = media::with_mock(|m| (m.released, m.displayed));
            assert_eq!(released, 9);
            assert_eq!(displayed, 9);
            assert_eq!((*state_mut()).revision, 9);
            assert!(current_error().is_empty());

            // A burst keeps the newest eligible frame, with a bounded drain.
            p.wanted = 39;
            p.fed = 39;
            media::with_mock(|m| {
                m.cursor = 0;
                m.remaining = 20;
                for i in 0..20 {
                    m.ready_pts[i] = ((i as i64) + 10) * 40000;
                }
            });
            let before = (*state_mut()).revision;
            pump(&mut p);
            let remaining = media::with_mock(|m| m.remaining);
            assert_eq!(remaining, 20 - PUMP_BUFFERS as c_int);
            assert_eq!(p.shown_at, 17 * 40000);
            assert_eq!((*state_mut()).revision, before + 1);
            media::with_mock(|m| m.remaining = 0);

            // Flush generation fences late surface images, including a same-time explicit seek.
            seek(&mut p, 20.0 * 24.0, true);
            assert_eq!(media::with_mock(|m| m.flushes), 1);
            assert_eq!(p.floor_at, 800000);
            assert_eq!(p.shown_at, -1);

            media::with_mock(|m| {
                m.image_ready = true;
                m.image_pts = 400000;
            });
            pump(&mut p);
            assert_eq!(p.shown_at, -1);

            ready(800000);
            pump(&mut p);
            assert_eq!(p.shown_at, 800000);

            seek(&mut p, 20.0 * 24.0, true);
            assert_eq!(media::with_mock(|m| m.flushes), 2);
            assert_eq!(p.shown_at, -1);

            // Lagging input is allowed to catch up; normal target motion must not
            // repeatedly flush the decoder just because its fed cursor is far behind.
            seek(&mut p, 39.0 * 24.0, false);
            assert_eq!(media::with_mock(|m| m.flushes), 2);
            assert_eq!(p.wanted, 39);

            // Invalid planes and fatal decoder errors are visible, not frozen pictures.
            media::with_mock(|m| m.bad_plane = true);
            ready(800000);
            pump(&mut p);
            assert!(!current_error().is_empty());

            media::with_mock(|m| m.bad_plane = false);
            clear_failure();
            media::with_mock(|m| m.output_error = 1);
            pump(&mut p);
            assert!(current_error().contains("output"));

            clear_failure();
            media::with_mock(|m| {
                m.output_error = 0;
                m.input_error = 1;
            });
            p.fed = 0;
            pump(&mut p);
            assert!(current_error().contains("input"));

            clear_failure();
            media::with_mock(|m| m.input_error = 0);

            // Silent MediaCodec starvation surfaces as a failure after enough fed frames
            // and stalled pumps.
            p.mime = c"video/x-vnd.on2.vp9".as_ptr();
            p.shown_at = -1;
            p.fed = STARVE_FED_MIN as c_int;
            p.wanted = STARVE_FED_MIN as c_int;
            p.fed_since_seek = STARVE_FED_MIN;
            p.starved_pumps = 0;
            for _ in 0..(STARVE_PUMPS_MIN - 1) {
                pump(&mut p);
                assert!(current_error().is_empty());
            }
            pump(&mut p);
            assert!(current_error().contains("no output"));

            let mut report = [0 as c_char; 128];
            video_validation_report(report.as_mut_ptr(), report.len());
            let rep_str = cstr_to_str(report.as_ptr());
            assert!(rep_str.contains("\"decoded\":"));

            free_player_buffers(&mut p);
        }
    }

    #[test]
    fn android_video_yuv420_planes_and_rgba_conversion() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();

        let mut codec = AMediaCodec { _unused: 0 };
        let mut frames = [video_chunk_t::default(); 2];
        frames[0] = video_chunk_t {
            microseconds: 0,
            key: true,
            offset: 0,
            size: 4,
        };
        frames[1] = video_chunk_t {
            microseconds: 40000,
            key: false,
            offset: 4,
            size: 4,
        };

        // Test 1: 4x2 frame with NV12-style semi-planar chroma (pixel_stride = 2) and even crop.
        // Y values: 16 (black), 235 (white), 81 (red-ish with V=240, U=90), 145 (green-ish).
        let y_vals: [u8; 8] = [16, 235, 81, 145, 16, 235, 81, 145];
        // Interleaved UV (stride 2): (U0=128, pad, U1=90, pad) and (V0=128, pad, V1=240, pad).
        let u_interleaved: [u8; 4] = [128, 0, 90, 0];
        let v_interleaved: [u8; 4] = [128, 0, 240, 0];

        media::with_mock(|m| {
            m.img_width = 4;
            m.img_height = 2;
            m.crop = AImageCropRect {
                left: 0,
                top: 0,
                right: 4,
                bottom: 2,
            };
            m.plane_data = [
                y_vals.to_vec(),
                u_interleaved.to_vec(),
                v_interleaved.to_vec(),
            ];
            m.row_stride = [4, 4, 4];
            m.pixel_stride = [1, 2, 2];
        });

        let mut p = new_test_player(&mut codec, frames.as_mut_ptr(), 2);
        p.wanted = 1;
        p.fed = 1;

        unsafe {
            // Register player in slot 0 so video_yuv / video_frame can find it.
            let st = state_mut();
            (*st).entries[0] = entry_t {
                sprite: 7,
                player: &mut p,
                asset: [0; 64],
                sound: [0; 64],
                audio_duration: -1.0,
                serial: 0,
                open: true,
                playing: false,
            };

            ready(40000);
            pump(&mut p);
            assert!(current_error().is_empty());
            assert_eq!(p.shown_at, 40000);
            assert_eq!(p.width, 4);
            assert_eq!(p.height, 2);

            #[cfg(feature = "android-gl")]
            {
                let mut yuv = core::mem::zeroed::<wc_video_yuv_t>();
                assert!(video_yuv(7, &mut yuv));
                assert_eq!(yuv.width, 4);
                assert_eq!(yuv.height, 2);
                assert_eq!(yuv.y_stride, 4);
                assert_eq!(yuv.u_stride, 2);
                assert_eq!(yuv.v_stride, 2);
                assert_eq!(yuv.revision, p.frame_rev);
                assert_eq!(core::slice::from_raw_parts(yuv.y, 8), &y_vals);
                assert_eq!(core::slice::from_raw_parts(yuv.u, 2), &[128, 90]);
                assert_eq!(core::slice::from_raw_parts(yuv.v, 2), &[128, 240]);
            }

            let mut rgba = [0u32; 8];
            let mut w = 0;
            let mut h = 0;
            assert!(video_frame(7, rgba.as_mut_ptr(), 8, &mut w, &mut h));
            assert_eq!((w, h), (4, 2));
            // Pixel 0: Y=16, U=128, V=128 -> BT.601 black (0, 0, 0, 255)
            assert_eq!(rgba[0], 0xff00_0000);
            // Pixel 1: Y=235, U=128, V=128 -> BT.601 white (255, 255, 255, 255)
            assert_eq!(rgba[1], 0xffff_ffff);
            // Pixel 2: Y=81, U=90, V=240 -> exact BT.601 formula
            assert_eq!(rgba[2], yuv_to_rgba(81, 90, 240));
            // Pixel 3: Y=145, U=90, V=240
            assert_eq!(rgba[3], yuv_to_rgba(145, 90, 240));

            // Test 2: Odd crop (left = 1) forces direct RGBA path even with android-gl enabled.
            media::with_mock(|m| {
                m.crop = AImageCropRect {
                    left: 1,
                    top: 0,
                    right: 4,
                    bottom: 2,
                };
            });
            let mut img = AImage { _unused: 0 };
            assert!(convert(&mut p, &mut img));
            assert!(p.pixels_valid);
            assert!(!p.yuv_valid);
            assert_eq!((p.width, p.height), (3, 2));
            let direct = core::slice::from_raw_parts(p.pixels, 6);
            assert_eq!(direct[0], 0xffff_ffff);
            assert_eq!(direct[1], yuv_to_rgba(81, 90, 240));
            assert_eq!(direct[2], yuv_to_rgba(145, 90, 240));

            // Clean up without calling destroy (stack-allocated player_t).
            (*st).entries[0] = entry_t::empty();
            free_player_buffers(&mut p);
        }
    }

    #[test]
    fn android_video_input_feeding_and_capacity_errors() {
        let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        reset_all();

        let mut codec = AMediaCodec { _unused: 0 };
        let payload = [0x11u8, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
        let mut frames = [
            video_chunk_t {
                microseconds: 0,
                key: true,
                offset: 0,
                size: 4,
            },
            video_chunk_t {
                microseconds: 40000,
                key: false,
                offset: 4,
                size: 4,
            },
        ];
        let mut p = new_test_player(&mut codec, frames.as_mut_ptr(), 2);
        p.data = payload.as_ptr();
        p.fed = -1;
        p.wanted = 1;

        media::with_mock(|m| {
            m.input_available = 2;
            m.input_buf_cap = 16;
        });

        unsafe {
            pump(&mut p);
            assert!(current_error().is_empty());
            assert_eq!(p.fed, 1);
            assert_eq!(p.fed_since_seek, 2);
            assert_eq!(STAT_FED.load(Ordering::Relaxed), 2);
            assert_eq!(media::with_mock(|m| m.queued_inputs), 2);
            assert_eq!(media::with_mock(|m| m.input_buf[..4].to_vec()), payload[4..8]);

            // Oversized frame triggers capacity failure.
            p.fed = -1;
            media::with_mock(|m| {
                m.input_available = 1;
                m.input_buf_cap = 2;
            });
            pump(&mut p);
            assert!(current_error().contains("capacity"));

            free_player_buffers(&mut p);
        }
    }
}
