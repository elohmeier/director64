//! WebAssembly entry point for the Director64 web player (replaces
//! `platforms/web/web_main.c`).
//!
//! Imports the 17 `env.d64_host_*` services provided by
//! `platforms/web/director64.mjs`, installs them via `web_runtime_host`,
//! exposes `malloc`/`free`/`main`, and retains all exported `d64_*` entry
//! points from `director64-runtime`.

use core::ffi::{c_char, c_int, c_uint, c_void};

use director64_runtime::c_abi::{
    dg_flash_audio_t, dg_flash_envelope_t, dg_text_format_t, wc_text_style_t, web_host_t,
    web_runtime_host,
};

const _: () = {
    assert!(core::mem::size_of::<dg_text_format_t>() == 20);
    assert!(core::mem::offset_of!(dg_text_format_t, char_spacing) == 16);
    assert!(core::mem::size_of::<dg_flash_envelope_t>() == 8);
};

#[cfg_attr(target_arch = "wasm32", link(wasm_import_module = "env"))]
unsafe extern "C" {
    fn d64_host_asset(name: *const c_char, out: *mut u8, cap: u32) -> u32;
    fn d64_host_text(
        text: *const c_char,
        width: c_int,
        height: c_int,
        font: c_int,
        size: c_int,
        align: c_int,
        ascent: c_int,
        line_height: c_int,
        face: c_int,
        coverage: *mut u8,
    ) -> c_int;
    fn d64_host_layout(
        text: *const c_char,
        width: c_int,
        height: c_int,
        font: c_int,
        size: c_int,
        align: c_int,
        ascent: c_int,
        line_height: c_int,
        face: c_int,
        boxes: *mut i16,
        max_chars: c_int,
    ) -> c_int;
    fn d64_host_rich_text(
        text: *const c_char,
        width: c_int,
        height: c_int,
        formats: *const dg_text_format_t,
        count: c_uint,
        out: *mut u32,
    ) -> c_int;
    fn d64_host_rich_layout(
        text: *const c_char,
        width: c_int,
        height: c_int,
        formats: *const dg_text_format_t,
        count: c_uint,
        boxes: *mut i16,
        max_chars: c_int,
    ) -> c_int;
    fn d64_host_sound(
        channel: c_uint,
        asset: *const c_char,
        looping: c_int,
        loop_start: u32,
        loop_end: u32,
    );
    fn d64_host_sound_pause(channel: c_uint, paused: c_int);
    fn d64_host_sound_break_loop(channel: c_uint);
    fn d64_host_gain(channel: c_uint, gain: f32);
    fn d64_host_save_commit(ok: c_int);
    fn d64_host_trace(text: *const c_char);
    fn d64_host_stream(channel: c_uint, name: *const c_char) -> u32;
    fn d64_host_data(name: *const c_char, out: *mut u8, cap: u32) -> i32;
    fn d64_host_video(
        sprite: c_uint,
        video: *const c_char,
        audio: *const c_char,
        time: f64,
        rate: f64,
        serial: c_uint,
        gain: f32,
    );
    fn d64_host_video_frame(
        sprite: c_uint,
        out: *mut u32,
        cap: u32,
        width: *mut c_uint,
        height: *mut c_uint,
    ) -> c_int;
    fn d64_host_video_revision() -> c_uint;
    fn d64_host_flash_sound(
        id: u32,
        asset: *const c_char,
        rate: c_uint,
        frames: c_uint,
        start: c_uint,
        end: c_uint,
        loops: c_uint,
        position: f64,
        gain: f32,
        paused: c_int,
        envelopes: *const dg_flash_envelope_t,
        count: c_uint,
    );
}

unsafe extern "C" fn flash_sound(_ctx: *mut c_void, id: u32, voice: *const dg_flash_audio_t) {
    unsafe {
        if let Some(v) = voice.as_ref() {
            let sound = &*v.sound;
            let (envelopes, count) =
                if let Some(ev) = v.event.as_ref() && (ev.flags & 8) != 0 {
                    (ev.envelopes, c_uint::from(ev.envelope_count))
                } else {
                    (core::ptr::null(), 0)
                };
            d64_host_flash_sound(
                id,
                sound.asset,
                sound.rate,
                sound.samples,
                v.start_sample,
                v.end_sample,
                c_uint::from(v.loops),
                v.position as f64,
                v.gain,
                c_int::from(v.paused),
                envelopes,
                count,
            );
        } else {
            d64_host_flash_sound(
                id,
                core::ptr::null(),
                0,
                0,
                0,
                0,
                0,
                0.0,
                0.0,
                0,
                core::ptr::null(),
                0,
            );
        }
    }
}

unsafe extern "C" fn asset(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut u8,
    cap: u32,
) -> u32 {
    unsafe { d64_host_asset(name, out, cap) }
}

unsafe extern "C" fn text(
    _ctx: *mut c_void,
    utf8: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
    coverage: *mut u8,
) -> bool {
    // Font 0 with size 0 asks for the builtin font.
    unsafe {
        let (font, size, align, ascent, line_height, face) = if let Some(s) = style.as_ref() {
            (
                s.font as c_int,
                s.size as c_int,
                s.align as c_int,
                s.ascent,
                s.line_height,
                s.face as c_int,
            )
        } else {
            (0, 0, 0, 0, 0, 0)
        };
        d64_host_text(
            utf8,
            width,
            height,
            font,
            size,
            align,
            ascent,
            line_height,
            face,
            coverage,
        ) != 0
    }
}

unsafe extern "C" fn layout(
    _ctx: *mut c_void,
    utf8: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
    boxes: *mut i16,
    max_chars: c_int,
) -> c_int {
    unsafe {
        let (font, size, align, ascent, line_height, face) = if let Some(s) = style.as_ref() {
            (
                s.font as c_int,
                s.size as c_int,
                s.align as c_int,
                s.ascent,
                s.line_height,
                s.face as c_int,
            )
        } else {
            (0, 0, 0, 0, 0, 0)
        };
        d64_host_layout(
            utf8,
            width,
            height,
            font,
            size,
            align,
            ascent,
            line_height,
            face,
            boxes,
            max_chars,
        )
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
    unsafe { d64_host_rich_text(text, width, height, formats, count, out) != 0 }
}

unsafe extern "C" fn rich_layout(
    _ctx: *mut c_void,
    text: *const c_char,
    width: c_int,
    height: c_int,
    formats: *const dg_text_format_t,
    count: c_uint,
    boxes: *mut i16,
    max_chars: c_int,
) -> c_int {
    unsafe { d64_host_rich_layout(text, width, height, formats, count, boxes, max_chars) }
}

unsafe extern "C" fn sound(
    _ctx: *mut c_void,
    channel: c_uint,
    name: *const c_char,
    looping: bool,
    loop_start: u32,
    loop_end: u32,
) {
    unsafe { d64_host_sound(channel, name, c_int::from(looping), loop_start, loop_end) }
}

unsafe extern "C" fn sound_pause(_ctx: *mut c_void, channel: c_uint, paused: bool) {
    unsafe { d64_host_sound_pause(channel, c_int::from(paused)) }
}

unsafe extern "C" fn sound_break_loop(_ctx: *mut c_void, channel: c_uint) {
    unsafe { d64_host_sound_break_loop(channel) }
}

unsafe extern "C" fn gain(_ctx: *mut c_void, channel: c_uint, value: f32) {
    unsafe { d64_host_gain(channel, value) }
}

unsafe extern "C" fn save_commit(_ctx: *mut c_void, ok: bool) {
    unsafe { d64_host_save_commit(c_int::from(ok)) }
}

unsafe extern "C" fn trace(_ctx: *mut c_void, line: *const c_char) {
    unsafe { d64_host_trace(line) }
}

unsafe extern "C" fn stream(_ctx: *mut c_void, channel: c_uint, name: *const c_char) -> u32 {
    unsafe { d64_host_stream(channel, name) }
}

unsafe extern "C" fn data(
    _ctx: *mut c_void,
    name: *const c_char,
    out: *mut u8,
    cap: u32,
) -> i32 {
    unsafe { d64_host_data(name, out, cap) }
}

unsafe extern "C" fn video(
    _ctx: *mut c_void,
    sprite: c_uint,
    video: *const c_char,
    audio: *const c_char,
    time: f64,
    rate: f64,
    serial: c_uint,
    gain: f32,
) {
    unsafe { d64_host_video(sprite, video, audio, time, rate, serial, gain) }
}

unsafe extern "C" fn video_frame(
    _ctx: *mut c_void,
    sprite: c_uint,
    out: *mut u32,
    cap: u32,
    width: *mut c_uint,
    height: *mut c_uint,
) -> bool {
    unsafe { d64_host_video_frame(sprite, out, cap, width, height) != 0 }
}

unsafe extern "C" fn video_revision(_ctx: *mut c_void) -> c_uint {
    unsafe { d64_host_video_revision() }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn malloc(size: usize) -> *mut c_void {
    unsafe { director64_runtime::c_alloc::c_malloc(size) as *mut c_void }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn free(ptr: *mut c_void) {
    unsafe { director64_runtime::c_alloc::c_free(ptr as *mut u8) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn main() -> c_int {
    unsafe {
        web_runtime_host(web_host_t {
            asset: Some(asset),
            asset_view: None,
            text: Some(text),
            layout: Some(layout),
            rich_text: Some(rich_text),
            rich_layout: Some(rich_layout),
            sound: Some(sound),
            sound_pause: Some(sound_pause),
            sound_break_loop: Some(sound_break_loop),
            sound_position: None,
            gain: Some(gain),
            save_commit: Some(save_commit),
            trace: Some(trace),
            stream: Some(stream),
            data: Some(data),
            video: Some(video),
            video_frame: Some(video_frame),
            video_yuv: None,
            video_revision: Some(video_revision),
            flash_sound: Some(flash_sound),
            ctx: core::ptr::null_mut(),
        });
    }
    0
}

// Retain all exported runtime C-ABI entry points across multi-CGU rlib and
// LTO cdylib linking so wasm-ld never dead-strips any symbol in web.py::EXPORTS
// (plus keyboard backpressure helpers kept alive via EMSCRIPTEN_KEEPALIVE).
unsafe extern "C" {
    fn d64_flash() -> *mut u8;
    fn d64_flash_bytes() -> c_uint;
    fn d64_flash_import(data: *const u8, length: c_uint) -> c_int;
    fn d64_boot(random_seed: c_uint) -> c_int;
    fn d64_boot_rpc(random_seed: c_uint) -> *const c_char;
    fn d64_step(x: c_int, y: c_int, buttons: c_int) -> c_int;
    fn d64_render(x: c_int, y: c_int, pointer_shown: c_int) -> *mut u32;
    fn d64_dirty_rect(rect: *mut c_int) -> bool;
    fn d64_pixels() -> *mut u32;
    fn d64_stage_width() -> c_uint;
    fn d64_stage_height() -> c_uint;
    fn d64_error() -> *const c_char;
    fn d64_movie() -> *const c_char;
    fn d64_ticks() -> c_uint;
    fn d64_frame() -> c_uint;
    fn d64_script_errors() -> c_uint;
    fn d64_last_script_error() -> *const c_char;
    fn d64_save_generation() -> c_uint;
    fn d64_image_bytes() -> c_uint;
    fn d64_image_loads() -> c_uint;
    fn d64_rpc(command: *const c_char) -> *const c_char;
    fn d64_probe_render(enabled: c_int);
    fn d64_probe_trace(enabled: c_int);
    fn d64_probe_trace_data() -> *const u64;
    fn d64_probe_trace_count() -> c_uint;
    fn d64_render_cache(enabled: c_int);
    fn d64_render_clip(enabled: c_int);
    fn d64_render_work_reset();
    fn d64_render_work_json() -> *const c_char;
    fn d64_render_budget(bytes: c_uint) -> c_int;
    fn d64_text_field(x: c_int, y: c_int) -> c_uint;
    fn d64_text_field_rect() -> *const c_int;
    fn d64_text_value(sprite: c_uint) -> *const c_char;
    fn d64_edit_text(sprite: c_uint, text: *const c_char) -> c_int;
    fn d64_key(code: c_uint, character: c_uint, down: c_int);
    fn d64_type_key(character: c_uint, down: c_int);
    fn d64_key_field(x: c_int, y: c_int, anywhere: c_int) -> c_uint;
    fn d64_print_request() -> c_uint;
    fn d64_pad(connected: c_int, buttons: c_uint, stick_x: c_int, stick_y: c_int);
    fn d64_pointer_warp(x: c_int, y: c_int);
    fn d64_pointer_x() -> c_int;
    fn d64_pointer_y() -> c_int;
    fn d64_native_cursor() -> c_int;
    fn d64_step_pad() -> c_int;
    fn d64_load_package(data: *const u8, length: usize) -> c_int;
    fn d64_package_error() -> *const c_char;
}

#[repr(transparent)]
struct ExportRef(*const c_void);

unsafe impl Sync for ExportRef {}

#[used]
static RETAINED_EXPORTS: [ExportRef; 58] = [
    ExportRef(d64_flash as *const c_void),
    ExportRef(d64_flash_bytes as *const c_void),
    ExportRef(d64_flash_import as *const c_void),
    ExportRef(d64_boot as *const c_void),
    ExportRef(d64_boot_rpc as *const c_void),
    ExportRef(d64_step as *const c_void),
    ExportRef(d64_render as *const c_void),
    ExportRef(d64_dirty_rect as *const c_void),
    ExportRef(d64_pixels as *const c_void),
    ExportRef(d64_stage_width as *const c_void),
    ExportRef(d64_stage_height as *const c_void),
    ExportRef(d64_error as *const c_void),
    ExportRef(d64_movie as *const c_void),
    ExportRef(d64_ticks as *const c_void),
    ExportRef(d64_frame as *const c_void),
    ExportRef(d64_script_errors as *const c_void),
    ExportRef(d64_last_script_error as *const c_void),
    ExportRef(d64_save_generation as *const c_void),
    ExportRef(d64_image_bytes as *const c_void),
    ExportRef(d64_image_loads as *const c_void),
    ExportRef(d64_rpc as *const c_void),
    ExportRef(d64_probe_render as *const c_void),
    ExportRef(d64_probe_trace as *const c_void),
    ExportRef(d64_probe_trace_data as *const c_void),
    ExportRef(d64_probe_trace_count as *const c_void),
    ExportRef(d64_render_cache as *const c_void),
    ExportRef(d64_render_clip as *const c_void),
    ExportRef(d64_render_work_reset as *const c_void),
    ExportRef(d64_render_work_json as *const c_void),
    ExportRef(d64_render_budget as *const c_void),
    ExportRef(d64_text_field as *const c_void),
    ExportRef(d64_text_field_rect as *const c_void),
    ExportRef(d64_text_value as *const c_void),
    ExportRef(d64_edit_text as *const c_void),
    ExportRef(d64_key as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_key_capacity as *const c_void),
    ExportRef(d64_type_key as *const c_void),
    ExportRef(d64_key_field as *const c_void),
    ExportRef(d64_print_request as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_request_id as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_request_kind as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_title as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_name as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_filter as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_data as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_size as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_reply as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_cancel as *const c_void),
    ExportRef(director64_runtime::c_abi::d64_user_complete as *const c_void),
    ExportRef(d64_pad as *const c_void),
    ExportRef(d64_pointer_warp as *const c_void),
    ExportRef(d64_pointer_x as *const c_void),
    ExportRef(d64_pointer_y as *const c_void),
    ExportRef(d64_native_cursor as *const c_void),
    ExportRef(d64_step_pad as *const c_void),
    ExportRef(d64_load_package as *const c_void),
    ExportRef(d64_package_error as *const c_void),
    ExportRef(director64_runtime::packed_asset::d64_unpack_asset as *const c_void),
];
