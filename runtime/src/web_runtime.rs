//! Shared session host for the web player, Android TV host, and Node probe harness.
//!
//! Replaces `runtime/session/web_runtime.c` and its six included `.inc` modules
//! (`audio.inc`, `flash_audio.inc`, `keyboard.inc`, `lifecycle.inc`,
//! `probe_state.inc`, `video.inc`).

use core::ffi::{c_char, c_int, c_uint, c_void};
use core::fmt::{self, Write as _};
use core::mem::{size_of, zeroed};
use core::ptr;
use core::sync::atomic::{AtomicPtr, Ordering};

use crate::c_abi::{
    DG_FIELD_TEXT_ROOT, DG_FILES, DG_FLASH_ROOT, DG_SERVICE_BUDGET, DG_SOUND_CHANNELS, DG_SPRITES,
    DG_WINDOW_SPRITE, INPUT_A, INPUT_ONE, LV_INSTANCE, LV_MEMBER, LV_NUMBER, LV_OBJECTS,
    LV_PROPLIST, LV_SPRITE, LV_STRING, SAVE_BLANK, SAVE_VALID, dg_bounds, dg_cursor_bitmap_t,
    dg_cursor_current, dg_draw_order, dg_edit_text, dg_enter, dg_films_dispose,
    dg_flash_audio_at, dg_flash_audio_count, dg_flash_audio_t, dg_flash_field_find,
    dg_flash_instance, dg_images_dispose, dg_init_profile, dg_key, dg_linked_begin,
    dg_linked_dispose, dg_linked_end, dg_linked_movie, dg_member, dg_member_context, dg_member_t,
    dg_mouse_hit, dg_movie_t, dg_package_free, dg_package_load, dg_package_t, dg_pixel_image_t,
    dg_platform_t, dg_profile_t, dg_runtime_t, dg_session_input, dg_session_key_field_global,
    dg_session_pad_arrows, dg_session_typed_key_code, dg_sprite_bounds, dg_sprite_t,
    dg_stop_sounds, dg_text_dimensions, dg_text_editable, dg_text_format_t, dg_tick,
    dg_transition_ready, dg_update_stage, dg_user_cancel, dg_user_complete, dg_user_reply,
    dg_user_request, dg_user_reset, dg_window_begin, dg_window_end, game_print_id,
    game_print_init, game_print_input, game_print_paused, input_init_stage, input_sample_t,
    input_state_t, input_update, lb_symbol_table_t, lv_at, lv_cstr, lv_fail, lv_format, lv_get,
    lv_integer, lv_runtime_t, lv_t, lv_truth, lv_use_symbols, save_backend_t, save_status_t,
    wc_cache_enabled, wc_capture_stage, wc_cursor_bitmap, wc_dirty_rect, wc_flash_field_hit,
    wc_gpu_cursor_t, wc_gpu_rendered, wc_gpu_t, wc_hit, wc_host_t, wc_init_stage,
    wc_member_resident, wc_native_cursor, wc_read_image, wc_release, wc_render, wc_set_gpu,
    wc_source_cursor, wc_t, wc_text_char_at, wc_text_height, wc_text_position, wc_text_style_t,
    wc_video_yuv_t, web_host_t,
};
use crate::c_alloc::{c_calloc, c_free};
use crate::c_helpers::{
    cstr_bytes, cstr_eq, cstr_eq_ci, dg_p_cap_keyboard, dg_p_cap_text_box, dg_p_d5, dg_p_d10,
    dg_p_d85, dg_p_extended, dg_p_modern, lv_id, lv_make, lv_numeric, lv_type, write_c_buf,
};
use crate::compositor::cursor::{dg_cursor_builtin, wc_resource_cursor_hash};
use crate::profile::{KeyFieldProfile, active_profile};

const OUTPUT_CAPACITY: usize = 1 << 20;
const WEB_FLASH_VOICES: usize = 64;
const PROBE_FRAME_LIMIT: usize = 100_000;
const WC_INVERSE_SCAN_RATIO: u32 = 4;

unsafe extern "C" {
    fn game_save_load(backend: save_backend_t) -> save_status_t;
    fn game_save_generation() -> c_uint;
    fn game_save_name(index: c_uint) -> *const c_char;
    fn game_read_file(
        name: *const c_char,
        out: *mut c_char,
        cap: c_uint,
        length: *mut c_uint,
    ) -> bool;
    fn game_file_exists(name: *const c_char) -> bool;
    fn game_write_file(name: *const c_char, data: *const c_char, length: c_uint) -> bool;
    fn game_remove_file(name: *const c_char) -> bool;
    fn game_rename_file(old: *const c_char, name: *const c_char) -> bool;
    fn game_save_import(flash: *mut u8, flash_len: usize, data: *const u8, length: usize) -> bool;
    fn game_nth_file(ctx: *mut c_void, dir: *const c_char, n: c_int) -> *const c_char;
    fn game_directory(ctx: *mut c_void, dir: *const c_char, create: bool) -> bool;
    fn game_long_date(ctx: *mut c_void) -> *const c_char;
}

#[derive(Copy, Clone, Default)]
struct SoundLoop {
    started: u32,
    rate: u32,
    frames: u32,
    start: u32,
    end: u32,
    position: u64,
    looping: bool,
}

#[derive(Copy, Clone, Default)]
struct WebVideoEntry {
    id: u32,
    member: u32,
}

#[derive(Copy, Clone)]
struct WebVideoRequest {
    owner: *mut dg_runtime_t,
    member: *const dg_member_t,
    channel: u32,
    id: u32,
    sound: bool,
    paused: bool,
}

struct OutputBuf {
    buf: Vec<u8>,
    len: usize,
}

impl OutputBuf {
    fn new() -> Self {
        Self {
            buf: vec![0u8; OUTPUT_CAPACITY],
            len: 0,
        }
    }

    fn reset(&mut self) {
        self.len = 0;
        self.buf[0] = 0;
    }

    fn as_cstr_ptr(&self) -> *const c_char {
        self.buf.as_ptr() as *const c_char
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        let cap = self.buf.len() - 1;
        if self.len >= cap || bytes.is_empty() {
            return;
        }
        let avail = cap - self.len;
        let n = bytes.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        self.buf[self.len] = 0;
    }

    fn push_byte(&mut self, b: u8) {
        let cap = self.buf.len() - 1;
        if self.len < cap {
            self.buf[self.len] = b;
            self.len += 1;
            self.buf[self.len] = 0;
        }
    }

    fn trim_end_ascii_space(&mut self) {
        while self.len > 0 && is_c_space(self.buf[self.len - 1]) {
            self.len -= 1;
            self.buf[self.len] = 0;
        }
    }

    fn pop_if(&mut self, expected: u8) -> bool {
        if self.len > 0 && self.buf[self.len - 1] == expected {
            self.len -= 1;
            self.buf[self.len] = 0;
            true
        } else {
            false
        }
    }
}

impl fmt::Write for OutputBuf {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_bytes(s.as_bytes());
        Ok(())
    }
}

struct WebState {
    package: dg_package_t,
    package_error: [c_char; 256],
    dg_registry: *const *const dg_movie_t,
    dg_registry_count: u32,
    global_names: *const *const c_char,
    global_count: u32,

    values: *mut lv_runtime_t,
    director: *mut dg_runtime_t,
    compositor: *mut wc_t,

    pointer: input_state_t,
    pad: input_sample_t,
    pad_arrow_owned: [u32; 4],
    gpu_backend: wc_gpu_t,
    host: web_host_t,
    booted: bool,
    probe_render: bool,
    probe_trace: bool,
    probe_frames: Vec<u64>,

    seed: u32,
    served_gain: [f32; DG_SOUND_CHANNELS as usize],
    flash: Vec<u8>,
    flash_dirty: bool,
    output: OutputBuf,

    // audio.inc
    sound_count: u32,
    busy_until: [u32; DG_SOUND_CHANNELS as usize],
    sound_paused_at: [u32; DG_SOUND_CHANNELS as usize],
    sound_paused: [bool; DG_SOUND_CHANNELS as usize],
    sound_loops: [SoundLoop; DG_SOUND_CHANNELS as usize],
    sound_started: [u32; DG_SOUND_CHANNELS as usize],
    stream_duration_ms: [u32; DG_SOUND_CHANNELS as usize],

    // video.inc & flash_audio.inc
    video_entries: Vec<WebVideoEntry>,
    flash_voices: [u32; WEB_FLASH_VOICES],

    found_alias: [c_char; 40],
    text_field_rect: [c_int; 4],

    // Reusable 16 KiB scratch buffers for raw_state / inspect.
    scratch_text: Vec<u8>,
    scratch_contents: Vec<u8>,
}

static STATE: AtomicPtr<WebState> = AtomicPtr::new(ptr::null_mut());

#[inline]
unsafe fn state_ptr() -> *mut WebState {
    let ptr = STATE.load(Ordering::Acquire);
    if !ptr.is_null() {
        return ptr;
    }
    unsafe { init_state() }
}

#[cold]
unsafe fn init_state() -> *mut WebState {
    unsafe {
        let values = c_calloc(1, size_of::<lv_runtime_t>()) as *mut lv_runtime_t;
        let director = c_calloc(1, size_of::<dg_runtime_t>()) as *mut dg_runtime_t;
        let compositor = c_calloc(1, size_of::<wc_t>()) as *mut wc_t;
        assert!(
            !values.is_null() && !director.is_null() && !compositor.is_null(),
            "director64 web runtime allocation failed"
        );
        let flash_len = flash_target_len();
        let boxed = Box::new(WebState {
            package: zeroed(),
            package_error: [0; 256],
            dg_registry: ptr::null(),
            dg_registry_count: 0,
            global_names: ptr::null(),
            global_count: 0,
            values,
            director,
            compositor,
            pointer: zeroed(),
            pad: zeroed(),
            pad_arrow_owned: [0; 4],
            gpu_backend: zeroed(),
            host: zeroed(),
            booted: false,
            probe_render: false,
            probe_trace: false,
            probe_frames: Vec::new(),
            seed: 0,
            served_gain: [0.0; DG_SOUND_CHANNELS as usize],
            flash: vec![0u8; flash_len],
            flash_dirty: false,
            output: OutputBuf::new(),
            sound_count: 0,
            busy_until: [0; DG_SOUND_CHANNELS as usize],
            sound_paused_at: [0; DG_SOUND_CHANNELS as usize],
            sound_paused: [false; DG_SOUND_CHANNELS as usize],
            sound_loops: [SoundLoop::default(); DG_SOUND_CHANNELS as usize],
            sound_started: [0; DG_SOUND_CHANNELS as usize],
            stream_duration_ms: [0; DG_SOUND_CHANNELS as usize],
            video_entries: vec![WebVideoEntry::default(); DG_SPRITES as usize],
            flash_voices: [0; WEB_FLASH_VOICES],
            found_alias: [0; 40],
            text_field_rect: [0; 4],
            scratch_text: vec![0u8; 16384],
            scratch_contents: vec![0u8; 16384],
        });
        let raw = Box::into_raw(boxed);
        match STATE.compare_exchange(ptr::null_mut(), raw, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => raw,
            Err(existing) => {
                let losing = Box::from_raw(raw);
                c_free(losing.values as *mut u8);
                c_free(losing.director as *mut u8);
                c_free(losing.compositor as *mut u8);
                existing
            }
        }
    }
}

#[inline]
fn flash_target_len() -> usize {
    let slot = active_profile().save_slot_bytes as usize;
    2 * if slot == 0 { 65536 } else { slot }
}

#[inline]
unsafe fn ensure_flash_len(st: *mut WebState) {
    let target = flash_target_len();
    unsafe {
        if (*st).flash.len() != target {
            (*st).flash.resize(target, 0);
        }
    }
}

#[inline]
fn strip_nul(bytes: &[u8]) -> &[u8] {
    match bytes.iter().position(|&b| b == 0) {
        Some(pos) => &bytes[..pos],
        None => bytes,
    }
}

#[inline]
fn cstr_ptr(bytes: &'static [u8]) -> *const c_char {
    if bytes.is_empty() {
        c"".as_ptr()
    } else {
        bytes.as_ptr() as *const c_char
    }
}

#[inline]
fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

#[inline]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn profile_default_from_active() -> dg_profile_t {
    let gp = active_profile();
    let media_root = match gp.media_root {
        Some(b) => cstr_ptr(b),
        None => ptr::null(),
    };
    dg_profile_t {
        version: 600,
        extended_d6: false,
        full_engine: false,
        d85: false,
        stage_width: gp.stage_width as u16,
        stage_height: gp.stage_height as u16,
        source_cursor_mask: gp.source_cursor_mask,
        color_depth: gp.color_depth as u8,
        stream_paths: gp.stream_paths,
        save_slot_bytes: gp.save_slot_bytes,
        media_root,
    }
}

#[inline]
unsafe fn dg_is_video(m: *const dg_member_t) -> bool {
    unsafe {
        !m.is_null()
            && ((*m).type_ == 10
                || ((*m).type_ == 15 && ((*m).source_xtra == 3 || (*m).source_xtra == 4)))
    }
}

#[inline]
unsafe fn dg_is_flash_audio(m: *const dg_member_t) -> bool {
    unsafe {
        !m.is_null()
            && (*m).source_xtra == 1
            && !(*m).flash_audio_positions.is_null()
            && !(*m).video_audio.is_null()
            && *(*m).video_audio != 0
            && (*m).rate != 0
    }
}

#[inline]
unsafe fn dg_has_media(m: *const dg_member_t) -> bool {
    unsafe { dg_is_video(m) || dg_is_flash_audio(m) }
}

#[inline]
unsafe fn dg_media_sound(m: *const dg_member_t) -> bool {
    unsafe { dg_is_flash_audio(m) || ((*m).video_flags & 8) != 0 }
}

#[inline]
unsafe fn dg_video_player_id(d: *const dg_runtime_t, channel: u32) -> u32 {
    unsafe { (*d).linked_instance.wrapping_mul(DG_SPRITES).wrapping_add(channel) }
}

#[inline]
unsafe fn dg_sprite_opacity(d: *const dg_runtime_t, s: *const dg_sprite_t) -> u32 {
    unsafe {
        if dg_p_d85(&(*d).profile) {
            u32::from((*s).value.blend)
        } else if (u32::from((*s).value.thickness) & crate::c_abi::DG_HAS_BLEND) != 0
            || (*s).value.ink == 32
        {
            u32::from((*s).value.blend)
        } else {
            100
        }
    }
}

fn dg_cursor_bitmap_hash(bitmap: &dg_cursor_bitmap_t) -> u32 {
    let mut hash: u32 = 2166136261;
    if bitmap.color {
        hash = (hash ^ 1).wrapping_mul(16777619);
        for &c in &bitmap.colors {
            hash = (hash ^ u32::from(c >> 8)).wrapping_mul(16777619);
            hash = (hash ^ u32::from(c & 255)).wrapping_mul(16777619);
        }
    }
    for y in 0..16usize {
        let black = bitmap.black[y] & bitmap.opaque[y];
        let bytes = [
            u32::from(black >> 8),
            u32::from(black & 255),
            u32::from(bitmap.opaque[y] >> 8),
            u32::from(bitmap.opaque[y] & 255),
        ];
        for b in bytes {
            hash = (hash ^ b).wrapping_mul(16777619);
        }
    }
    hash = (hash ^ u32::from(bitmap.hot_x)).wrapping_mul(16777619);
    (hash ^ u32::from(bitmap.hot_y)).wrapping_mul(16777619)
}

#[inline]
unsafe fn stage_width_inner(st: *mut WebState) -> u32 {
    unsafe {
        let w = (*(*st).compositor).width;
        if w != 0 {
            w
        } else {
            u32::from(profile_default_from_active().stage_width)
        }
    }
}

#[inline]
unsafe fn stage_height_inner(st: *mut WebState) -> u32 {
    unsafe {
        let h = (*(*st).compositor).height;
        if h != 0 {
            h
        } else {
            u32::from(profile_default_from_active().stage_height)
        }
    }
}

// ---- JSON quoting (runtime/session/json_text.h) ----

fn json_utf8_span(p: &[u8]) -> usize {
    if p.is_empty() {
        return 0;
    }
    let first = u32::from(p[0]);
    let n = if (0xc2..=0xdf).contains(&first) {
        2usize
    } else if (0xe0..=0xef).contains(&first) {
        3usize
    } else if (0xf0..=0xf4).contains(&first) {
        4usize
    } else {
        0usize
    };
    if n == 0 || n > p.len() {
        return 0;
    }
    let mut scalar = first & ((1u32 << (7 - n)) - 1);
    for &b in &p[1..n] {
        if (b & 0xc0) != 0x80 {
            return 0;
        }
        scalar = (scalar << 6) | u32::from(b & 63);
    }
    let min_scalar = match n {
        2 => 0x80,
        3 => 0x800,
        _ => 0x10000,
    };
    if scalar < min_scalar || scalar > 0x10ffff || (0xd800..=0xdfff).contains(&scalar) {
        return 0;
    }
    n
}

fn json_quote_into(out: &mut OutputBuf, bytes: &[u8]) {
    const HIGH: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
        0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
    ];
    const DIGITS: &[u8; 16] = b"0123456789abcdef";

    out.push_byte(b'"');
    let mut at = 0usize;
    while at < bytes.len() {
        let c = bytes[at];
        let span = if c >= 128 {
            json_utf8_span(&bytes[at..])
        } else {
            0
        };
        if span != 0 {
            out.push_bytes(&bytes[at..at + span]);
            at += span;
            continue;
        }
        at += 1;
        if c == b'"' || c == b'\\' {
            out.push_bytes(&[b'\\', c]);
        } else if c < 32 || c >= 127 {
            let scalar = if (128..160).contains(&c) {
                u32::from(HIGH[(c - 128) as usize])
            } else {
                u32::from(c)
            };
            let escaped = [
                b'\\',
                b'u',
                DIGITS[((scalar >> 12) & 15) as usize],
                DIGITS[((scalar >> 8) & 15) as usize],
                DIGITS[((scalar >> 4) & 15) as usize],
                DIGITS[(scalar & 15) as usize],
            ];
            out.push_bytes(&escaped);
        } else {
            out.push_byte(c);
        }
    }
    out.push_byte(b'"');
}

unsafe fn quoted_cstr(out: &mut OutputBuf, text: *const c_char) {
    unsafe {
        json_quote_into(out, cstr_bytes(text));
    }
}

unsafe fn quoted_key_cstr(out: &mut OutputBuf, text: *const c_char) {
    let raw = unsafe { cstr_bytes(text) };
    let mut folded = [0u8; 255];
    let n = raw.len().min(folded.len());
    for i in 0..n {
        let b = raw[i];
        folded[i] = if b.is_ascii_uppercase() { b + 32 } else { b };
    }
    json_quote_into(out, &folded[..n]);
}

/// Format an `f64` matching C `printf("%.10g", val)`.
fn emit_g10(out: &mut OutputBuf, val: f64) {
    if val.is_nan() {
        out.push_bytes(b"nan");
        return;
    }
    if val.is_infinite() {
        if val.is_sign_negative() {
            out.push_bytes(b"-inf");
        } else {
            out.push_bytes(b"inf");
        }
        return;
    }
    if val == 0.0 {
        if val.is_sign_negative() {
            out.push_bytes(b"-0");
        } else {
            out.push_byte(b'0');
        }
        return;
    }
    let neg = val.is_sign_negative();
    let abs = val.abs();

    // Format with 9 fractional digits in scientific notation (10 significant digits),
    // which performs IEEE round-to-even cleanly via Rust's Dragonbox/Grisu formatter.
    let sci = format!("{abs:.9e}");
    let (mantissa_str, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);

    // Collect the 10 significant digits (strip the decimal point from "d.ddddddddd").
    let mut digits = [0u8; 16];
    let mut dlen = 0usize;
    for b in mantissa_str.bytes() {
        if b.is_ascii_digit() && dlen < digits.len() {
            digits[dlen] = b;
            dlen += 1;
        }
    }
    while dlen > 1 && digits[dlen - 1] == b'0' {
        dlen -= 1;
    }

    if neg {
        out.push_byte(b'-');
    }

    if !(-4..10).contains(&exp) {
        // Scientific notation: d[.ddd]e[+-]XX
        out.push_byte(digits[0]);
        if dlen > 1 {
            out.push_byte(b'.');
            out.push_bytes(&digits[1..dlen]);
        }
        out.push_byte(b'e');
        if exp >= 0 {
            let _ = write!(out, "+{exp:02}");
        } else {
            let _ = write!(out, "-{:02}", -exp);
        }
    } else if exp >= 0 {
        let int_digits = (exp as usize) + 1;
        if int_digits >= dlen {
            out.push_bytes(&digits[..dlen]);
            for _ in dlen..int_digits {
                out.push_byte(b'0');
            }
        } else {
            out.push_bytes(&digits[..int_digits]);
            out.push_byte(b'.');
            out.push_bytes(&digits[int_digits..dlen]);
        }
    } else {
        out.push_bytes(b"0.");
        for _ in 0..((-exp - 1) as usize) {
            out.push_byte(b'0');
        }
        out.push_bytes(&digits[..dlen]);
    }
}

// ---- Flash / Save backend callbacks ----

unsafe extern "C" fn flash_read(
    _ctx: *mut c_void,
    offset: usize,
    data: *mut c_void,
    length: usize,
) -> bool {
    unsafe {
        let st = state_ptr();
        ensure_flash_len(st);
        let flash_len = (*st).flash.len();
        if offset > flash_len || length > flash_len - offset {
            return false;
        }
        ptr::copy_nonoverlapping((*st).flash.as_ptr().add(offset), data as *mut u8, length);
        true
    }
}

unsafe extern "C" fn flash_write(
    _ctx: *mut c_void,
    offset: usize,
    data: *const c_void,
    length: usize,
) -> bool {
    unsafe {
        let st = state_ptr();
        ensure_flash_len(st);
        let flash_len = (*st).flash.len();
        if offset > flash_len || length > flash_len - offset {
            return false;
        }
        ptr::copy_nonoverlapping(
            data as *const u8,
            (*st).flash.as_mut_ptr().add(offset),
            length,
        );
        (*st).flash_dirty = true;
        true
    }
}

fn build_data_folder_path(folder: &[u8], name: &[u8], out: &mut [u8; 256]) -> bool {
    let mut base_idx = 0usize;
    for (i, &b) in name.iter().enumerate() {
        if b == b'/' || b == b'\\' || b == b':' {
            base_idx = i + 1;
        }
    }
    let base = &name[base_idx..];
    if base.is_empty() {
        return false;
    }
    let total = folder.len() + 1 + base.len();
    if total >= out.len() {
        return false;
    }
    out[..folder.len()].copy_from_slice(folder);
    out[folder.len()] = b'/';
    for (i, &b) in base.iter().enumerate() {
        out[folder.len() + 1 + i] = b.to_ascii_uppercase();
    }
    out[total] = 0;
    true
}

/// Resolve an original disc file name, preferring its full spelling and then
/// the ISO 9660 eight-character stem used by older discs.
unsafe fn lookup_data_file(
    name: *const c_char,
    read: unsafe extern "C" fn(*mut c_void, *const c_char, *mut u8, c_uint) -> c_int,
    host_ctx: *mut c_void,
    path: &mut [u8; 256],
) -> Option<c_uint> {
    unsafe {
        let folder = strip_nul(active_profile().data_folder?);
        if !build_data_folder_path(folder, cstr_bytes(name), path) {
            return None;
        }
        let mut size = read(host_ctx, path.as_ptr().cast(), ptr::null_mut(), 0);
        if size < 0 {
            let end = path.iter().position(|&b| b == 0)?;
            let stem_end = folder.len() + 1 + 8;
            let dot = path[folder.len() + 1..end].iter().rposition(|&b| b == b'.')?
                + folder.len() + 1;
            if dot <= stem_end {
                return None;
            }
            path.copy_within(dot..=end, stem_end);
            size = read(host_ctx, path.as_ptr().cast(), ptr::null_mut(), 0);
        }
        c_uint::try_from(size).ok()
    }
}

unsafe extern "C" fn read_file(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut c_char,
    cap: c_uint,
    length: *mut c_uint,
) -> bool {
    unsafe {
        if game_read_file(name, out, cap, length) {
            return true;
        }
        let st = state_ptr();
        let Some(read_data) = (*st).host.data else {
            return false;
        };
        let host_ctx = (*st).host.ctx;
        let mut path = [0u8; 256];
        let Some(size) = lookup_data_file(name, read_data, host_ctx, &mut path) else {
            return false;
        };
        if size >= cap || read_data(host_ctx, path.as_ptr().cast(), out.cast(), cap) != size as c_int {
            return false;
        }
        *out.add(size as usize) = 0;
        *length = size;
        true
    }
}

unsafe extern "C" fn write_file(
    _ctx: *mut c_void,
    name: *const c_char,
    data: *const c_char,
    length: c_uint,
) -> bool {
    unsafe {
        let ok = game_write_file(name, data, length);
        let st = state_ptr();
        if (*st).flash_dirty {
            if let Some(f) = (*st).host.save_commit {
                let ctx = (*st).host.ctx;
                (*st).flash_dirty = false;
                f(ctx, ok);
                return ok;
            }
        }
        (*st).flash_dirty = false;
        ok
    }
}

unsafe extern "C" fn file_exists(_ctx: *mut c_void, name: *const c_char) -> bool {
    unsafe {
        if game_file_exists(name) {
            return true;
        }
        let st = state_ptr();
        let mut path = [0u8; 256];
        (*st).host.data.is_some_and(|read| {
            lookup_data_file(name, read, (*st).host.ctx, &mut path).is_some()
        })
    }
}

unsafe extern "C" fn remove_file(_ctx: *mut c_void, name: *const c_char) -> bool {
    unsafe {
        let ok = game_remove_file(name);
        let st = state_ptr();
        if (*st).flash_dirty {
            if let Some(f) = (*st).host.save_commit {
                let ctx = (*st).host.ctx;
                (*st).flash_dirty = false;
                f(ctx, ok);
                return ok;
            }
        }
        (*st).flash_dirty = false;
        ok
    }
}

unsafe extern "C" fn rename_file(
    _ctx: *mut c_void,
    old: *const c_char,
    name: *const c_char,
) -> bool {
    unsafe {
        let ok = game_rename_file(old, name);
        let st = state_ptr();
        if (*st).flash_dirty {
            if let Some(f) = (*st).host.save_commit {
                let ctx = (*st).host.ctx;
                (*st).flash_dirty = false;
                f(ctx, ok);
                return ok;
            }
        }
        (*st).flash_dirty = false;
        ok
    }
}

// ---- Audio (runtime/session/audio.inc) ----

unsafe extern "C" fn sound(_ctx: *mut c_void, channel: c_uint, m: *const dg_member_t) {
    unsafe {
        let st = state_ptr();
        if channel >= DG_SOUND_CHANNELS {
            lv_fail((*st).values, c"native audio channel".as_ptr());
            return;
        }
        let ch = channel as usize;
        let ticks = (*(*st).director).ticks;
        (*st).sound_paused[ch] = false;
        crate::diagnostics::event(|| {
            format!("sound {channel} {}", if m.is_null() { 0 } else { (*m).id })
        });
        let sl = &mut (*st).sound_loops[ch];
        sl.started = ticks;
        sl.position = 0;
        if !m.is_null() {
            let mr = &*m;
            sl.looping = mr.looping != 0;
            sl.rate = mr.rate;
            sl.frames = mr.samples;
            sl.start = mr.loop_start;
            sl.end = if mr.loop_end < mr.samples {
                mr.loop_end
            } else {
                mr.samples
            };
        } else {
            sl.looping = false;
            sl.rate = 0;
            sl.frames = 0;
            sl.start = 0;
            sl.end = 0;
        }
        if sl.start >= sl.end {
            sl.start = 0;
            sl.end = sl.frames;
        }
        (*st).busy_until[ch] = if !m.is_null() && (*m).looping != 0 {
            u32::MAX
        } else if !m.is_null() && (*m).rate != 0 {
            let rate = u64::from((*m).rate);
            let samples = u64::from((*m).samples);
            ticks.wrapping_add(((samples * 60 + rate - 1) / rate) as u32)
        } else {
            ticks
        };
        (*st).sound_started[ch] = ticks;
        (*st).stream_duration_ms[ch] = 0;
        (*st).sound_count = (*st).sound_count.wrapping_add(1);
        let Some(f) = (*st).host.sound else {
            return;
        };
        let host_ctx = (*st).host.ctx;
        if m.is_null() || (*m).asset.is_null() || *(*m).asset == 0 {
            f(host_ctx, channel, ptr::null(), false, 0, 0);
        } else {
            f(
                host_ctx,
                channel,
                (*m).asset,
                (*m).looping != 0,
                (*m).loop_start,
                (*m).loop_end,
            );
        }
    }
}

unsafe extern "C" fn sound_busy(_ctx: *mut c_void, channel: c_uint) -> bool {
    unsafe {
        if channel >= DG_SOUND_CHANNELS {
            return false;
        }
        let st = state_ptr();
        let ch = channel as usize;
        let ticks = (*(*st).director).ticks;
        if (*st).sound_paused[ch] || ticks < (*st).busy_until[ch] {
            return true;
        }
        if (*st).stream_duration_ms[ch] != 0
            || (!(*st).sound_loops[ch].looping && (*st).busy_until[ch] > (*st).sound_started[ch])
        {
            if let Some(pos_fn) = (*st).host.sound_position {
                if ticks < (*st).busy_until[ch].wrapping_add(120)
                    && pos_fn((*st).host.ctx, channel) >= 0
                {
                    return true;
                }
            }
        }
        false
    }
}

unsafe extern "C" fn sound_pause(_ctx: *mut c_void, channel: c_uint, paused: bool) {
    unsafe {
        if channel >= DG_SOUND_CHANNELS {
            return;
        }
        let st = state_ptr();
        let ch = channel as usize;
        if (*st).sound_paused[ch] == paused || (paused && !sound_busy(ptr::null_mut(), channel)) {
            return;
        }
        let ticks = (*(*st).director).ticks;
        if paused {
            (*st).sound_paused_at[ch] = ticks;
        } else {
            let held = ticks.wrapping_sub((*st).sound_paused_at[ch]);
            (*st).sound_loops[ch].started = (*st).sound_loops[ch].started.wrapping_add(held);
            if (*st).busy_until[ch] != u32::MAX {
                (*st).busy_until[ch] = (*st).busy_until[ch].wrapping_add(held);
            }
            (*st).sound_started[ch] = (*st).sound_started[ch].wrapping_add(held);
        }
        (*st).sound_paused[ch] = paused;
        if let Some(f) = (*st).host.sound_pause {
            f((*st).host.ctx, channel, paused);
        }
    }
}

#[inline]
unsafe fn sound_frame(st: *const WebState, ch: usize, now: u32) -> u64 {
    let sl = unsafe { (*st).sound_loops[ch] };
    let mut position = sl
        .position
        .wrapping_add(u64::from(now.wrapping_sub(sl.started)) * u64::from(sl.rate) / 60);
    if sl.looping && position >= u64::from(sl.end) && sl.end > sl.start {
        let start = u64::from(sl.start);
        let span = u64::from(sl.end - sl.start);
        position = start + (position - start) % span;
    }
    position
}

unsafe extern "C" fn sound_break_loop(_ctx: *mut c_void, channel: c_uint) {
    unsafe {
        if channel >= DG_SOUND_CHANNELS {
            return;
        }
        let st = state_ptr();
        let ch = channel as usize;
        if !(*st).sound_loops[ch].looping {
            return;
        }
        if (*st).host.sound.is_some() && (*st).host.sound_break_loop.is_none() {
            lv_fail(
                (*st).values,
                c"host sound loop release service unavailable".as_ptr(),
            );
            return;
        }
        let now = if (*st).sound_paused[ch] {
            (*st).sound_paused_at[ch]
        } else {
            (*(*st).director).ticks
        };
        let rate = (*st).sound_loops[ch].rate;
        let frames = (*st).sound_loops[ch].frames;
        let position = sound_frame(st, ch, now);
        let tail = if rate != 0 && position < u64::from(frames) {
            let r = u64::from(rate);
            (((u64::from(frames) - position) * 60 + r - 1) / r) as u32
        } else {
            0
        };
        (*st).busy_until[ch] = now.wrapping_add(tail);
        (*st).sound_loops[ch].looping = false;
        (*st).sound_loops[ch].position = position;
        (*st).sound_loops[ch].started = now;
        if let Some(f) = (*st).host.sound_break_loop {
            f((*st).host.ctx, channel);
        }
    }
}

unsafe extern "C" fn stream_duration(_ctx: *mut c_void, channel: c_uint) -> c_uint {
    if channel >= DG_SOUND_CHANNELS {
        return 0;
    }
    unsafe { (*state_ptr()).stream_duration_ms[channel as usize] }
}

unsafe extern "C" fn sound_position(_ctx: *mut c_void, channel: c_uint) -> c_uint {
    unsafe {
        if channel >= DG_SOUND_CHANNELS {
            return 0;
        }
        let st = state_ptr();
        let ch = channel as usize;
        if let Some(pos_fn) = (*st).host.sound_position {
            if sound_busy(ptr::null_mut(), channel) {
                let live = pos_fn((*st).host.ctx, channel);
                if live >= 0 {
                    return live as c_uint;
                }
            }
        }
        let now = if (*st).sound_paused[ch] {
            (*st).sound_paused_at[ch]
        } else {
            (*(*st).director).ticks
        };
        let rate = (*st).sound_loops[ch].rate;
        if rate != 0 {
            let mut position = sound_frame(st, ch, now);
            let frames = u64::from((*st).sound_loops[ch].frames);
            if position > frames {
                position = frames;
            }
            return (position * 1000 / u64::from(rate)) as c_uint;
        }
        let started = (*st).sound_started[ch];
        if now > started {
            (now - started).wrapping_mul(1000) / 60
        } else {
            0
        }
    }
}

// ---- Platform callbacks ----

unsafe extern "C" fn trace(_ctx: *mut c_void, text: *const c_char) {
    unsafe {
        let st = state_ptr();
        if let Some(f) = (*st).host.trace {
            f((*st).host.ctx, text);
        }
    }
}

unsafe extern "C" fn play_file(_ctx: *mut c_void, channel: c_uint, name: *const c_char) {
    unsafe {
        if channel >= DG_SOUND_CHANNELS {
            return;
        }
        let st = state_ptr();
        let ch = channel as usize;
        (*st).sound_loops[ch].looping = false;
        (*st).sound_loops[ch].rate = 0;
        (*st).sound_paused[ch] = false;
        let milliseconds = match (*st).host.stream {
            Some(f) => f((*st).host.ctx, channel, name),
            None => 0,
        };
        let ticks = (*(*st).director).ticks;
        (*st).busy_until[ch] =
            ticks.wrapping_add((milliseconds.wrapping_mul(60).wrapping_add(999)) / 1000);
        (*st).sound_started[ch] = ticks;
        (*st).stream_duration_ms[ch] = if name.is_null() { 0 } else { milliseconds };
        (*st).sound_count = (*st).sound_count.wrapping_add(1);
    }
}

unsafe extern "C" fn read_data(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut c_char,
    cap: c_uint,
    length: *mut c_uint,
) -> bool {
    unsafe {
        let st = state_ptr();
        let data_fn = (*st).host.data;
        let host_ctx = (*st).host.ctx;
        let size = match data_fn {
            Some(f) => f(host_ctx, name, ptr::null_mut(), 0),
            None => -1,
        };
        if size < 0 {
            return false;
        }
        if (size as u32) > cap {
            *length = 0;
            return false;
        }
        let f = data_fn.unwrap();
        *length = f(host_ctx, name, out as *mut u8, cap) as c_uint;
        true
    }
}

unsafe extern "C" fn find_movie(
    _ctx: *mut c_void,
    stem: *const c_char,
    file: c_uint,
) -> *const dg_movie_t {
    unsafe {
        let st = state_ptr();
        let count = (*st).dg_registry_count as usize;
        for i in 0..count {
            let m = *(*st).dg_registry.add(i);
            if stem.is_null() {
                if u32::from((*m).id) == file {
                    return m;
                }
                continue;
            }
            let s_bytes = cstr_bytes(stem);
            let n_bytes = cstr_bytes((*(*m).code).name);
            let n_stem = match n_bytes.iter().position(|&b| b == b'.') {
                Some(dot) => &n_bytes[..dot],
                None => n_bytes,
            };
            if s_bytes.eq_ignore_ascii_case(n_stem) {
                return m;
            }
        }
        ptr::null()
    }
}

unsafe extern "C" fn hit(
    _ctx: *mut c_void,
    m: *const dg_member_t,
    ink: c_uint,
    x: c_int,
    y: c_int,
) -> bool {
    unsafe {
        let st = state_ptr();
        wc_hit((*st).compositor, (*st).values, m, ink, x, y)
    }
}

unsafe extern "C" fn rich_text(
    _ctx: *mut c_void,
    text: *const c_char,
    width: c_int,
    height: c_int,
    formats: *const dg_text_format_t,
    count: c_uint,
    out: *mut u32,
) -> bool {
    unsafe {
        let st = state_ptr();
        match (*st).host.rich_text {
            Some(f) => f((*st).host.ctx, text, width, height, formats, count, out),
            None => false,
        }
    }
}

unsafe extern "C" fn rich_layout(
    _ctx: *mut c_void,
    text: *const c_char,
    width: c_int,
    height: c_int,
    formats: *const dg_text_format_t,
    count: c_uint,
    boxes: *mut i16,
    max: c_int,
) -> c_int {
    unsafe {
        let st = state_ptr();
        match (*st).host.rich_layout {
            Some(f) => f(
                (*st).host.ctx,
                text,
                width,
                height,
                formats,
                count,
                boxes,
                max,
            ),
            None => 0,
        }
    }
}

unsafe extern "C" fn read_asset(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut u8,
    cap: u32,
) -> u32 {
    unsafe {
        let st = state_ptr();
        match (*st).host.asset {
            Some(f) => f((*st).host.ctx, name, out, cap),
            None => 0,
        }
    }
}

unsafe extern "C" fn view_asset(
    _ctx: *mut c_void,
    name: *const c_char,
    length: *mut u32,
) -> *const u8 {
    unsafe {
        let st = state_ptr();
        match (*st).host.asset_view {
            Some(f) => f((*st).host.ctx, name, length),
            None => ptr::null(),
        }
    }
}

unsafe extern "C" fn video_frame(
    _ctx: *mut c_void,
    owner: *const dg_runtime_t,
    sprite: c_uint,
    out: *mut u32,
    cap: u32,
    width: *mut c_uint,
    height: *mut c_uint,
) -> bool {
    unsafe {
        let st = state_ptr();
        let id = dg_video_player_id(owner, sprite);
        match (*st).host.video_frame {
            Some(f) => f((*st).host.ctx, id, out, cap, width, height),
            None => false,
        }
    }
}

unsafe extern "C" fn video_yuv(
    _ctx: *mut c_void,
    owner: *const dg_runtime_t,
    sprite: c_uint,
    out: *mut wc_video_yuv_t,
) -> bool {
    unsafe {
        let st = state_ptr();
        let id = dg_video_player_id(owner, sprite);
        match (*st).host.video_yuv {
            Some(f) => f((*st).host.ctx, id, out),
            None => false,
        }
    }
}

unsafe extern "C" fn text_position(
    _ctx: *mut c_void,
    member: u32,
    position: c_int,
    x: *mut c_int,
    y: *mut c_int,
) -> bool {
    unsafe {
        let st = state_ptr();
        let vals = (*st).values;
        let mut active = (*vals).context as *mut dg_runtime_t;
        if dg_p_d10(&(*active).profile) {
            active = dg_member_context(active, member);
        }
        let m = dg_member(active, member);
        if m.is_null() {
            return false;
        }
        let mut text = (*m).text;
        for j in 0..(*active).field_count as usize {
            if (*active).field_members[j] == member {
                text = lv_cstr(vals, (*vals).roots[DG_FIELD_TEXT_ROOT as usize + j]);
            }
        }
        let mut width = u32::from((*m).width);
        let mut height = u32::from((*m).height);
        if dg_p_cap_text_box(&(*active).profile) {
            dg_text_dimensions(active, (*m).id, false, &mut width, &mut height);
        }
        let _ = height;
        wc_text_position(
            (*st).compositor,
            active,
            m,
            text,
            width as c_int,
            position,
            x,
            y,
        )
    }
}

unsafe extern "C" fn text_height(_ctx: *mut c_void, member: u32, width: c_uint) -> c_int {
    unsafe {
        let st = state_ptr();
        let vals = (*st).values;
        let mut active = (*vals).context as *mut dg_runtime_t;
        if dg_p_d10(&(*active).profile) {
            active = dg_member_context(active, member);
        }
        let m = dg_member(active, member);
        if m.is_null() {
            return -1;
        }
        let mut text = (*m).text;
        for j in 0..(*active).field_count as usize {
            if (*active).field_members[j] == member {
                text = lv_cstr(vals, (*vals).roots[DG_FIELD_TEXT_ROOT as usize + j]);
            }
        }
        wc_text_height((*st).compositor, active, m, text, width as c_int)
    }
}

unsafe extern "C" fn text_char_at(
    _ctx: *mut c_void,
    member: u32,
    sprite: c_uint,
    x: c_int,
    y: c_int,
) -> c_int {
    unsafe {
        let st = state_ptr();
        let vals = (*st).values;
        let mut active = (*vals).context as *mut dg_runtime_t;
        if dg_p_d10(&(*active).profile) {
            active = dg_member_context(active, member);
        }
        let m = dg_member(active, member);
        if m.is_null() {
            return -1;
        }
        let mut text = (*m).text;
        for j in 0..(*active).field_count as usize {
            if (*active).field_members[j] == (*m).id {
                text = lv_cstr(vals, (*vals).roots[DG_FIELD_TEXT_ROOT as usize + j]);
            }
        }
        let mut member_width: c_uint = 0;
        let mut member_height: c_uint = 0;
        dg_text_dimensions(active, (*m).id, false, &mut member_width, &mut member_height);
        let mut width = member_width as c_int;
        let mut height = member_height as c_int;
        if sprite != 0 && sprite < DG_SPRITES {
            let mut flat = (*active).sprites[sprite as usize];
            flat.value.rotation = 0;
            flat.value.skew = 0;
            flat.custom_quad = false;
            flat.flip_h = false;
            flat.flip_v = false;
            let (mut l, mut t, mut r, mut b) = (0, 0, 0, 0);
            dg_sprite_bounds(active, &flat, &mut l, &mut t, &mut r, &mut b);
            width = r - l;
            height = b - t;
        }
        wc_text_char_at((*st).compositor, active, m, text, width, height, x, y)
    }
}

unsafe extern "C" fn member_resident(_ctx: *mut c_void, member: u32, load: bool) -> bool {
    unsafe {
        let st = state_ptr();
        let ctx_rt = dg_member_context((*(*st).values).context as *mut dg_runtime_t, member);
        wc_member_resident((*st).compositor, ctx_rt, member, load)
    }
}

unsafe extern "C" fn read_image(
    _ctx: *mut c_void,
    member: u32,
    out: *mut dg_pixel_image_t,
) -> bool {
    unsafe {
        let st = state_ptr();
        let active = (*(*st).values).context as *mut dg_runtime_t;
        let ctx_rt = if member == 0 { active } else { dg_member_context(active, member) };
        wc_read_image((*st).compositor, ctx_rt, member, out)
    }
}

unsafe extern "C" fn flash_field_hit(
    _ctx: *mut c_void,
    owner: *mut dg_runtime_t,
    field: *mut dg_flash_instance,
    x: f32,
    y: f32,
) -> bool {
    unsafe {
        let st = state_ptr();
        wc_flash_field_hit((*st).compositor, owner, field, x, y)
    }
}

unsafe extern "C" fn capture_stage(_ctx: *mut c_void, member: u32) {
    unsafe {
        let st = state_ptr();
        wc_capture_stage((*st).compositor, member);
    }
}

unsafe extern "C" fn rasterize(
    _ctx: *mut c_void,
    text: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
    coverage: *mut u8,
) -> bool {
    unsafe {
        let st = state_ptr();
        match (*st).host.text {
            Some(f) => f((*st).host.ctx, text, width, height, style, coverage),
            None => false,
        }
    }
}

unsafe extern "C" fn layout(
    _ctx: *mut c_void,
    text: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
    boxes: *mut i16,
    max_chars: c_int,
) -> c_int {
    unsafe {
        let st = state_ptr();
        match (*st).host.layout {
            Some(f) => f((*st).host.ctx, text, width, height, style, boxes, max_chars),
            None => 0,
        }
    }
}

// ---- Profile-driven path / stream callbacks ----

unsafe extern "C" fn game_movie_path(_ctx: *mut c_void) -> *const c_char {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        let movie = if !(*dir).movie.is_null() {
            cstr_bytes((*(*(*dir).movie).code).name)
        } else {
            b""
        };
        active_profile()
            .movie_directory(movie)
            .map(cstr_ptr)
            .unwrap_or(ptr::null())
    }
}

// Matches `runtime/director/stream_name.h`.
unsafe extern "C" fn game_stream_name(_ctx: *mut c_void, name: *const c_char) -> *const c_char {
    let profile = active_profile();
    let keys = profile.stream_names;
    let name_bytes = unsafe { cstr_bytes(name) };
    for &k in keys {
        if strip_nul(k) == name_bytes {
            return cstr_ptr(k);
        }
    }
    // An empty result marks an exact name verified absent from this edition.
    // Honor an actual packaged entry above, including one from a repaired disc.
    if profile
        .absent_streams
        .iter()
        .any(|k| strip_nul(k) == name_bytes)
    {
        return c"".as_ptr();
    }
    if keys.is_empty() && profile.absent_streams.is_empty() {
        return name;
    }
    let prefix_len = match name_bytes.iter().rposition(|&b| b == b'/') {
        Some(pos) => pos + 1,
        None => 0,
    };
    if prefix_len + 9 > 256 {
        return ptr::null();
    }
    let mut short = [0u8; 256];
    short[..prefix_len].copy_from_slice(&name_bytes[..prefix_len]);
    let mut n = prefix_len;
    for &b in &name_bytes[prefix_len..] {
        if n >= prefix_len + 8 {
            break;
        }
        if b.is_ascii_lowercase() || b.is_ascii_digit() {
            short[n] = b;
            n += 1;
        }
    }
    if n == prefix_len {
        return ptr::null();
    }
    let candidate = &short[..n];
    for &k in keys {
        if strip_nul(k) == candidate {
            return cstr_ptr(k);
        }
    }
    ptr::null()
}

unsafe extern "C" fn game_data_folder(_ctx: *mut c_void) -> *const c_char {
    match active_profile().data_folder {
        Some(df) => cstr_ptr(df),
        None => ptr::null(),
    }
}

// ---- Movie lookup & entry ----

unsafe fn remember_alias(st: *mut WebState, name: &[u8]) {
    unsafe {
        let alias = &mut (*st).found_alias;
        let max_len = alias.len() - 1;
        let mut n = name.len().min(max_len);
        for i in 0..n {
            alias[i] = name[i] as c_char;
        }
        if !name.contains(&b'.') {
            for &b in b".dxr" {
                if n < max_len {
                    alias[n] = b as c_char;
                    n += 1;
                }
            }
        }
        alias[n] = 0;
    }
}

unsafe fn find_movie_bytes(st: *mut WebState, name: &[u8]) -> *const dg_movie_t {
    unsafe {
        (*st).found_alias[0] = 0;
        let mut normalized = [0u8; 64];
        let mut len = name.len().min(63);
        for i in 0..len {
            let b = name[i];
            normalized[i] = if b.is_ascii_lowercase() { b - 32 } else { b };
        }
        if !normalized[..len].contains(&b'.') && len + 4 < normalized.len() {
            normalized[len..len + 4].copy_from_slice(b".DXR");
            len += 4;
        }
        if let Some(ext) = normalized[..len].iter().rposition(|&b| b == b'.') {
            if &normalized[ext..len] == b".DCR" || &normalized[ext..len] == b".DIR" {
                normalized[ext..ext + 4].copy_from_slice(b".DXR");
            }
        }
        let count = (*st).dg_registry_count as usize;
        for i in 0..count {
            let m = *(*st).dg_registry.add(i);
            if cstr_bytes((*(*m).code).name) == &normalized[..len] {
                return m;
            }
        }
        if let Some(dot) = normalized[..len].iter().position(|&b| b == b'.') {
            let mut stem = 0usize;
            while let Some(rel) = find_subslice(&normalized[stem..dot], b"__") {
                stem += rel + 2;
            }
            if stem == 0 && &normalized[dot..len] == b".DXR"
                && let Some(alias) = active_profile().unqualified_movie(&normalized[..dot])
            {
                for i in 0..count {
                    let m = *(*st).dg_registry.add(i);
                    if cstr_bytes((*(*m).code).name) == alias {
                        remember_alias(st, name);
                        return m;
                    }
                }
            }
            if dot - stem > 8 {
                let ext_len = len - dot;
                normalized.copy_within(dot..len, stem + 8);
                len = stem + 8 + ext_len;
                for i in 0..count {
                    let m = *(*st).dg_registry.add(i);
                    if cstr_bytes((*(*m).code).name) == &normalized[..len] {
                        if dg_p_d10(&(*(*st).director).profile) {
                            remember_alias(st, name);
                        }
                        return m;
                    }
                }
            }
        }
        ptr::null()
    }
}

fn qualifier(from: &[u8], out: &mut [u8; 64]) -> usize {
    let mut n = 0usize;
    for &b in from {
        if n + 1 >= out.len() {
            break;
        }
        let c = b.to_ascii_uppercase();
        out[n] = if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' {
            c
        } else {
            b'_'
        };
        n += 1;
    }
    out[n] = 0;
    n
}

fn short_name(name: &[u8], out: &mut [u8; 64]) -> usize {
    let dot = name.iter().rposition(|&b| b == b'.');
    let stem_end = dot.unwrap_or(name.len());
    let mut n = 0usize;
    for &b in &name[..stem_end] {
        if n >= 8 || n + 1 >= out.len() {
            break;
        }
        if b.is_ascii_alphanumeric() {
            out[n] = b;
            n += 1;
        }
    }
    if let Some(dot_idx) = dot {
        let ext = &name[dot_idx..];
        let copy = ext.len().min(out.len() - 1 - n);
        out[n..n + copy].copy_from_slice(&ext[..copy]);
        n += copy;
    }
    out[n] = 0;
    n
}

unsafe fn find_path_stem(st: *mut WebState, path: &[u8], movie: &[u8]) -> *const dg_movie_t {
    unsafe {
        let mut base = 0usize;
        let mut folder: Option<&[u8]> = None;
        for (i, &b) in path.iter().enumerate() {
            if b == b':' || b == b'\\' || b == b'/' {
                if i > base && !(i - base == 1 && path[base] == b'@') {
                    folder = Some(&path[base..i]);
                }
                base = i + 1;
            }
        }
        let stem = &movie[..movie.len().min(63)];
        let mut candidate = [0u8; 160];
        let mut prefix = [0u8; 64];
        if let Some(f) = folder {
            let plen = qualifier(f, &mut prefix);
            let clen = join_qualified(&prefix[..plen], stem, &mut candidate);
            let m = find_movie_bytes(st, &candidate[..clen]);
            if !m.is_null() {
                remember_alias(st, stem);
                return m;
            }
        }
        let dir = (*st).director;
        let current = if !(*dir).movie.is_null() {
            cstr_bytes((*(*(*dir).movie).code).name)
        } else {
            b""
        };
        if let Some(split) = find_subslice(current, b"__") {
            if split < prefix.len() {
                let clen = join_qualified(&current[..split], stem, &mut candidate);
                let m = find_movie_bytes(st, &candidate[..clen]);
                if !m.is_null() {
                    remember_alias(st, stem);
                    return m;
                }
            }
        }
        find_movie_bytes(st, stem)
    }
}

fn join_qualified(prefix: &[u8], stem: &[u8], out: &mut [u8; 160]) -> usize {
    let max_len = out.len() - 1;
    let mut n = 0usize;
    let p = prefix.len().min(max_len);
    out[..p].copy_from_slice(&prefix[..p]);
    n += p;
    for &b in b"__" {
        if n < max_len {
            out[n] = b;
            n += 1;
        }
    }
    let s = stem.len().min(max_len - n);
    out[n..n + s].copy_from_slice(&stem[..s]);
    n += s;
    out[n] = 0;
    n
}

unsafe fn find_path(st: *mut WebState, path: &[u8], movie: &[u8]) -> *const dg_movie_t {
    unsafe {
        let m = find_path_stem(st, path, movie);
        let mut short_buf = [0u8; 64];
        let slen = short_name(movie, &mut short_buf);
        if !m.is_null() || &short_buf[..slen] == movie {
            return m;
        }
        let m = find_path_stem(st, path, &short_buf[..slen]);
        if !m.is_null() {
            remember_alias(st, movie);
        }
        m
    }
}

unsafe fn enter(st: *mut WebState, movie: *const dg_movie_t, frame: u32) -> bool {
    unsafe {
        if movie.is_null() {
            lv_fail((*st).values, c"missing movie".as_ptr());
            return false;
        }
        let mut shared: [*const dg_movie_t; DG_FILES as usize] = [ptr::null(); DG_FILES as usize];
        let mut count = 0usize;
        let cast_count = usize::from((*movie).cast_count);
        let reg_count = (*st).dg_registry_count as usize;
        for i in 0..cast_count {
            let cast = &*(*movie).casts.add(i);
            if cast.file != (*movie).id {
                for j in 0..reg_count {
                    let reg = *(*st).dg_registry.add(j);
                    if (*reg).id == cast.file {
                        if !shared[..count].contains(&reg) && count < DG_FILES as usize {
                            shared[count] = reg;
                            count += 1;
                        }
                    }
                }
            }
        }
        let dir = (*st).director;
        let ticks = (*dir).ticks;
        let mname = cstr_bytes((*(*movie).code).name);
        (*st).output.push_bytes(b"ENTER ");
        (*st).output.push_bytes(mname);
        let _ = write!((*st).output, " frame={frame} tick={ticks}\n");
        if let Some(trace_fn) = (*st).host.trace {
            let mut line = [0u8; 96];
            let mut n = 0usize;
            let append = |buf: &mut [u8; 96], n: &mut usize, s: &[u8]| {
                let avail = (buf.len() - 1).saturating_sub(*n);
                let take = s.len().min(avail);
                buf[*n..*n + take].copy_from_slice(&s[..take]);
                *n += take;
            };
            append(&mut line, &mut n, b"ENTER ");
            append(&mut line, &mut n, mname);
            let tail = format!(" frame={frame} tick={ticks}");
            append(&mut line, &mut n, tail.as_bytes());
            line[n] = 0;
            trace_fn((*st).host.ctx, line.as_ptr() as *const c_char);
        }
        if dg_p_d10(&(*dir).profile) {
            (*dir).movie_alias = (*st).found_alias;
            (*st).found_alias[0] = 0;
        }
        dg_enter(dir, movie, frame, shared.as_ptr(), count as c_uint)
    }
}

// ---- Video (runtime/session/video.inc) ----

unsafe fn close_videos(st: *mut WebState) {
    unsafe {
        if let Some(video_fn) = (*st).host.video {
            let ctx = (*st).host.ctx;
            for i in 0..(*st).video_entries.len() {
                let id = (*st).video_entries.as_slice()[i].id;
                if id != 0 {
                    video_fn(ctx, id, ptr::null(), c"".as_ptr(), 0.0, 0.0, 0, 0.0);
                }
            }
        }
        for e in &mut (*st).video_entries {
            *e = WebVideoEntry::default();
        }
    }
}

unsafe fn collect_videos(
    d: *mut dg_runtime_t,
    requests: &mut Vec<WebVideoRequest>,
    sound_on: bool,
    paused: bool,
) -> bool {
    unsafe {
        for channel in 1..DG_SPRITES {
            let s = &(*d).sprites[channel as usize];
            let m = if s.value.type_ != 0 {
                dg_member(d, s.value.member)
            } else {
                ptr::null()
            };
            if dg_has_media(m) {
                if requests.len() == DG_SPRITES as usize {
                    lv_fail(
                        (*d).values,
                        c"concurrent digital video capacity exceeded".as_ptr(),
                    );
                    return false;
                }
                let id = dg_video_player_id(d, channel);
                requests.push(WebVideoRequest {
                    owner: d,
                    member: m,
                    channel,
                    id,
                    sound: sound_on,
                    paused,
                });
            }
            if dg_p_d10(&(*d).profile) && !dg_linked_movie(d, channel).is_null() {
                let child = dg_linked_begin(d, channel);
                let ok = !child.is_null()
                    && collect_videos(
                        child,
                        requests,
                        sound_on && !m.is_null() && ((*m).linked_flags & 8) != 0,
                        paused || s.film_paused || (*child).linked_paused,
                    );
                dg_linked_end(d);
                if !ok {
                    return false;
                }
            }
        }
        true
    }
}

unsafe fn update_videos(st: *mut WebState) {
    unsafe {
        let Some(video_fn) = (*st).host.video else {
            return;
        };
        let mut requests = Vec::new();
        if !collect_videos((*st).director, &mut requests, true, false) {
            return;
        }
        let ctx = (*st).host.ctx;
        for i in 0..(*st).video_entries.len() {
            let entry = (*st).video_entries.as_slice()[i];
            if entry.id == 0 {
                continue;
            }
            let found = requests
                .iter()
                .any(|r| entry.id == r.id && entry.member == (*r.member).id);
            if !found {
                (*st).video_entries.as_mut_slice()[i] = WebVideoEntry::default();
                crate::diagnostics::feature(|| format!("video-stop {}", entry.id));
                video_fn(ctx, entry.id, ptr::null(), c"".as_ptr(), 0.0, 0.0, 0, 0.0);
            }
        }
        for req in &requests {
            let d = req.owner;
            let s = &(*d).sprites[req.channel as usize];
            let m = req.member;
            let mut slot = (*st)
                .video_entries
                .iter()
                .position(|e| e.id == req.id);
            if slot.is_none() {
                slot = (*st).video_entries.iter().position(|e| e.id == 0);
                let Some(idx) = slot else {
                    lv_fail(
                        (*(*st).director).values,
                        c"concurrent digital video capacity exceeded".as_ptr(),
                    );
                    return;
                };
                crate::diagnostics::feature(|| format!("video-start {} {}", req.id, (*m).id));
                (*st).video_entries.as_mut_slice()[idx] = WebVideoEntry {
                    id: req.id,
                    member: (*m).id,
                };
            }
            let volume = if (*d).sound_level <= 0 {
                0.0f32
            } else if (*d).sound_level >= 7 {
                1.0f32
            } else {
                (*d).sound_level as f32 / 7.0f32
            };
            let video = if dg_is_video(m) && !(*m).asset.is_null() && ((*m).video_flags & 512) == 0
            {
                (*m).asset
            } else {
                c"".as_ptr()
            };
            let audio = if req.sound && !(*m).video_audio.is_null() && dg_media_sound(m) {
                (*m).video_audio
            } else {
                c"".as_ptr()
            };
            video_fn(
                ctx,
                req.id,
                video,
                audio,
                s.video_time,
                if req.paused { 0.0 } else { s.video_rate },
                s.video_serial,
                volume * (s.video_volume as f32) / 255.0f32,
            );
        }
    }
}

// ---- Flash event audio (runtime/session/flash_audio.inc & runtime/flash/flash_audio.h) ----

unsafe fn close_flash_audio(st: *mut WebState) {
    unsafe {
        if let Some(flash_fn) = (*st).host.flash_sound {
            let ctx = (*st).host.ctx;
            for i in 0..WEB_FLASH_VOICES {
                let id = (*st).flash_voices[i];
                if id != 0 {
                    flash_fn(ctx, id, ptr::null());
                }
            }
        }
        (*st).flash_voices = [0; WEB_FLASH_VOICES];
    }
}

unsafe fn dg_flash_audio_collect(
    d: *mut dg_runtime_t,
    out: &mut [dg_flash_audio_t],
    count: &mut usize,
    sound_on: bool,
    paused: bool,
) -> bool {
    unsafe {
        let voices = dg_flash_audio_count(d);
        for n in 0..voices {
            if *count == out.len() {
                lv_fail(
                    (*d).values,
                    c"concurrent Flash event sound capacity exceeded".as_ptr(),
                );
                return false;
            }
            let v = &mut out[*count];
            *count += 1;
            if !dg_flash_audio_at(d, n, v) {
                lv_fail((*d).values, c"Flash event sound snapshot changed".as_ptr());
                return false;
            }
            v.paused |= paused;
            let vol = if sound_on {
                if (*d).sound_level < 0 {
                    0.0f32
                } else if (*d).sound_level > 7 {
                    1.0f32
                } else {
                    (*d).sound_level as f32 / 7.0f32
                }
            } else {
                0.0f32
            };
            v.gain *= vol;
        }
        for ch in 1..DG_SPRITES {
            if !dg_linked_movie(d, ch).is_null() {
                let m = dg_member(d, (*d).sprites[ch as usize].value.member);
                let child = dg_linked_begin(d, ch);
                let ok = !child.is_null()
                    && dg_flash_audio_collect(
                        child,
                        out,
                        count,
                        sound_on && !m.is_null() && ((*m).linked_flags & 8) != 0,
                        paused || (*d).sprites[ch as usize].film_paused || (*child).linked_paused,
                    );
                dg_linked_end(d);
                if !ok {
                    return false;
                }
            }
        }
        true
    }
}

unsafe fn update_flash_audio(st: *mut WebState) {
    unsafe {
        let mut requests: [dg_flash_audio_t; WEB_FLASH_VOICES] = zeroed();
        let mut count = 0usize;
        if !dg_flash_audio_collect((*st).director, &mut requests, &mut count, true, false) {
            return;
        }
        let flash_fn = (*st).host.flash_sound;
        if count != 0 && flash_fn.is_none() {
            lv_fail(
                (*(*st).director).values,
                c"host Flash event audio service unavailable".as_ptr(),
            );
            return;
        }
        let Some(flash_fn) = flash_fn else {
            return;
        };
        let ctx = (*st).host.ctx;
        for i in 0..WEB_FLASH_VOICES {
            let id = (*st).flash_voices[i];
            if id != 0 {
                let found = requests[..count].iter().any(|r| r.id == id);
                if !found {
                    (*st).flash_voices[i] = 0;
                    flash_fn(ctx, id, ptr::null());
                }
            }
        }
        for n in 0..count {
            let req = &requests[n];
            let slot = (*st).flash_voices.iter().position(|&id| id == req.id);
            if slot.is_none() {
                if let Some(empty) = (*st).flash_voices.iter().position(|&id| id == 0) {
                    (*st).flash_voices[empty] = req.id;
                }
            }
            flash_fn(ctx, req.id, req);
        }
    }
}

// ---- Lifecycle (runtime/session/lifecycle.inc) ----

unsafe fn release_runtime(st: *mut WebState) {
    unsafe {
        dg_user_reset();
        if !(*st).booted {
            return;
        }
        let dir = (*st).director;
        dg_stop_sounds(dir);
        if dg_p_d5(&(*dir).profile) || dg_p_d10(&(*dir).profile) {
            close_videos(st);
            if dg_p_d10(&(*dir).profile) {
                close_flash_audio(st);
            }
        }
        wc_release((*st).compositor);
        if dg_p_d10(&(*dir).profile) {
            dg_linked_dispose(dir);
            dg_films_dispose(dir);
        }
        dg_images_dispose(dir);
        if dg_p_d5(&(*dir).profile) {
            c_free((*dir).suspended_stage as *mut u8);
            (*dir).suspended_stage = ptr::null_mut();
        }
        (*st).booted = false;
    }
}

// ---- Step / Media sync / Probe sampling ----

unsafe fn probe_sample(st: *mut WebState) {
    unsafe {
        if !(*st).probe_trace {
            return;
        }
        if (*st).probe_frames.len() >= PROBE_FRAME_LIMIT {
            lv_fail((*st).values, c"probe frame trace limit exceeded".as_ptr());
            return;
        }
        if (*st).probe_frames.len() == (*st).probe_frames.capacity() {
            let cur = (*st).probe_frames.capacity();
            let target = if cur != 0 {
                (cur * 2).min(PROBE_FRAME_LIMIT)
            } else {
                64
            };
            let add = target.saturating_sub((*st).probe_frames.len());
            if (*st).probe_frames.try_reserve_exact(add).is_err() {
                lv_fail((*st).values, c"probe frame trace allocation failed".as_ptr());
                return;
            }
        }
        let mut hash: u64 = 14695981039346656037;
        let count = (stage_width_inner(st) as usize) * (stage_height_inner(st) as usize);
        let pixels = (*(*st).compositor).pixels.as_ptr();
        for i in 0..count {
            hash ^= u64::from(*pixels.add(i));
            hash = hash.wrapping_mul(1099511628211);
        }
        (*st).probe_frames.push(hash);
    }
}

unsafe fn step(st: *mut WebState, x: c_int, y: c_int, buttons: u32) -> bool {
    unsafe {
        let sample = input_sample_t {
            connected: true,
            buttons: buttons as u16,
            stick_x: 0,
            stick_y: 0,
            pointer_absolute: false,
            pointer_x: 0,
            pointer_y: 0,
        };
        crate::diagnostics::tick((*(*st).director).ticks);
        crate::diagnostics::event(|| format!("input {x} {y} {buttons}"));
        if game_print_input(&sample) {
            return true;
        }
        let dir = (*st).director;
        if dg_transition_ready(dir) {
            let movie_buf = (*dir).next_movie;
            let movie_bytes = cstr_bytes(movie_buf.as_ptr());
            let frame = (*dir).next_movie_frame;
            let mut path_buf = [0 as c_char; 96];
            let target = if dg_p_d10(&(*dir).profile) {
                let pbytes = cstr_bytes((*dir).next_movie_path.as_ptr());
                write_c_buf(&mut path_buf, pbytes);
                let t = find_path(st, pbytes, movie_bytes);
                (*dir).next_movie_path[0] = 0;
                t
            } else {
                find_movie_bytes(st, movie_bytes)
            };
            if target.is_null() {
                if let Some(trace_fn) = (*dir).platform.trace {
                    let mut report = [0u8; 200];
                    let pbytes = cstr_bytes(path_buf.as_ptr());
                    let mut n = 0usize;
                    let append = |buf: &mut [u8; 200], n: &mut usize, s: &[u8]| {
                        let avail = (buf.len() - 1).saturating_sub(*n);
                        let take = s.len().min(avail);
                        buf[*n..*n + take].copy_from_slice(&s[..take]);
                        *n += take;
                    };
                    append(&mut report, &mut n, b"MOVIE_MISSING ");
                    append(&mut report, &mut n, pbytes);
                    append(&mut report, &mut n, b" ");
                    append(&mut report, &mut n, movie_bytes);
                    report[n] = 0;
                    trace_fn((*dir).context, report.as_ptr() as *const c_char);
                }
            }
            if !enter(st, target, if frame != 0 { frame } else { 1 }) {
                return false;
            }
        }
        let right_mouse_movie = active_profile()
            .right_mouse_movie
            .map(cstr_ptr)
            .unwrap_or(ptr::null());
        if !dg_session_input(dir, &sample, right_mouse_movie) {
            return true;
        }
        let ok = dg_tick(dir, x, y, (buttons & INPUT_A) != 0, DG_SERVICE_BUDGET);
        dg_update_stage(dir);
        let vals = (*st).values;
        for i in 0..(*dir).field_count as usize {
            let _ = lv_cstr(vals, (*vals).roots[DG_FIELD_TEXT_ROOT as usize + i]);
        }
        crate::diagnostics::coverage(|| {
            format!("span/{}/{}", crate::diagnostics::name(d64_movie()), d64_frame() / 16)
        });
        crate::diagnostics::event(|| {
            format!(
                "state {} {} {} {} {}",
                d64_ticks(),
                crate::diagnostics::name(d64_movie()),
                d64_frame(),
                (*dir).visual_revision,
                d64_save_generation()
            )
        });
        ok && !(*vals).failed
    }
}

unsafe fn serve_gain(st: *mut WebState) {
    unsafe {
        let Some(gain_fn) = (*st).host.gain else {
            return;
        };
        let dir = (*st).director;
        let volume = if (*dir).sound_level <= 0 {
            0.0f32
        } else if (*dir).sound_level >= 7 {
            1.0f32
        } else {
            (*dir).sound_level as f32 / 7.0f32
        };
        let modern = dg_p_modern(&(*dir).profile);
        let ctx = (*st).host.ctx;
        for ch in 0..DG_SOUND_CHANNELS as usize {
            let mut gain = volume;
            if modern {
                gain *= f32::from((*dir).channel_volume[ch]) / 255.0f32;
            }
            if gain != (*st).served_gain[ch] {
                (*st).served_gain[ch] = gain;
                gain_fn(ctx, ch as c_uint, gain);
            }
        }
    }
}

unsafe fn sync_host_media(st: *mut WebState) {
    unsafe {
        serve_gain(st);
        let prof = &(*(*st).director).profile;
        if dg_p_d5(prof) || dg_p_d10(prof) {
            update_videos(st);
            if dg_p_d10(&(*(*st).director).profile) {
                update_flash_audio(st);
            }
        }
    }
}

// ---- Text & Key fields ----

unsafe fn text_field_at(st: *mut WebState, d: *mut dg_runtime_t, x: c_int, y: c_int) -> u32 {
    unsafe {
        if (*d).text_pending {
            return 0;
        }
        let sprite = dg_mouse_hit(d, x, y);
        if sprite == 0 || sprite >= DG_SPRITES || !dg_text_editable(d, sprite) {
            return 0;
        }
        let m = dg_member(d, (*d).sprites[sprite as usize].value.member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return 0;
        }
        let vals = (*st).values;
        let text = lv_get(
            vals,
            ptr::null_mut(),
            c"text".as_ptr(),
            lv_make(LV_MEMBER, (*m).id as i32),
        );
        if cstr_bytes(lv_cstr(vals, text)).len() > 20 {
            return 0;
        }
        let mut r = [0 as c_int; 4];
        dg_bounds(d, sprite, &mut r[0], &mut r[1], &mut r[2], &mut r[3]);
        (*st).text_field_rect = r;
        sprite
    }
}

unsafe fn game_key_field(d: *mut dg_runtime_t, sprite: u32) -> bool {
    unsafe {
        match active_profile().key_field {
            KeyFieldProfile::None => false,
            KeyFieldProfile::Sprite {
                movie,
                sprite: target,
                global,
                value,
            } => dg_session_key_field_global(
                d,
                sprite,
                cstr_ptr(movie),
                target,
                cstr_ptr(global),
                cstr_ptr(value),
            ),
            KeyFieldProfile::Member {
                movie,
                member,
                frames,
            } => {
                if (*d).movie.is_null()
                    || !cstr_eq_ci((*(*(*d).movie).code).name, strip_nul(movie))
                {
                    return false;
                }
                let mut inside = false;
                let mut i = 0usize;
                while i + 1 < frames.len() {
                    if (*d).frame >= frames[i] && (*d).frame <= frames[i + 1] {
                        inside = true;
                    }
                    i += 2;
                }
                let m = if inside {
                    dg_member(d, (*d).sprites[sprite as usize].value.member)
                } else {
                    ptr::null()
                };
                !m.is_null() && !(*m).name.is_null() && cstr_eq_ci((*m).name, strip_nul(member))
            }
        }
    }
}

// ---- Probe state & point (runtime/session/probe_state.inc + raw_state) ----

unsafe fn raw_state(st: *mut WebState) {
    unsafe {
        let dir = (*st).director;
        let vals = (*st).values;
        let comp = (*st).compositor;

        let cursor = dg_cursor_current(dir);
        let mut bitmap: dg_cursor_bitmap_t = zeroed();
        if cursor.image != 0 {
            let mut m = dg_member(dir, cursor.image);
            let mut mask = dg_member(dir, cursor.mask);
            if !(*dir).suspended_stage.is_null() {
                let ss = (*dir).suspended_stage as *mut dg_runtime_t;
                if m.is_null() {
                    m = dg_member(ss, cursor.image);
                }
                if mask.is_null() {
                    mask = dg_member(ss, cursor.mask);
                }
            }
            let _ = wc_cursor_bitmap(comp, vals, m, mask, &mut bitmap);
        } else {
            let _ = dg_cursor_builtin(&mut bitmap, cursor.resource);
        }
        let mut hot_x = u32::from(bitmap.hot_x);
        let mut hot_y = u32::from(bitmap.hot_y);
        let mut cursor_hash = dg_cursor_bitmap_hash(&bitmap);
        if cursor.image == 0
            && cursor.resource >= 0
            && cursor.resource < 32
            && ((*dir).profile.source_cursor_mask & (1u32 << (cursor.resource as u32))) != 0
        {
            let source = wc_source_cursor(comp, vals, cursor.resource as u32);
            if !source.is_null() {
                hot_x = (*source).hot_x;
                hot_y = (*source).hot_y;
                cursor_hash = wc_resource_cursor_hash(&*source);
            }
        }

        let out = &mut (*st).output;
        out.push_bytes(b"{\"movie\":");
        let movie_name = if !(*dir).movie.is_null() {
            (*(*(*dir).movie).code).name
        } else {
            c"".as_ptr()
        };
        quoted_cstr(out, movie_name);
        let _ = write!(
            out,
            ",\"cursor\":{{\"resource\":{},\"image\":{},\"mask\":{},\"hotspot\":[{},{}],\"hash\":{}}}",
            cursor.resource, cursor.image, cursor.mask, hot_x, hot_y, cursor_hash
        );
        let _ = write!(
            out,
            ",\"print_id\":{},\"print_paused\":{},\"notice\":",
            game_print_id(),
            if game_print_paused() { "true" } else { "false" }
        );
        quoted_cstr(out, (*dir).notice.as_ptr());
        let _ = write!(
            out,
            ",\"frame\":{},\"tick\":{},\"depth\":{},\"quit\":{},\"text_pending\":{},\"sounds\":{},\"error\":",
            (*dir).frame,
            (*dir).ticks,
            (*vals).depth,
            if (*dir).quit { "true" } else { "false" },
            if (*dir).text_pending { "true" } else { "false" },
            (*st).sound_count
        );
        quoted_cstr(
            out,
            if (*vals).failed {
                (*vals).error.as_ptr()
            } else {
                c"".as_ptr()
            },
        );
        let _ = write!(
            out,
            ",\"frame_script\":{},\"event_sprite\":{},\"script_errors\":{},\"last_script_error\":",
            (*dir).score[0].script,
            (*dir).current_event_sprite,
            (*vals).script_error_count
        );
        quoted_cstr(out, (*vals).last_script_error.as_ptr());
        out.push_bytes(b",\"handler\":");
        let depth = (*vals).depth as usize;
        let top_handler = if depth != 0 {
            (*(*vals).frames[depth - 1].handler).name
        } else {
            c"".as_ptr()
        };
        quoted_cstr(out, top_handler);
        let top_line = if depth != 0 {
            (*vals).frames[depth - 1].line
        } else {
            0
        };
        let _ = write!(out, ",\"line\":{top_line},\"stack\":[");
        for i in 0..depth {
            if i != 0 {
                out.push_byte(b',');
            }
            let fr = (*vals).frames[i];
            out.push_bytes(b"{\"handler\":");
            quoted_cstr(out, (*fr.handler).name);
            let _ = write!(out, ",\"line\":{},\"self\":", fr.line);
            let mut self_text = [0 as c_char; 64];
            if lv_format(vals, fr.self_, self_text.as_mut_ptr(), self_text.len()) {
                quoted_cstr(out, self_text.as_ptr());
            } else {
                quoted_cstr(out, c"?".as_ptr());
            }
            out.push_bytes(b",\"locals\":[");
            let local_count = (*fr.handler).locals as usize;
            for j in 0..local_count {
                if j != 0 {
                    out.push_byte(b',');
                }
                let local = *fr.locals.add(j);
                if lv_type(local) == LV_NUMBER {
                    emit_g10(out, lv_numeric(local));
                } else {
                    out.push_bytes(b"null");
                }
            }
            out.push_bytes(b"]}");
        }
        let mut handles: u32 = 0;
        for i in 0..LV_OBJECTS as usize {
            if (*vals).objects[i].type_ != 0 {
                handles += 1;
            }
        }
        let _ = write!(
            out,
            "],\"heap_bytes\":{},\"heap_high_water\":{},\"object_handles\":{}",
            (*vals).heap_used,
            (*vals).heap_high_water,
            handles
        );
        out.push_bytes(b",\"channel_volumes\":[");
        for i in 0..DG_SOUND_CHANNELS as usize {
            if i != 0 {
                out.push_byte(b',');
            }
            let _ = write!(out, "{}", (*dir).channel_volume[i]);
        }
        out.push_bytes(b"],\"channel_sounds\":[");
        for i in 0..DG_SOUND_CHANNELS as usize {
            if i != 0 {
                out.push_byte(b',');
            }
            let _ = write!(out, "{}", (*dir).sounds[i]);
        }
        out.push_bytes(b"],\"stream_duration_ms\":[");
        for (i, ms) in (*st).stream_duration_ms.iter().enumerate() {
            if i != 0 {
                out.push_byte(b',');
            }
            let _ = write!(out, "{ms}");
        }
        out.push_bytes(b"],\"channel_busy\":[");
        for i in 0..DG_SOUND_CHANNELS {
            if i != 0 {
                out.push_byte(b',');
            }
            // Note: sound_busy does not touch output, safe to call.
            let busy = sound_busy(ptr::null_mut(), i);
            let out = &mut (*st).output;
            out.push_bytes(if busy { b"true" } else { b"false" });
        }
        let out = &mut (*st).output;
        let _ = write!(out, "],\"tempo\":{}", (*dir).clock_tempo);

        if dg_p_d10(&(*dir).profile) {
            out.push_bytes(b",\"window\":");
            let win_name = if !(*dir).window_movie.is_null() {
                (*(*(*dir).window_movie).code).name
            } else {
                (*dir).window_movie_name.as_ptr()
            };
            quoted_cstr(out, win_name);
            let (wf, wt) = if !(*dir).window_runtime.is_null() {
                ((*(*dir).window_runtime).frame, (*(*dir).window_runtime).ticks)
            } else {
                (0, 0)
            };
            let _ = write!(
                out,
                ",\"window_visible\":{},\"window_frame\":{},\"window_tick\":{},\"window_fields\":[",
                if (*dir).window_visible { "true" } else { "false" },
                wf,
                wt
            );
            let mut window_mouse_line: c_int = -1;
            let mut window_mouse_hit: c_uint = 0;
            let window = dg_window_begin(dir);
            if !window.is_null() {
                for i in 0..(*window).field_count as usize {
                    let member_id = (*window).field_members[i];
                    let text_val = lv_get(
                        vals,
                        ptr::null_mut(),
                        c"text".as_ptr(),
                        lv_make(LV_MEMBER, member_id as i32),
                    );
                    let text_ptr = lv_cstr(vals, text_val);
                    let out = &mut (*st).output;
                    if i != 0 {
                        out.push_byte(b',');
                    }
                    let _ = write!(out, "{{\"member\":{member_id},\"text\":");
                    quoted_cstr(out, text_ptr);
                    out.push_byte(b'}');
                }
                (*st).output.push_bytes(b"],\"window_editable\":[");
                let mut first = true;
                for i in 1..DG_SPRITES {
                    let sp = &(*window).sprites[i as usize];
                    if sp.value.type_ == 0 || !sp.visible || !dg_text_editable(window, i) {
                        continue;
                    }
                    let (mut l, mut t, mut r, mut b) = (0, 0, 0, 0);
                    dg_bounds(window, i, &mut l, &mut t, &mut r, &mut b);
                    let out = &mut (*st).output;
                    if !first {
                        out.push_byte(b',');
                    }
                    first = false;
                    let _ = write!(
                        out,
                        "{{\"id\":{},\"bounds\":[{},{},{},{}]}}",
                        DG_WINDOW_SPRITE | i,
                        l + (*dir).window_rect[0],
                        t + (*dir).window_rect[1],
                        r + (*dir).window_rect[0],
                        b + (*dir).window_rect[1]
                    );
                }
                window_mouse_line = lv_integer(
                    vals,
                    lv_get(vals, ptr::null_mut(), c"mouseline".as_ptr(), 0),
                );
                window_mouse_hit = dg_mouse_hit(window, (*window).mouse_x, (*window).mouse_y);
                dg_window_end(dir);
            } else {
                (*st).output.push_bytes(b"],\"window_editable\":[");
            }
            let mut window_sprites: u32 = 0;
            if !(*dir).window_runtime.is_null() {
                let wr = (*dir).window_runtime;
                for i in 1..DG_SPRITES as usize {
                    if (*wr).sprites[i].value.type_ != 0 && (*wr).sprites[i].visible {
                        window_sprites += 1;
                    }
                }
            }
            let _ = write!(
                (*st).output,
                "],\"window_sprites\":{window_sprites},\"window_mouse_line\":{window_mouse_line},\"window_mouse_hit\":{window_mouse_hit},\"flash\":["
            );
            let mut flash_comma = false;
            for i in 0..(*dir).flash_object_count as usize {
                let bag = (*vals).roots[DG_FLASH_ROOT as usize + i];
                if lv_type(bag) != LV_PROPLIST {
                    continue;
                }
                let channel = (*dir).flash_objects[i].sprite;
                let m = dg_member(dir, (*dir).sprites[channel as usize].value.member);
                let field = dg_flash_field_find(m, (*dir).flash_objects[i].name.as_ptr());
                let visible = lv_get(vals, ptr::null_mut(), c"_visible".as_ptr(), bag);
                let ftext = lv_get(vals, ptr::null_mut(), c"text".as_ptr(), bag);
                let height = lv_get(vals, ptr::null_mut(), c"textheight".as_ptr(), bag);
                let vis_bool = lv_truth(vals, visible);
                let ftext_ptr = if lv_type(ftext) == LV_STRING {
                    lv_cstr(vals, ftext)
                } else {
                    c"".as_ptr()
                };
                let th = if lv_type(height) == LV_NUMBER {
                    lv_numeric(height) as c_int
                } else {
                    0
                };
                let out = &mut (*st).output;
                if flash_comma {
                    out.push_byte(b',');
                }
                flash_comma = true;
                let _ = write!(out, "{{\"sprite\":{channel},\"name\":");
                quoted_cstr(out, (*dir).flash_objects[i].name.as_ptr());
                let _ = write!(
                    out,
                    ",\"field\":{},\"visible\":{},\"text\":",
                    if !field.is_null() { "true" } else { "false" },
                    if vis_bool { "true" } else { "false" }
                );
                quoted_cstr(out, ftext_ptr);
                let _ = write!(out, ",\"textheight\":{th}}}");
            }
            (*st).output.push_byte(b']');
        }

        (*st).output.push_bytes(b",\"globals\":{");
        let mut comma = false;
        let text_ptr = (*st).scratch_text.as_mut_ptr() as *mut c_char;
        let text_cap = (*st).scratch_text.len();
        for i in 0..(*vals).global_count as usize {
            if lv_type((*vals).globals[i]) != 0 {
                if !lv_format(vals, (*vals).globals[i], text_ptr, text_cap) {
                    break;
                }
                let out = &mut (*st).output;
                if comma {
                    out.push_byte(b',');
                }
                comma = true;
                quoted_cstr(out, *(*st).global_names.add(i));
                out.push_byte(b':');
                quoted_cstr(out, text_ptr);
            }
        }
        (*st).output.push_bytes(b"},\"objects\":{");
        comma = false;
        for i in 0..(*vals).global_count as usize {
            if lv_type((*vals).globals[i]) == LV_INSTANCE {
                let instance = (*vals).globals[i];
                let count = (*vals).objects[lv_id(instance) as usize].count;
                let out = &mut (*st).output;
                if comma {
                    out.push_byte(b',');
                }
                comma = true;
                quoted_cstr(out, *(*st).global_names.add(i));
                out.push_bytes(b":{");
                let mut j = 1u32;
                while j < count {
                    let key = lv_at(vals, instance, j);
                    let value = lv_at(vals, instance, j + 1);
                    if !lv_format(vals, value, text_ptr, text_cap) {
                        break;
                    }
                    let key_ptr = lv_cstr(vals, key);
                    let out = &mut (*st).output;
                    if j > 1 {
                        out.push_byte(b',');
                    }
                    quoted_key_cstr(out, key_ptr);
                    out.push_byte(b':');
                    quoted_cstr(out, text_ptr);
                    j += 2;
                }
                (*st).output.push_byte(b'}');
            }
        }

        (*st).output.push_bytes(b"},\"sprites\":[");
        comma = false;
        for i in 1..DG_SPRITES {
            let s = &(*dir).sprites[i as usize];
            if s.value.type_ == 0 || !s.visible {
                continue;
            }
            let (mut l, mut t, mut r, mut b) = (0, 0, 0, 0);
            dg_bounds(dir, i, &mut l, &mut t, &mut r, &mut b);
            if (*dir).native_dialog {
                l += 112;
                t += 100;
                r += 112;
                b += 100;
            }
            let opacity = dg_sprite_opacity(dir, s);
            let out = &mut (*st).output;
            if comma {
                out.push_byte(b',');
            }
            comma = true;
            let _ = write!(
                out,
                "{{\"id\":{},\"member\":{},\"script\":{},\"bounds\":[{},{},{},{}],\"blend\":{},\"loc\":[{},{}],\"moveable\":{},\"visible\":true,\"behaviors\":[",
                i,
                s.value.member,
                s.value.script,
                l,
                t,
                r,
                b,
                opacity,
                s.value.x,
                s.value.y,
                s.moveable
            );
            for j in 0..usize::from(s.value.behavior_count) {
                if j != 0 {
                    out.push_byte(b',');
                }
                let _ = write!(out, "{}", (*s.value.behaviors.add(j)).script);
            }
            out.push_byte(b']');
            if s.cursor.image == 0 {
                let _ = write!(out, ",\"cursor_resource\":{}", s.cursor.resource);
            }
            let m = dg_member(dir, s.value.member);
            if dg_is_video(m) {
                let _ = write!(
                    (*st).output,
                    ",\"video_time\":{:.3},\"video_rate\":{:.3},\"video_volume\":{}",
                    s.video_time, s.video_rate, s.video_volume
                );
            }
            if !m.is_null() && (*m).source_xtra == 1 {
                let ff = lv_integer(
                    vals,
                    lv_get(
                        vals,
                        ptr::null_mut(),
                        c"frame".as_ptr(),
                        lv_make(LV_SPRITE, i as i32),
                    ),
                );
                let _ = write!((*st).output, ",\"flash_frame\":{ff}");
            }
            if !m.is_null() && ((*m).type_ == 3 || (*m).type_ == 7) {
                let editable = dg_text_editable(dir, i);
                let mtext = lv_cstr(
                    vals,
                    lv_get(
                        vals,
                        ptr::null_mut(),
                        c"text".as_ptr(),
                        lv_make(LV_MEMBER, (*m).id as i32),
                    ),
                );
                let out = &mut (*st).output;
                let _ = write!(
                    out,
                    ",\"editable\":{},\"text\":",
                    if editable { "true" } else { "false" }
                );
                quoted_cstr(out, mtext);
            }
            (*st).output.push_byte(b'}');
        }
        let _ = write!(
            (*st).output,
            "],\"pointer\":{{\"x\":{},\"y\":{}}},\"saves\":{{",
            (*st).pointer.x / (INPUT_ONE as i32),
            (*st).pointer.y / (INPUT_ONE as i32)
        );
        let contents_ptr = (*st).scratch_contents.as_mut_ptr() as *mut c_char;
        let contents_cap = (*st).scratch_contents.len() as c_uint;
        let mut i: c_uint = 0;
        loop {
            let sname = game_save_name(i);
            if sname.is_null() {
                break;
            }
            let mut length: c_uint = 0;
            if !game_read_file(sname, contents_ptr, contents_cap, &mut length) {
                length = 0;
            }
            let len_usize = (length as usize).min((*st).scratch_contents.len() - 1);
            (*st).scratch_contents.as_mut_slice()[len_usize] = 0;
            let bytes_ptr = (*st).scratch_contents.as_ptr();
            let out = &mut (*st).output;
            if i != 0 {
                out.push_byte(b',');
            }
            quoted_cstr(out, sname);
            out.push_byte(b':');
            json_quote_into(out, core::slice::from_raw_parts(bytes_ptr, len_usize));
            i += 1;
        }
        let generation = game_save_generation();
        let _ = write!((*st).output, "}},\"save_generation\":{generation}}}\n");
    }
}

unsafe fn state(st: *mut WebState) {
    unsafe {
        raw_state(st);
        let out = &mut (*st).output;
        out.trim_end_ascii_space();
        if !out.pop_if(b'}') {
            return;
        }
        let prof = &(*(*st).director).profile;
        let sw = if prof.stage_width != 0 {
            u32::from(prof.stage_width)
        } else {
            640
        };
        let sh = if prof.stage_height != 0 {
            u32::from(prof.stage_height)
        } else {
            480
        };
        let _ = write!(
            out,
            ",\"stage\":[{sw},{sh}],\"capabilities\":{{\"keyboard\":{},\"text\":{}}}}}\n",
            if dg_p_cap_keyboard(prof) {
                "true"
            } else {
                "false"
            },
            if dg_p_extended(prof) { "true" } else { "false" }
        );
    }
}

unsafe fn point(st: *mut WebState, sprite: u32) {
    unsafe {
        let dir = (*st).director;
        let sw = if (*dir).profile.stage_width != 0 {
            c_int::from((*dir).profile.stage_width)
        } else {
            640
        };
        let sh = if (*dir).profile.stage_height != 0 {
            c_int::from((*dir).profile.stage_height)
        } else {
            480
        };
        let (mut l, mut t, mut r, mut b) = (0, 0, 0, 0);
        dg_bounds(dir, sprite, &mut l, &mut t, &mut r, &mut b);
        let cx = (l + r) / 2;
        let cy = (t + b) / 2;
        if cx >= 8 && cx <= sw - 10 && cy >= 8 && cy <= sh - 10 && dg_mouse_hit(dir, cx, cy) == sprite
        {
            let _ = write!((*st).output, "{{\"point\":[{cx},{cy}],\"error\":\"\"}}\n");
            return;
        }
        let mut spacing = 8;
        while spacing >= 1 {
            let mut yy = t;
            while yy < b {
                let mut xx = l;
                while xx < r {
                    if xx >= 8
                        && xx <= sw - 10
                        && yy >= 8
                        && yy <= sh - 10
                        && dg_mouse_hit(dir, xx, yy) == sprite
                    {
                        let _ = write!((*st).output, "{{\"point\":[{xx},{yy}],\"error\":\"\"}}\n");
                        return;
                    }
                    xx += spacing;
                }
                yy += spacing;
            }
            spacing /= 8;
        }
        (*st).output.push_bytes(b"{\"point\":null,\"error\":\"\"}\n");
    }
}

// ---- Command scanning helpers (matching C sscanf semantics) ----

fn skip_ws<'a>(mut s: &'a [u8]) -> &'a [u8] {
    while let Some(&b) = s.first() {
        if is_c_space(b) {
            s = &s[1..];
        } else {
            break;
        }
    }
    s
}

fn scan_u32(s: &[u8]) -> Option<(u32, &[u8])> {
    let s = skip_ws(s);
    let (neg, rest) = match s.first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    let mut idx = 0usize;
    let mut val: u64 = 0;
    while idx < rest.len() && rest[idx].is_ascii_digit() {
        val = val
            .wrapping_mul(10)
            .wrapping_add(u64::from(rest[idx] - b'0'));
        idx += 1;
    }
    if idx == 0 {
        return None;
    }
    let u = if neg {
        (0u32).wrapping_sub(val as u32)
    } else {
        val as u32
    };
    Some((u, &rest[idx..]))
}

fn scan_i32(s: &[u8]) -> Option<(i32, &[u8])> {
    let s = skip_ws(s);
    let (neg, rest) = match s.first() {
        Some(b'+') => (false, &s[1..]),
        Some(b'-') => (true, &s[1..]),
        _ => (false, s),
    };
    let mut idx = 0usize;
    let mut val: u64 = 0;
    while idx < rest.len() && rest[idx].is_ascii_digit() {
        val = val
            .wrapping_mul(10)
            .wrapping_add(u64::from(rest[idx] - b'0'));
        idx += 1;
    }
    if idx == 0 {
        return None;
    }
    let v = if neg {
        (0i64).wrapping_sub(val as i64) as i32
    } else {
        val as i32
    };
    Some((v, &rest[idx..]))
}

fn parse_pad_cmd(cmd: &[u8]) -> Option<(u32, i32, i32, u32)> {
    let rest = cmd.strip_prefix(b"pad")?;
    let (ticks, rest) = scan_u32(rest)?;
    let (x, rest) = scan_i32(rest)?;
    let (y, rest) = scan_i32(rest)?;
    let (buttons, rest) = scan_u32(rest)?;
    if !rest.is_empty() {
        return None;
    }
    Some((ticks, x, y, buttons))
}

fn parse_point_cmd(cmd: &[u8]) -> Option<u32> {
    let rest = cmd.strip_prefix(b"point")?;
    let (sprite, _) = scan_u32(rest)?;
    Some(sprite)
}

fn parse_step_cmd(cmd: &[u8]) -> Option<(u32, i32, i32, i32)> {
    let rest = cmd.strip_prefix(b"step")?;
    let (ticks, rest) = scan_u32(rest)?;
    let (x, rest) = scan_i32(rest)?;
    let (y, rest) = scan_i32(rest)?;
    let (down, _) = scan_i32(rest)?;
    Some((ticks, x, y, down))
}

fn parse_key_cmd(cmd: &[u8]) -> Option<(u32, i32, i32)> {
    let rest = cmd.strip_prefix(b"key")?;
    let (code, rest) = scan_u32(rest)?;
    let (ch, rest) = scan_i32(rest)?;
    let (down, _) = scan_i32(rest)?;
    Some((code, ch, down))
}

fn parse_text_cmd(cmd: &[u8]) -> Option<(u32, [u8; 64])> {
    let rest = cmd.strip_prefix(b"text")?;
    let (sprite, rest) = scan_u32(rest)?;
    let rest = skip_ws(rest);
    let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
    let n = end.min(63);
    if n == 0 {
        return None;
    }
    let mut buf = [0u8; 64];
    buf[..n].copy_from_slice(&rest[..n]);
    buf[n] = 0;
    Some((sprite, buf))
}

// ============================================================================
// Exported C ABI functions
// ============================================================================

#[unsafe(no_mangle)]
pub unsafe extern "C" fn web_runtime_host(h: web_host_t) {
    unsafe {
        (*state_ptr()).host = h;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_probe_render(enabled: c_int) {
    unsafe {
        (*state_ptr()).probe_render = enabled != 0;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_probe_trace(enabled: c_int) {
    unsafe {
        let st = state_ptr();
        (*st).probe_trace = enabled != 0;
        if enabled == 0 {
            (*st).probe_frames = Vec::new();
        } else {
            (*st).probe_frames.clear();
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_probe_trace_data() -> *const u64 {
    unsafe {
        let st = state_ptr();
        if (*st).probe_frames.is_empty() {
            ptr::null()
        } else {
            (*st).probe_frames.as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_probe_trace_count() -> c_uint {
    unsafe { (*state_ptr()).probe_frames.len() as c_uint }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_render_cache(enabled: c_int) {
    unsafe {
        wc_cache_enabled((*state_ptr()).compositor, enabled != 0);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_render_clip(enabled: c_int) {
    unsafe {
        let comp = (*state_ptr()).compositor;
        let disabled = enabled == 0;
        if (*comp).film_clip_disabled != disabled {
            (*comp).film_clip_disabled = disabled;
            (*comp).drawn = false;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_render_work_reset() {
    unsafe {
        ptr::write_bytes(&mut (*(*state_ptr()).compositor).work, 0, 1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_render_budget(bytes: c_uint) -> c_int {
    if !(1024 * 1024..=512 * 1024 * 1024).contains(&bytes) {
        return 0;
    }
    unsafe {
        (*(*state_ptr()).compositor).image_budget = bytes as usize;
    }
    1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_flash() -> *mut u8 {
    unsafe {
        let st = state_ptr();
        ensure_flash_len(st);
        (*st).flash.as_mut_ptr()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_flash_bytes() -> c_uint {
    unsafe {
        let st = state_ptr();
        ensure_flash_len(st);
        (*st).flash.len() as c_uint
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_flash_import(data: *const u8, length: c_uint) -> c_int {
    unsafe {
        let st = state_ptr();
        ensure_flash_len(st);
        let ptr = (*st).flash.as_mut_ptr();
        let len = (*st).flash.len();
        c_int::from(game_save_import(ptr, len, data, length as usize))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_load_package(data: *const u8, length: usize) -> c_int {
    unsafe {
        let st = state_ptr();
        if (*st).booted {
            return 0;
        }
        dg_package_free(&mut (*st).package);
        (*st).dg_registry = ptr::null();
        (*st).dg_registry_count = 0;
        (*st).global_names = ptr::null();
        (*st).global_count = 0;
        let abi = active_profile().abi;
        if !dg_package_load(
            &mut (*st).package,
            data,
            length,
            abi.as_ptr(),
            (*st).package_error.as_mut_ptr(),
            (*st).package_error.len(),
        ) {
            return 0;
        }
        (*st).dg_registry = (*st).package.registry;
        (*st).dg_registry_count = (*st).package.movie_count;
        (*st).global_names = (*st).package.globals;
        (*st).global_count = (*st).package.global_count;
        lv_use_symbols((*st).package.symbols);
        1
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_package_error() -> *const c_char {
    unsafe { (*state_ptr()).package_error.as_ptr() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_shutdown() {
    unsafe {
        let st = state_ptr();
        release_runtime(st);
        ptr::write_bytes((*st).director, 0, 1);
        ptr::write_bytes((*st).values, 0, 1);
        dg_package_free(&mut (*st).package);
        (*st).dg_registry = ptr::null();
        (*st).dg_registry_count = 0;
        (*st).global_count = 0;
        (*st).global_names = ptr::null();
        lv_use_symbols(zeroed::<lb_symbol_table_t>());
        (*st).package_error[0] = 0;
        (*st).host = zeroed::<web_host_t>();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_boot(random_seed: c_uint) -> c_int {
    unsafe {
        let st = state_ptr();
        ensure_flash_len(st);
        if (*st).dg_registry_count == 0 {
            lv_fail((*st).values, c"no game package loaded".as_ptr());
            return -1;
        }
        crate::diagnostics::boot(random_seed, &(*st).flash);
        release_runtime(st);
        (*st).booted = true;
        (*st).seed = random_seed;
        (*st).busy_until = [0; DG_SOUND_CHANNELS as usize];
        (*st).sound_paused = [false; DG_SOUND_CHANNELS as usize];
        (*st).sound_loops = [SoundLoop::default(); DG_SOUND_CHANNELS as usize];
        (*st).sound_started = [0; DG_SOUND_CHANNELS as usize];
        (*st).served_gain = [-1.0; DG_SOUND_CHANNELS as usize];

        let gp = active_profile();
        let defaults = profile_default_from_active();
        let mut profile = if (*st).package.profile.version != 0 {
            (*st).package.profile
        } else {
            defaults
        };
        profile.stage_width = defaults.stage_width;
        profile.stage_height = defaults.stage_height;
        profile.source_cursor_mask = defaults.source_cursor_mask;
        profile.color_depth = defaults.color_depth;
        profile.stream_paths = defaults.stream_paths;
        profile.save_slot_bytes = defaults.save_slot_bytes;
        profile.media_root = defaults.media_root;

        let modern = dg_p_modern(&profile);
        let d10 = dg_p_d10(&profile);
        let extended = dg_p_extended(&profile);
        let text_box = dg_p_cap_text_box(&profile);

        let wc_host = wc_host_t {
            read: Some(read_asset),
            view: if (*st).host.asset_view.is_some() {
                Some(view_asset)
            } else {
                None
            },
            text: Some(rasterize),
            layout: Some(layout),
            rich_text: if modern { Some(rich_text) } else { None },
            rich_layout: if modern { Some(rich_layout) } else { None },
            ctx: ptr::null_mut(),
            video_frame: Some(video_frame),
            video_yuv: if (*st).host.video_yuv.is_some() {
                Some(video_yuv)
            } else {
                None
            },
        };
        wc_init_stage(
            (*st).compositor,
            wc_host,
            gp.image_budget,
            u32::from(profile.stage_width),
            u32::from(profile.stage_height),
        );
        if (*st).gpu_backend.begin_scene.is_some() {
            wc_set_gpu((*st).compositor, (*st).gpu_backend);
        }

        let mut platform: dg_platform_t = zeroed();
        platform.nth_file = Some(game_nth_file);
        platform.directory = Some(game_directory);
        platform.long_date = Some(game_long_date);
        platform.file_paths = gp.save_paths;
        platform.read_file = Some(read_file);
        platform.write_file = Some(write_file);
        platform.file_exists = Some(file_exists);
        platform.sound = Some(sound);
        platform.sound_pause = Some(sound_pause);
        platform.sound_busy = Some(sound_busy);
        platform.sound_break_loop = Some(sound_break_loop);
        platform.trace = Some(trace);
        platform.hit = Some(hit);
        if extended {
            platform.sound_position = Some(sound_position);
            platform.stream_duration = Some(stream_duration);
            platform.text_position = Some(text_position);
        }
        platform.read_image = Some(read_image);
        if d10 {
            platform.stream_name = Some(game_stream_name);
            platform.remove_file = Some(remove_file);
            platform.rename_file = Some(rename_file);
            platform.play_file = Some(play_file);
            platform.find_movie = Some(find_movie);
            platform.movie_path = Some(game_movie_path);
            platform.data_folder = Some(game_data_folder);
            platform.read_data = Some(read_data);
            platform.capture_stage = Some(capture_stage);
            platform.member_resident = Some(member_resident);
            platform.flash_field_hit = Some(flash_field_hit);
        }
        if text_box {
            platform.text_char_at = Some(text_char_at);
            platform.text_height = Some(text_height);
        }

        dg_init_profile(
            (*st).director,
            (*st).values,
            profile,
            platform,
            ptr::null_mut(),
            (*st).global_names,
            (*st).global_count,
            random_seed,
        );
        input_init_stage(
            &mut (*st).pointer,
            i32::from(profile.stage_width),
            i32::from(profile.stage_height),
        );
        (*st).pad = zeroed();
        (*st).pad_arrow_owned = [0; 4];
        game_print_init((*st).values);

        let status = game_save_load(save_backend_t {
            read: Some(flash_read),
            write: Some(flash_write),
            context: ptr::null_mut(),
        });
        if status != SAVE_VALID && status != SAVE_BLANK {
            lv_fail(
                (*st).values,
                c"Save data unreadable; existing saves were not changed".as_ptr(),
            );
            return status as c_int;
        }
        let entry = find_movie_bytes(st, strip_nul(gp.entry_movie));
        let _ = enter(st, entry, 1);
        status as c_int
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_step(x: c_int, y: c_int, buttons: c_int) -> c_int {
    unsafe {
        let st = state_ptr();
        if !(*st).booted || (*(*st).values).failed {
            return 1;
        }
        if (*(*st).director).quit {
            return 2;
        }
        if crate::diagnostics::recording() {
            crate::diagnostics::input(format!("{x} {y} {buttons}"), true);
        }
        let _ = step(st, x, y, buttons as u32);
        sync_host_media(st);
        if (*(*st).values).failed {
            1
        } else if (*(*st).director).quit {
            2
        } else {
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_pad(
    connected: c_int,
    buttons: c_uint,
    stick_x: c_int,
    stick_y: c_int,
) {
    unsafe {
        let st = state_ptr();
        (*st).pad = input_sample_t {
            connected: connected != 0,
            buttons: if connected != 0 { buttons as u16 } else { 0 },
            stick_x: stick_x.clamp(-128, 127) as i8,
            stick_y: stick_y.clamp(-128, 127) as i8,
            pointer_absolute: false,
            pointer_x: 0,
            pointer_y: 0,
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_pointer_warp(x: c_int, y: c_int) {
    unsafe {
        let st = state_ptr();
        let max_x = stage_width_inner(st) as i32 - 10;
        let max_y = stage_height_inner(st) as i32 - 10;
        let cx = if x < 8 {
            8
        } else if x > max_x {
            max_x
        } else {
            x
        };
        let cy = if y < 8 {
            8
        } else if y > max_y {
            max_y
        } else {
            y
        };
        (*st).pointer.x = cx.wrapping_mul(INPUT_ONE as i32);
        (*st).pointer.y = cy.wrapping_mul(INPUT_ONE as i32);
        (*st).pointer.held = 0;
        (*st).pointer.pressed = 0;
        (*st).pointer.released = 0;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_pointer_x() -> c_int {
    unsafe { (*state_ptr()).pointer.x / (INPUT_ONE as i32) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_pointer_y() -> c_int {
    unsafe { (*state_ptr()).pointer.y / (INPUT_ONE as i32) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_native_cursor() -> c_int {
    unsafe { wc_native_cursor((*state_ptr()).director) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_step_pad() -> c_int {
    unsafe {
        let st = state_ptr();
        if !(*st).booted || (*(*st).values).failed {
            return 1;
        }
        if (*(*st).director).quit {
            return 2;
        }
        if let Some(pam) = active_profile().pad_arrows_movie {
            dg_session_pad_arrows(
                (*st).director,
                &(*st).pad,
                cstr_ptr(pam),
                (*st).pad_arrow_owned.as_mut_ptr(),
            );
        }
        let pad_copy = (*st).pad;
        input_update(&mut (*st).pointer, &pad_copy);
        let x = (*st).pointer.x / (INPUT_ONE as i32);
        let y = (*st).pointer.y / (INPUT_ONE as i32);
        if (u32::from((*st).pointer.pressed) & INPUT_A) != 0 && d64_text_field(x, y) != 0 {
            return 3;
        }
        d64_step(x, y, c_int::from((*st).pointer.held))
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_text_field(x: c_int, y: c_int) -> c_uint {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        if !dg_p_extended(&(*dir).profile) || !(*st).booted || (*(*st).values).failed {
            return 0;
        }
        if dg_p_d10(&(*dir).profile)
            && (*dir).window_visible
            && !(*dir).window_runtime.is_null()
            && x >= (*dir).window_rect[0]
            && x < (*dir).window_rect[2]
            && y >= (*dir).window_rect[1]
            && y < (*dir).window_rect[3]
        {
            let child = dg_window_begin(dir);
            if child.is_null() {
                return 0;
            }
            let sprite = text_field_at(
                st,
                child,
                x - (*dir).window_rect[0],
                y - (*dir).window_rect[1],
            );
            dg_window_end(dir);
            if sprite != 0 {
                (*st).text_field_rect[0] += (*dir).window_rect[0];
                (*st).text_field_rect[2] += (*dir).window_rect[0];
                (*st).text_field_rect[1] += (*dir).window_rect[1];
                (*st).text_field_rect[3] += (*dir).window_rect[1];
                return DG_WINDOW_SPRITE | sprite;
            }
            return 0;
        }
        text_field_at(st, dir, x, y)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_text_field_rect() -> *const c_int {
    unsafe { (*state_ptr()).text_field_rect.as_ptr() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_key_field(x: c_int, y: c_int, anywhere: c_int) -> c_uint {
    unsafe {
        let st = state_ptr();
        let vals = (*st).values;
        if !(*st).booted || (*vals).failed || (*vals).depth != 0 {
            return 0;
        }
        let dir = (*st).director;
        if !dg_p_cap_keyboard(&(*dir).profile) {
            return 0;
        }
        let first = if anywhere != 0 {
            1
        } else {
            dg_mouse_hit(dir, x, y)
        };
        let last = if anywhere != 0 {
            DG_SPRITES - 1
        } else {
            first
        };
        let mut sprite = first;
        while sprite != 0 && sprite <= last && sprite < DG_SPRITES {
            if game_key_field(dir, sprite) {
                let mut r = [0 as c_int; 4];
                dg_bounds(dir, sprite, &mut r[0], &mut r[1], &mut r[2], &mut r[3]);
                (*st).text_field_rect = r;
                return sprite;
            }
            sprite += 1;
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_text_value(sprite: c_uint) -> *const c_char {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        let vals = (*st).values;
        if !dg_p_extended(&(*dir).profile) && !dg_p_cap_keyboard(&(*dir).profile) {
            return c"".as_ptr();
        }
        if dg_p_d10(&(*dir).profile) && (sprite & DG_WINDOW_SPRITE) != 0 {
            if !(*st).booted || !(*dir).window_visible || (*dir).window_runtime.is_null() {
                return c"".as_ptr();
            }
            let child = dg_window_begin(dir);
            if child.is_null() {
                return c"".as_ptr();
            }
            let channel = sprite & !DG_WINDOW_SPRITE;
            let m = if channel != 0 && channel < DG_SPRITES {
                dg_member(child, (*child).sprites[channel as usize].value.member)
            } else {
                ptr::null()
            };
            let text = if !m.is_null() {
                lv_cstr(
                    vals,
                    lv_get(
                        vals,
                        ptr::null_mut(),
                        c"text".as_ptr(),
                        lv_make(LV_MEMBER, (*m).id as i32),
                    ),
                )
            } else {
                c"".as_ptr()
            };
            dg_window_end(dir);
            return if cstr_eq(text, b" ") {
                c"".as_ptr()
            } else {
                text
            };
        }
        if (*st).booted && sprite != 0 && sprite < DG_SPRITES {
            let m = dg_member(dir, (*dir).sprites[sprite as usize].value.member);
            if !m.is_null() {
                let text = lv_cstr(
                    vals,
                    lv_get(
                        vals,
                        ptr::null_mut(),
                        c"text".as_ptr(),
                        lv_make(LV_MEMBER, (*m).id as i32),
                    ),
                );
                return if cstr_eq(text, b" ") {
                    c"".as_ptr()
                } else {
                    text
                };
            }
        }
        c"".as_ptr()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_edit_text(sprite: c_uint, text: *const c_char) -> c_int {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        let accepted = dg_p_extended(&(*dir).profile)
            && (*st).booted
            && !(*(*st).values).failed
            && dg_edit_text(dir, sprite, text);
        if accepted && crate::diagnostics::recording() {
            let bytes = cstr_bytes(text);
            let mut cmd = format!("edit {sprite} ");
            for b in bytes {
                let _ = write!(cmd, "{b:02x}");
            }
            crate::diagnostics::input(cmd, false);
        }
        c_int::from(accepted)
    }
}

// ---- Keyboard (runtime/session/keyboard.inc) ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_key_capacity() -> c_uint {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        if !dg_p_cap_keyboard(&(*dir).profile) {
            return 32;
        }
        if (*st).booted && !(*(*st).values).failed && (*dir).key_count <= 32 {
            32 - (*dir).key_count
        } else {
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_type_key(character: c_uint, down: c_int) {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        if dg_p_cap_keyboard(&(*dir).profile)
            && (*st).booted
            && !(*(*st).values).failed
            && character <= 255
            && (*dir).key_count < 32
        {
            dg_key(
                dir,
                dg_session_typed_key_code(character),
                character,
                down != 0,
            );
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_key(code: c_uint, character: c_uint, down: c_int) {
    unsafe {
        let st = state_ptr();
        let dir = (*st).director;
        if dg_p_cap_keyboard(&(*dir).profile)
            && (*st).booted
            && !(*(*st).values).failed
            && code < 128
            && character <= 255
            && (*dir).key_count < 32
        {
            if crate::diagnostics::recording() {
                crate::diagnostics::input(format!("key {code} {character} {down}"), false);
            }
            dg_key(dir, code, character, down != 0);
        }
    }
}

// ---- Render / Pixels / GPU / Print / User Files / Diagnostics ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_render(
    x: c_int,
    y: c_int,
    pointer_shown: c_int,
) -> *mut u32 {
    unsafe {
        let st = state_ptr();
        if !(*st).booted || (*(*st).values).failed {
            return ptr::null_mut();
        }
        let externals = match (*st).host.video_revision {
            Some(f) => f((*st).host.ctx),
            None => 0,
        };
        let comp = (*st).compositor;
        let changed = wc_render(comp, (*st).director, x, y, pointer_shown != 0, externals);
        if changed {
            (*comp).pixels.as_mut_ptr()
        } else {
            ptr::null_mut()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_print_request() -> c_uint {
    unsafe {
        if (*state_ptr()).booted {
            game_print_id()
        } else {
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_request_id() -> c_uint {
    unsafe {
        let r = dg_user_request();
        if r.is_null() { 0 } else { (*r).id }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_request_kind() -> c_uint {
    unsafe {
        let r = dg_user_request();
        if r.is_null() { 0 } else { (*r).kind }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_title() -> *const c_char {
    unsafe {
        let r = dg_user_request();
        if r.is_null() {
            c"".as_ptr()
        } else {
            (*r).title.as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_name() -> *const c_char {
    unsafe {
        let r = dg_user_request();
        if r.is_null() {
            c"".as_ptr()
        } else {
            (*r).name.as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_filter() -> *const c_char {
    unsafe {
        let r = dg_user_request();
        if r.is_null() {
            c"".as_ptr()
        } else {
            (*r).filter.as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_data() -> *const u8 {
    unsafe {
        let r = dg_user_request();
        if r.is_null() { ptr::null() } else { (*r).data }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_size() -> c_uint {
    unsafe {
        let r = dg_user_request();
        if r.is_null() { 0 } else { (*r).size }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_reply(
    id: c_uint,
    name: *const c_char,
    data: *const u8,
    size: c_uint,
    pixels: *const u32,
    width: c_uint,
    height: c_uint,
) -> c_int {
    crate::diagnostics::incomplete(); // Host file dialogs require external input.
    unsafe { c_int::from(dg_user_reply(id, name, data, size, pixels, width, height)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_cancel(id: c_uint) -> c_int {
    crate::diagnostics::incomplete(); // Host file dialogs require external input.
    unsafe { c_int::from(dg_user_cancel(id)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_user_complete(id: c_uint, success: c_int) -> c_int {
    crate::diagnostics::incomplete(); // Host file dialogs require external input.
    unsafe { c_int::from(dg_user_complete(id, success != 0)) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_pixels() -> *mut u32 {
    unsafe { (*(*state_ptr()).compositor).pixels.as_mut_ptr() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_set_gpu(gpu: wc_gpu_t) {
    unsafe {
        let st = state_ptr();
        (*st).gpu_backend = gpu;
        wc_set_gpu((*st).compositor, gpu);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gpu_rendered() -> bool {
    unsafe { wc_gpu_rendered((*state_ptr()).compositor) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_dirty_rect(rect: *mut c_int) -> bool {
    unsafe { wc_dirty_rect((*state_ptr()).compositor, rect) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_gpu_cursor() -> *const wc_gpu_cursor_t {
    unsafe { &(*(*state_ptr()).compositor).gpu_cursor }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_stage_width() -> c_uint {
    unsafe { stage_width_inner(state_ptr()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_stage_height() -> c_uint {
    unsafe { stage_height_inner(state_ptr()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_error() -> *const c_char {
    unsafe {
        let vals = (*state_ptr()).values;
        if (*vals).failed {
            (*vals).error.as_ptr()
        } else {
            c"".as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_movie() -> *const c_char {
    unsafe {
        let dir = (*state_ptr()).director;
        if !(*dir).movie.is_null() {
            (*(*(*dir).movie).code).name
        } else {
            c"".as_ptr()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_ticks() -> c_uint {
    unsafe { (*(*state_ptr()).director).ticks }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_frame() -> c_uint {
    unsafe { (*(*state_ptr()).director).frame }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_script_errors() -> c_uint {
    unsafe { (*(*state_ptr()).values).script_error_count }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_last_script_error() -> *const c_char {
    unsafe { (*(*state_ptr()).values).last_script_error.as_ptr() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_save_generation() -> c_uint {
    unsafe { game_save_generation() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_image_bytes() -> c_uint {
    unsafe { (*(*state_ptr()).compositor).image_bytes as c_uint }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_image_loads() -> c_uint {
    unsafe { (*(*state_ptr()).compositor).loads }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_render_work_json() -> *const c_char {
    unsafe {
        let st = state_ptr();
        let comp = (*st).compositor;
        let w = &(*comp).work;
        let stage_pixels = stage_width_inner(st).wrapping_mul(stage_height_inner(st));
        let out = &mut (*st).output;
        out.reset();
        let _ = write!(
            out,
            "{{\"version\":2,\"inverse_scan_ratio\":{},\"stage_pixels\":{},\"image_budget\":{},\"frames\":{},\"scene_frames\":{},\"bitmap_calls\":{},\"bitmap_pixels\":{},\"inverse_pixels\":{},\"translated_pixels\":{},\"translated_bounds_pixels\":{},\"mask_ink_pixels\":{},\"mask_ink_fallback_pixels\":{},\"per_pixel_film_pixels\":{},\"damage_frames\":{},\"damage_pixels\":{},\"peak_frame_pixels\":{},\"peak_frame_inverse_pixels\":{},\"peak_frame_loads\":{},\"peak_frame_evictions\":{},\"peak_frame_pressure_evictions\":{},\"peak_cache_pressure_run\":{},\"peak_image_bytes\":{},\"render_us\":{},\"peak_render_us\":{},\"peak_render_frame\":{},\"peak_render_movie\":",
            WC_INVERSE_SCAN_RATIO,
            stage_pixels,
            (*comp).image_budget as u64,
            w.frames,
            w.scene_frames,
            w.bitmap_calls,
            w.bitmap_pixels,
            w.inverse_pixels,
            w.translated_pixels,
            w.translated_bounds_pixels,
            w.mask_ink_pixels,
            w.mask_ink_fallback_pixels,
            w.per_pixel_film_pixels,
            w.damage_frames,
            w.damage_pixels,
            w.peak_frame_pixels,
            w.peak_frame_inverse_pixels,
            w.peak_frame_loads,
            w.peak_frame_evictions,
            w.peak_frame_pressure_evictions,
            w.peak_cache_pressure_run,
            w.peak_image_bytes as u64,
            w.render_us,
            w.peak_render_us,
            w.peak_render_frame
        );
        quoted_cstr(out, w.peak_render_movie.as_ptr());
        let _ = write!(
            out,
            ",\"worst_inverse\":{{\"pixels\":{},\"sampled_pixels\":{},\"channel\":{},\"member\":{},\"frame\":{},\"movie\":",
            w.worst_inverse_pixels,
            w.worst_inverse_samples,
            w.worst_channel,
            w.worst_member,
            w.worst_frame
        );
        quoted_cstr(out, w.worst_movie.as_ptr());
        let bad = &w.wasteful_inverse;
        let _ = write!(
            out,
            "}},\"wasteful_inverse\":{{\"pixels\":{},\"sampled_pixels\":{},\"channel\":{},\"member\":{},\"frame\":{},\"movie\":",
            bad.pixels, bad.sampled_pixels, bad.channel, bad.member, bad.frame
        );
        quoted_cstr(out, bad.movie.as_ptr());
        out.push_bytes(b"}}");
        out.as_cstr_ptr()
    }
}

// ---- Probe RPC line protocol ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_rpc(command: *const c_char) -> *const c_char {
    unsafe {
        let st = state_ptr();
        (*st).output.reset();
        let cmd = cstr_bytes(command);
        let dir = (*st).director;
        let vals = (*st).values;

        if cmd == b"diagnostics" {
            return crate::diagnostics::export();
        }
        if let Some(mode) = cmd.strip_prefix(b"diagnostics ") {
            crate::diagnostics::configure(match mode {
                b"off" => 0,
                b"coverage" => 1,
                b"trace" => 2,
                b"record" => 3,
                _ => return ptr::null(),
            });
            return c"{}".as_ptr();
        }
        if cmd == b"reboot" {
            let _ = d64_boot((*st).seed);
        } else if let Some(rest) = cmd.strip_prefix(b"inspect ") {
            let mut words = [[0u8; 48]; 8];
            let mut word_lens = [0usize; 8];
            let mut n = 0usize;
            let mut s = rest;
            while n < 8 {
                s = skip_ws(s);
                if s.is_empty() {
                    break;
                }
                let mut k = 0usize;
                while k < 47 && k < s.len() && !is_c_space(s[k]) {
                    words[n][k] = s[k];
                    k += 1;
                }
                words[n][k] = 0;
                word_lens[n] = k;
                n += 1;
                s = &s[k..];
            }
            let mut v: lv_t = 0;
            if n > 0 {
                let first = &words[0][..word_lens[0]];
                for i in 0..(*vals).global_count as usize {
                    if cstr_eq(*(*st).global_names.add(i), first) {
                        v = (*vals).globals[i];
                    }
                }
            }
            for i in 1..n {
                if (*vals).failed {
                    break;
                }
                v = lv_get(vals, ptr::null_mut(), words[i].as_ptr() as *const c_char, v);
            }
            let text_ptr = (*st).scratch_text.as_mut_ptr() as *mut c_char;
            let text_cap = (*st).scratch_text.len();
            if !lv_format(vals, v, text_ptr, text_cap) {
                let msg = b"<format failed>\0";
                (*st).scratch_text.as_mut_slice()[..msg.len()].copy_from_slice(msg);
            }
            let out = &mut (*st).output;
            out.push_bytes(b"{\"inspect\":");
            quoted_cstr(out, text_ptr);
            out.push_bytes(b"}\n");
            return out.as_cstr_ptr();
        } else if cmd == b"sprites" {
            let mut order: *const u16 = ptr::null();
            let count = dg_draw_order(dir, &mut order) as usize;
            (*st).output.push_bytes(b"{\"sprites\":[");
            for k in 0..count {
                let i = u32::from(*order.add(k));
                let sp = &(*dir).sprites[i as usize];
                let m = dg_member(dir, sp.value.member);
                let (mut l, mut t, mut r, mut b) = (0, 0, 0, 0);
                dg_bounds(dir, i, &mut l, &mut t, &mut r, &mut b);
                let out = &mut (*st).output;
                if k != 0 {
                    out.push_byte(b',');
                }
                let (cast, number, mtype) = if !m.is_null() {
                    ((*m).cast, (*m).number, (*m).type_)
                } else {
                    (0, 0, 0)
                };
                let mname = if !m.is_null() && !(*m).name.is_null() {
                    (*m).name
                } else {
                    c"".as_ptr()
                };
                let _ = write!(
                    out,
                    "{{\"channel\":{},\"member\":{},\"cast\":{},\"number\":{},\"name\":",
                    i, sp.value.member, cast, number
                );
                quoted_cstr(out, mname);
                let _ = write!(
                    out,
                    ",\"member_type\":{},\"ink\":{},\"blend\":{},\"visible\":{},\"rect\":[{},{},{},{}],\"film_frame\":{}}}",
                    mtype,
                    sp.value.ink,
                    sp.value.blend,
                    if sp.visible { "true" } else { "false" },
                    l,
                    t,
                    r,
                    b,
                    sp.film_frame
                );
            }
            let out = &mut (*st).output;
            out.push_bytes(b"]}\n");
            return out.as_cstr_ptr();
        } else if let Some((ticks, x, y, buttons)) = parse_pad_cmd(cmd)
            .filter(|&(ticks, x, y, buttons)| {
                ticks <= 100_000
                    && (-128..=127).contains(&x)
                    && (-128..=127).contains(&y)
                    && buttons <= u32::from(u16::MAX)
            })
        {
            let sample = input_sample_t {
                connected: true,
                stick_x: x as i8,
                stick_y: y as i8,
                buttons: buttons as u16,
                pointer_absolute: false,
                pointer_x: 0,
                pointer_y: 0,
            };
            for _ in 0..ticks {
                if (*vals).failed || (*dir).quit {
                    break;
                }
                input_update(&mut (*st).pointer, &sample);
                let px = (*st).pointer.x / (INPUT_ONE as i32);
                let py = (*st).pointer.y / (INPUT_ONE as i32);
                let down = u32::from((u32::from((*st).pointer.held) & INPUT_A) != 0);
                let ok = step(st, px, py, down);
                if (*st).probe_render {
                    if (*st).probe_trace {
                        sync_host_media(st);
                    }
                    let _ = d64_render(0, 0, 0);
                    probe_sample(st);
                }
                if !ok || (*vals).failed {
                    break;
                }
            }
            if !(*vals).failed && !(*dir).quit {
                sync_host_media(st);
            }
        } else if let Some(sprite) =
            parse_point_cmd(cmd).filter(|&s| s > 0 && s < DG_SPRITES)
        {
            point(st, sprite);
            return (*st).output.as_cstr_ptr();
        } else if let Some((ticks, x, y, down)) =
            parse_step_cmd(cmd).filter(|&(ticks, _, _, _)| ticks <= 100_000)
        {
            for _ in 0..ticks {
                if (*vals).failed || (*dir).quit {
                    break;
                }
                let ok = step(st, x, y, down as u32);
                if (*st).probe_render {
                    if (*st).probe_trace {
                        sync_host_media(st);
                    }
                    let _ = d64_render(0, 0, 0);
                    probe_sample(st);
                }
                if !ok || (*vals).failed {
                    break;
                }
            }
            if !(*vals).failed && !(*dir).quit {
                sync_host_media(st);
            }
        } else if dg_p_cap_keyboard(&(*dir).profile)
            && let Some((code, ch, down)) = parse_key_cmd(cmd)
        {
            dg_key(dir, code, ch as u32, down != 0);
        } else if dg_p_extended(&(*dir).profile)
            && let Some((sprite, entered)) = parse_text_cmd(cmd)
        {
            if !dg_edit_text(dir, sprite, entered.as_ptr() as *const c_char) {
                lv_fail(vals, c"invalid text entry".as_ptr());
            }
        } else if let Some(rest) = cmd.strip_prefix(b"edit ") {
            let Some((sprite, hex)) = scan_u32(rest) else {
                return ptr::null();
            };
            let hex = skip_ws(hex);
            if hex.len() % 2 != 0 || !hex.is_ascii() {
                return ptr::null();
            }
            let mut text = Vec::new();
            for pair in hex.chunks_exact(2) {
                let Ok(b) = u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16) else {
                    return ptr::null();
                };
                if b == 0 {
                    return ptr::null();
                }
                text.push(b);
            }
            text.push(0);
            if d64_edit_text(sprite, text.as_ptr().cast()) == 0 {
                lv_fail(vals, c"invalid text entry".as_ptr());
            }
        } else if cmd != b"state" {
            return ptr::null();
        }
        state(st);
        (*st).output.as_cstr_ptr()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_boot_rpc(random_seed: c_uint) -> *const c_char {
    unsafe {
        let st = state_ptr();
        (*st).output.reset();
        let _ = d64_boot(random_seed);
        state(st);
        (*st).output.as_cstr_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g10(val: f64) -> String {
        let mut out = OutputBuf::new();
        emit_g10(&mut out, val);
        String::from_utf8(out.buf[..out.len].to_vec()).unwrap()
    }

    #[test]
    fn format_g10_matches_printf() {
        assert_eq!(g10(0.0), "0");
        assert_eq!(g10(-0.0), "-0");
        assert_eq!(g10(42.0), "42");
        assert_eq!(g10(-123.5), "-123.5");
        assert_eq!(g10(0.0001), "0.0001");
        assert_eq!(g10(0.00001), "1e-05");
        assert_eq!(g10(1e9), "1000000000");
        assert_eq!(g10(1e10), "1e+10");
        assert_eq!(g10(1.234567890123), "1.23456789");
    }

    #[test]
    fn json_quote_handles_utf8_and_cp1252() {
        let mut out = OutputBuf::new();
        json_quote_into(&mut out, b"a\"b\\c\n\x00\x80\xc3\xa4");
        assert_eq!(
            &out.buf[..out.len],
            b"\"a\\\"b\\\\c\\u000a\\u0000\\u20ac\xc3\xa4\""
        );
    }

    #[test]
    fn rpc_scanners() {
        assert_eq!(parse_pad_cmd(b"pad 10 -5 12 3"), Some((10, -5, 12, 3)));
        assert_eq!(parse_pad_cmd(b"pad 10 -5 12 3 "), None);
        assert_eq!(parse_step_cmd(b"step 5 100 200 1"), Some((5, 100, 200, 1)));
        assert_eq!(parse_point_cmd(b"point 7"), Some(7));
        assert_eq!(parse_key_cmd(b"key 36 13 1"), Some((36, 13, 1)));
        let (sp, buf) = parse_text_cmd(b"text 4   hello world").unwrap();
        assert_eq!(sp, 4);
        assert_eq!(strip_nul(&buf), b"hello world");
    }

    #[test]
    fn web_single_input_pointer_handoff_and_field_entry() {
        use crate::c_abi::{dg_cast_t, dg_frame_t, dg_sprite_changed, lv_movie_t};
        use crate::c_helpers::dg_id;
        unsafe {
            let st = state_ptr();
            let mut input_code: lv_movie_t = core::mem::zeroed();
            input_code.name = c"INPUT.DXR".as_ptr();
            let mut input_cast: dg_cast_t = core::mem::zeroed();
            input_cast.name = c"Internal".as_ptr();
            input_cast.file = 1;
            input_cast.cast = 1;
            let input_frame: dg_frame_t = core::mem::zeroed();
            let mut input_member: dg_member_t = core::mem::zeroed();
            input_member.id = dg_id(1, 1, 1);
            input_member.cast = 1;
            input_member.number = 1;
            input_member.type_ = 3;
            input_member.text = c"Name".as_ptr();
            input_member.width = 40;
            input_member.height = 14;
            input_member.editable = true;
            let mut input_movie: dg_movie_t = core::mem::zeroed();
            input_movie.id = 1;
            input_movie.code = &input_code;
            input_movie.tempo = 30;
            input_movie.cast_count = 1;
            input_movie.casts = &input_cast;
            input_movie.member_count = 1;
            input_movie.members = &input_member;
            input_movie.frame_count = 1;
            input_movie.frames = &input_frame;

            let dir = (*st).director;
            let vals = (*st).values;
            for version in [600u16, 1000u16, 850u16] {
                let prof = dg_profile_t {
                    version: if version == 850 { 1000 } else { version },
                    extended_d6: true,
                    full_engine: false,
                    d85: version == 850,
                    stream_paths: false,
                    color_depth: 0,
                    stage_width: 640,
                    stage_height: 480,
                    source_cursor_mask: 0,
                    save_slot_bytes: 65536,
                    media_root: ptr::null(),
                };
                dg_init_profile(
                    dir,
                    vals,
                    prof,
                    core::mem::zeroed(),
                    ptr::null_mut(),
                    ptr::null(),
                    0,
                    1,
                );
                assert!(dg_enter(dir, &input_movie, 1, ptr::null(), 0));
                (*st).booted = true;
                input_init_stage(&mut (*st).pointer, 640, 480);
                d64_pad(1, INPUT_A, 0, 0);
                assert_eq!(d64_step_pad(), 0);
                assert_eq!(u32::from((*st).pointer.pressed), INPUT_A);
                d64_pad(1, 0, 0, 0);
                let mut sp: dg_sprite_t = core::mem::zeroed();
                sp.value.member = input_member.id;
                sp.value.type_ = 16;
                sp.value.x = 50;
                sp.value.y = 60;
                sp.value.width = 40;
                sp.value.height = 14;
                sp.visible = true;
                sp.stretch = true;
                (*dir).sprites[1] = sp;
                dg_sprite_changed(dir, 1);
                d64_pointer_warp(55, 65);
                assert_eq!(d64_pointer_x(), 55);
                assert_eq!(d64_pointer_y(), 65);
                assert_eq!(d64_text_field(55, 65), 1);
                let before = (*dir).ticks;
                d64_pad(1, INPUT_A, 0, 0);
                assert_eq!(d64_step_pad(), 3);
                assert_eq!(u32::from((*st).pointer.pressed), INPUT_A);
                assert_eq!((*dir).ticks, before);
                d64_pad(0, INPUT_A, 127, -128);
                assert_eq!(d64_step_pad(), 0);
                assert_eq!((*st).pointer.held, 0);
                assert_eq!(u32::from((*st).pointer.released), INPUT_A);
                assert_eq!(d64_pointer_x(), 55);
                assert_eq!(d64_pointer_y(), 65);
                assert!(!(*vals).failed);
                (*st).booted = false;
            }
        }
    }
}
