//! Core Director runtime: lifecycle, score seeking, sprite geometry/hit-testing,
//! event dispatch, stage updates, and tick/service loops.
//!
//! Replaces `runtime/director/director.c`.

use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
use core::sync::atomic::{AtomicUsize, Ordering};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::c_abi::{
    DG_ALL, DG_AUTO_FLIP_H, DG_AUTO_FLIP_V, DG_BACK, DG_BEHAVIOR_ROOT, DG_BLEND,
    DG_FIELD_COLOR_ROOT, DG_FIELD_TEXT_ROOT, DG_FIELDS, DG_FILES, DG_FLASH_ROOT, DG_FLIP_H,
    DG_FLIP_V, DG_FORE, DG_HAS_BLEND, DG_HEIGHT, DG_HELD_RESULT_ROOT, DG_INK, DG_MEMBER,
    DG_MOVEABLE, DG_POSITION, DG_ROTATION, DG_SCRATCH_ROOT, DG_SERVICE_BUDGET, DG_SIZE, DG_SKEW,
    DG_SOUND_CHANNELS, DG_SPAN, DG_SPRITES, DG_THICKNESS, DG_TOUCHED, DG_TRAILS, DG_TYPE,
    DG_WIDTH, DG_WINDOW_SPRITE, LN_CASTLIB, LN_FIELD, LN_SCRIPT, LV_CALL, LV_CASTLIB, LV_FIELD,
    LV_INSTANCE, LV_LIST, LV_MEMBER, LV_NUMBER, LV_PROPLIST, LV_RETURN, LV_ROOTS, LV_SCRIPT,
    LV_SHARED, LV_SPRITE, LV_STRING, LV_SYMBOL, LV_VOID, begin_transition, button_press,
    button_release, d5_input, d5_media_init, d5_media_tick, d5_score_sounds, d5_waiting,
    d6_restore_casts, d6_text, d10_cast_target, d10_castlib, d10_castlib_id,
    d10_flash_property_changed, d10_flash_property_get, d10_swap_member, d10_timeouts,
    d10_video_tick, d10_window_member, d10_window_only, d10_window_share, d85_idle_timeout,
    d85_sound_service, dg_behavior_t, dg_button_kind, dg_call_value, dg_cursor_t,
    dg_d10_avm_property_set, dg_film_reset, dg_film_sound, dg_films_dispose, dg_films_present,
    dg_flash_dispose, dg_flash_field_t, dg_flash_initial_paused, dg_flash_key, dg_flash_pointer,
    dg_flash_rate, dg_flash_service, dg_flash_step_sprite, dg_flash_sync, dg_frame_number,
    dg_get_value, dg_image_matte, dg_member_image, dg_member_t, dg_movie_t, dg_platform_t,
    dg_play_stream_path, dg_profile_t, dg_runtime_t, dg_set_value, dg_sound_member_file,
    dg_spec_t, dg_sprite_t, dg_text_dimensions, dg_text_editable, dg_text_extra_t,
    dg_text_format_property_get, dg_text_format_property_set, dg_text_format_splice,
    dg_text_style_t, dg_trail_t, dg_user_request, dg_window_begin, dg_window_end,
    film_picture_changed, film_picture_committed, linked_key, linked_loaded, linked_reset,
    linked_update, lv_at, lv_count, lv_cstr, lv_dispatch_method, lv_fail, lv_flow_t, lv_format,
    lv_frame_t, lv_get, lv_global_id, lv_handler_t, lv_has_property, lv_init_profile, lv_instance,
    lv_integer, lv_list, lv_literal, lv_movie_t, lv_num, lv_recover_script, lv_run, lv_runtime_t,
    lv_scan, lv_script_fail, lv_services_t, lv_set, lv_set_at, lv_set_profile, lv_start,
    lv_start_cast, lv_start_cast_args, lv_start_method, lv_t, lv_text, lv_text_hash, lv_truth,
    queue_transition, text_box_accepts_key, transition_waiting, window_access_target, window_key,
    window_native_begin, window_native_end, window_pointer, window_target, window_update,
};
use crate::c_alloc::{c_free, c_malloc};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, cstr_eq_ci_ptr, dg_id, dg_id_cast, dg_id_file, dg_p_cap_keyboard,
    dg_p_cap_text_box, dg_p_d5, dg_p_d6_plain, dg_p_d8, dg_p_d10, dg_p_d10_family, dg_p_d85, dg_p_extended,
    dg_p_modern, dg_p_sound_channels, dg_p_sprite_limit, dg_utf8_next, lv_id, lv_make, lv_name_id,
    lv_type, write_c_buf,
};

const _: () = assert!(DG_FIELD_COLOR_ROOT + DG_FIELDS <= LV_ROOTS);

const PI_F32: f32 = 3.14159265358979323846f32;

// Profile predicates not yet in `c_helpers.rs` (matching `runtime/lingo/family.h`).
#[inline]
fn dg_p_d7_up(p: &dg_profile_t) -> bool {
    p.version >= 700
}
#[inline]
fn dg_p_d7_or_d10(p: &dg_profile_t) -> bool {
    p.version == 700 || p.version >= 850
}
#[inline]
fn dg_p_cap_constraints(p: &dg_profile_t) -> bool {
    p.extended_d6 || p.version >= 700
}
#[inline]
fn dg_p_max_tempo(p: &dg_profile_t) -> u32 {
    if dg_p_d5(p) || dg_p_d6_plain(p) {
        120
    } else {
        999
    }
}

// Inline helpers mirrored from `director.h`, `cursor.h`, `cursor_tools.h`,
// `palette.h`, and `film_render.h`.
#[inline]
unsafe fn dg_is_video(m: *const dg_member_t) -> bool {
    unsafe {
        !m.is_null()
            && ((*m).type_ == 10
                || ((*m).type_ == 15 && ((*m).source_xtra == 3 || (*m).source_xtra == 4)))
    }
}

#[inline]
fn dg_opacity_v(d85: bool, s: &dg_sprite_t) -> u32 {
    if d85 {
        u32::from(s.value.blend)
    } else if (u32::from(s.value.thickness) & DG_HAS_BLEND) != 0 || s.value.ink == 32 {
        u32::from(s.value.blend)
    } else {
        100
    }
}

#[inline]
fn dg_sprite_opacity(d: &dg_runtime_t, s: &dg_sprite_t) -> u32 {
    dg_opacity_v(dg_p_d85(&d.profile), s)
}

#[inline]
fn dg_cursor_active(c: dg_cursor_t) -> bool {
    c.image != 0 || c.resource != 0
}

#[inline]
fn dg_cursor_supported(resource: i32) -> bool {
    (-1..=4).contains(&resource)
        || resource == 200
        || matches!(
            resource,
            254 | 256..=269 | 271 | 272 | 280 | 281 | 284..=286 | 290..=304
        )
}

#[inline]
unsafe fn dg_film_container_effects(d: &dg_runtime_t, member: *const dg_member_t) -> bool {
    unsafe {
        dg_p_d85(&d.profile)
            && !member.is_null()
            && (*member).type_ == 2
            && (*member).source_xtra == 0
    }
}

fn dg_system_palette(out: &mut [u32; 256], windows: bool) {
    let mut n = 0usize;
    let steps: [u32; 6] = [255, 204, 153, 102, 51, 0];
    if !windows {
        for r in 0..6 {
            for g in 0..6 {
                for b in 0..6 {
                    if r != 5 || g != 5 || b != 5 {
                        out[n] = (steps[r] << 16) | (steps[g] << 8) | steps[b];
                        n += 1;
                    }
                }
            }
        }
        let shades: [u32; 10] = [238, 221, 187, 170, 136, 119, 85, 68, 34, 17];
        for c in 0..4u32 {
            for &sh in &shades {
                let rr = if c == 0 || c == 3 { sh << 16 } else { 0 };
                let gg = if c == 1 || c == 3 { sh << 8 } else { 0 };
                let bb = if c == 2 || c == 3 { sh } else { 0 };
                out[n] = rr | gg | bb;
                n += 1;
            }
        }
        out[n] = 0;
        return;
    }
    let prefix: [u32; 20] = [
        0xffffff, 0x00ffff, 0xff00ff, 0x0000ff, 0xffff00, 0x00ff00, 0xff0000, 0x808080, 0xa0a0a4,
        0xfffbf0, 0x333333, 0x996600, 0x336633, 0x003399, 0xcc00ff, 0x880000, 0xffcc66, 0xff99cc,
        0xdddddd, 0xff9900,
    ];
    for &p in &prefix {
        out[n] = p;
        n += 1;
    }
    for g in 2..4 {
        for b in 0..6 {
            out[n] = 0xff0000 | (steps[g + 1] << 8) | steps[b];
            n += 1;
        }
    }
    for b in 1..5 {
        out[n] = 0xff0000 | steps[b];
        n += 1;
    }
    for r in 1..5 {
        for g in 0..6 {
            for b in 0..6 {
                out[n] = (steps[r] << 16) | (steps[g] << 8) | steps[b];
                n += 1;
            }
        }
    }
    for b in 1..5 {
        out[n] = 0x00ff00 | steps[b];
        n += 1;
    }
    for g in 1..5 {
        for b in 0..6 {
            out[n] = (steps[g] << 8) | steps[b];
            n += 1;
        }
    }
    for b in 1..5 {
        out[n] = steps[b];
        n += 1;
    }
    let shades: [u32; 9] = [238, 221, 170, 136, 119, 85, 68, 34, 17];
    let mut c = 16i32;
    while c >= 0 {
        for &sh in &shades {
            out[n] = sh << (c as u32);
            n += 1;
        }
        c -= 8;
    }
    let suffix: [u32; 17] = [
        0x222230, 0xff9999, 0xffccff, 0x99d4ff, 0x99d499, 0xffff99, 0xf0f0f0, 0xa6caf0, 0xc0dcc0,
        0xc0c0c0, 0x008080, 0x800080, 0x000080, 0x808000, 0x008000, 0x800000, 0,
    ];
    for &s in &suffix {
        out[n] = s;
        n += 1;
    }
    out[66] = 0xd408ff;
    out[95] = 0xa16600;
    out[166] = 0x336e33;
    out[172] = 0x33333b;
    out[204] = 0x0033a1;
    out[215] = 0x900000;
}

unsafe fn format_op_name(buf: &mut [c_char; 100], operation: *const c_char, name: *const c_char) {
    unsafe {
        let op = cstr_bytes(operation);
        let nm = cstr_bytes(name);
        let op = &op[..op.len().min(40)];
        let nm = &nm[..nm.len().min(56)];
        let mut v = Vec::with_capacity(op.len() + 2 + nm.len());
        v.extend_from_slice(op);
        v.extend_from_slice(b": ");
        v.extend_from_slice(nm);
        write_c_buf(buf, &v);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_native_xtra_count(p: *const dg_profile_t) -> c_uint {
    unsafe {
        let pr = &*p;
        if dg_p_d85(pr) {
            12
        } else if dg_p_d10(pr) {
            9
        } else {
            2
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_native_xtra_index(p: *const dg_profile_t, number: c_uint) -> c_uint {
    unsafe {
        let pr = &*p;
        if dg_p_d10(pr) && !dg_p_d85(pr) {
            return match number {
                1 => 1,
                2 => 2,
                3 => 6,
                4 => 7,
                5 => 8,
                6 => 9,
                7 => 10,
                8 => 11,
                9 => 12,
                _ => 0,
            };
        }
        if number <= dg_native_xtra_count(p) {
            number
        } else {
            0
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dg_native_xtra_name(id: c_uint) -> *const c_char {
    static NAMES: [&CStr; 13] = [
        c"",
        c"FileIO",
        c"Glu32",
        c"XMLParser",
        c"vList",
        c"Amplitude",
        c"PrintOMatic",
        c"Mui",
        c"SharpExport",
        c"DirectImage",
        c"PaintX",
        c"KeyPoll",
        c"FileXtra4",
    ];
    NAMES.get(id as usize).copied().unwrap_or(c"").as_ptr()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cancel_fade(d: *mut dg_runtime_t, channel: c_uint) {
    unsafe {
        let ch = channel as usize;
        if (*d).fade_duration[ch] != 0 && (*d).fade_restore[ch] {
            (*d).channel_volume[ch] = (*d).fade_volume[ch];
        }
        (*d).fade_duration[ch] = 0;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_start_fade(
    d: *mut dg_runtime_t,
    channel: c_uint,
    from: c_uint,
    to: c_uint,
    ticks: u32,
    restore: bool,
) {
    unsafe {
        let ch = channel as usize;
        (*d).fade_start[ch] = (*d).ticks;
        (*d).fade_duration[ch] = ticks;
        (*d).fade_volume[ch] = from as u16;
        (*d).fade_target[ch] = to as u16;
        (*d).fade_restore[ch] = restore;
        (*d).channel_volume[ch] = if ticks != 0 { from as u16 } else { to as u16 };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_pose(m: *const dg_member_t, s: *const dg_sprite_t) -> c_uint {
    unsafe {
        if m.is_null() || (*m).type_ != 2 || (*m).film_count == 0 {
            return 0;
        }
        let fc = u32::from((*m).film_count);
        if (*m).film_loop != 0 {
            (*s).film_frame % fc
        } else if (*s).film_frame < fc {
            (*s).film_frame
        } else {
            fc - 1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_storage_pose(
    m: *const dg_member_t,
    s: *const dg_sprite_t,
) -> c_uint {
    unsafe {
        if m.is_null() || (*m).film_count == 0 {
            return 0;
        }
        let pose = dg_film_pose(m, s);
        let variants = u32::from((*m).flash_variant_count);
        if variants > 1 {
            let initial = if (*s).flash_variant != 0 {
                u32::from((*s).flash_variant) - 1
            } else {
                0
            };
            let phase = (initial + u32::from((*s).flash_clock) + variants - pose % variants)
                % variants;
            return pose * variants + phase;
        }
        pose
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_asset(
    m: *const dg_member_t,
    s: *const dg_sprite_t,
) -> *const c_char {
    unsafe {
        if m.is_null() || (*m).film_count == 0 || (*m).film_assets.is_null() {
            return core::ptr::null();
        }
        *(*m).film_assets.add(dg_film_storage_pose(m, s) as usize)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_stop_action(m: *const dg_member_t, s: *mut dg_sprite_t) {
    unsafe {
        if m.is_null() {
            return;
        }
        let target = dg_film_pose(m, s) + 1;
        for i in 0..(*m).flash_stop_count as usize {
            if u32::from(*(*m).flash_stops.add(i)) == target {
                (*s).film_paused = true;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_set_member(s: *mut dg_sprite_t, id: u32) {
    unsafe {
        if (*s).value.member != id {
            (*s).film_frame = 0;
            (*s).film_paused = false;
            (*s).flash_variant = 0;
            (*s).flash_clock = 0;
            (*s).flash_phase = 0.0;
            (*s).flash_settings = 0;
        }
        (*s).value.member = id;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_field_find(
    m: *const dg_member_t,
    name: *const c_char,
) -> *const dg_flash_field_t {
    unsafe {
        if m.is_null() || name.is_null() || *name == 0 {
            return core::ptr::null();
        }
        for i in 0..(*m).flash_field_count as usize {
            let f = (*m).flash_fields.add(i);
            if cstr_eq_ci_ptr((*f).name, name) {
                return f;
            }
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_style_advance(style: *const dg_text_style_t, cp: c_uint) -> c_uint {
    unsafe {
        if !style.is_null()
            && !(*style).advances.is_null()
            && cp >= 32
            && cp - 32 < (*style).advance_count
        {
            let adv = *(*style).advances.add((cp - 32) as usize);
            if adv != 0 {
                return u32::from(adv);
            }
        }
        if !style.is_null() {
            (u32::from((*style).size) + 1) / 2
        } else {
            6
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_field_wrap(
    f: *const dg_flash_field_t,
    mut size: c_uint,
    text: *const c_char,
    width: c_int,
    out: *mut c_char,
    capacity: c_uint,
) -> c_uint {
    unsafe {
        let style = (*f).style;
        let base = if !style.is_null() && (*style).size != 0 {
            u32::from((*style).size)
        } else {
            12
        };
        if size == 0 {
            size = base;
        }
        let mut inner = width - i32::from((*f).margin_left) - i32::from((*f).margin_right) - 4;
        if inner < 1 {
            inner = 1;
        }
        let mut lines: u32 = 1;
        let mut used: usize = 0;
        let mut line_start: usize = 0;
        let mut break_out: usize = 0;
        let mut pen: i32 = i32::from((*f).indent);
        let mut pen_break: i32 = 0;
        let bytes = cstr_bytes(text);
        let cap = capacity as usize;
        let mut pos = 0usize;
        while pos < bytes.len() && used + 8 < cap {
            let at = pos;
            let cp = dg_utf8_next(bytes, &mut pos);
            if cp == u32::from(b'\r') || cp == u32::from(b'\n') {
                if cp == u32::from(b'\r') && pos < bytes.len() && bytes[pos] == b'\n' {
                    pos += 1;
                }
                *out.add(used) = b'\n' as c_char;
                used += 1;
                lines += 1;
                pen = 0;
                break_out = 0;
                line_start = used;
                continue;
            }
            let advance = (dg_style_advance(style, cp) * size / base) as i32;
            if (*f).word_wrap != 0
                && cp != u32::from(b' ')
                && pen + advance > inner
                && break_out > line_start
            {
                *out.add(break_out) = b'\n' as c_char;
                lines += 1;
                pen -= pen_break;
                line_start = break_out + 1;
                break_out = 0;
                pen_break = 0;
            }
            if cp == u32::from(b' ') {
                break_out = used;
                pen_break = pen + advance;
            }
            let mut k = at;
            while k < pos && used + 1 < cap {
                *out.add(used) = bytes[k] as c_char;
                used += 1;
                k += 1;
            }
            pen += advance;
        }
        if cap > 0 {
            *out.add(used) = 0;
        }
        let line_height = size + if (*f).leading < 0 { 0 } else { (*f).leading as u32 };
        lines * line_height
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_error(
    d: *mut dg_runtime_t,
    operation: *const c_char,
    name: *const c_char,
) {
    unsafe {
        let mut text = [0 as c_char; 100];
        format_op_name(&mut text, operation, name);
        lv_fail((*d).values, text.as_ptr());
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_script_error(
    d: *mut dg_runtime_t,
    operation: *const c_char,
    name: *const c_char,
) {
    unsafe {
        let mut text = [0 as c_char; 100];
        format_op_name(&mut text, operation, name);
        lv_script_fail((*d).values, text.as_ptr());
    }
}

unsafe fn recover_script_error(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let r = (*d).values;
        if !(*r).failed || !(*r).script_error {
            return false;
        }
        let mut text = [0 as c_char; 192];
        let err = cstr_bytes((*r).error.as_ptr());
        let mut tbuf = Vec::with_capacity(13 + err.len());
        tbuf.extend_from_slice(b"SCRIPT_ERROR ");
        tbuf.extend_from_slice(err);
        write_c_buf(&mut text, &tbuf);

        let mut chain_bytes = Vec::with_capacity(192);
        chain_bytes.extend_from_slice(b"CALL_CHAIN");
        let mut i = (*r).depth;
        while i > 0 && chain_bytes.len() + 48 < 192 {
            i -= 1;
            let f = &(*r).frames[i as usize];
            let mname = if !f.movie.is_null() {
                cstr_bytes((*f.movie).name)
            } else {
                b"?"
            };
            let hname = if !f.handler.is_null() {
                cstr_bytes((*f.handler).name)
            } else {
                b"?"
            };
            chain_bytes.push(b' ');
            chain_bytes.extend_from_slice(&mname[..mname.len().min(20)]);
            chain_bytes.push(b':');
            chain_bytes.extend_from_slice(&hname[..hname.len().min(20)]);
            chain_bytes.push(b':');
            chain_bytes.extend_from_slice(f.line.to_string().as_bytes());
        }
        let mut chain = [0 as c_char; 192];
        write_c_buf(&mut chain, &chain_bytes);

        if !lv_recover_script(r) {
            return false;
        }
        if let Some(trace) = (*d).platform.trace {
            trace((*d).context, text.as_ptr());
            trace((*d).context, chain.as_ptr());
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_set_position(
    d: *mut dg_runtime_t,
    s: *mut dg_sprite_t,
    mut x: c_int,
    mut y: c_int,
) {
    unsafe {
        if dg_p_cap_constraints(&(*d).profile)
            && (*s).constraint > 0
            && ((*s).constraint as u32) < dg_p_sprite_limit(&(*d).profile)
        {
            let mut l = 0;
            let mut t = 0;
            let mut r = 0;
            let mut b = 0;
            dg_bounds(d, (*s).constraint as u32, &mut l, &mut t, &mut r, &mut b);
            x = if x < l { l } else if x > r { r } else { x };
            y = if y < t { t } else if y > b { b } else { y };
        }
        (*s).value.x = x as i16;
        (*s).value.y = y as i16;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_key(
    d: *mut dg_runtime_t,
    code: c_uint,
    character: c_uint,
    down: bool,
) {
    unsafe {
        if code >= 128 || character > 255 {
            dg_error(d, c"keyboard input".as_ptr(), c"out of range".as_ptr());
            return;
        }
        let bit = 1u32 << (code & 31);
        let held = ((*d).keys_down[(code >> 5) as usize] & bit) != 0;
        if held == down {
            return;
        }
        let mut routed = false;
        if dg_p_d10(&(*d).profile) {
            routed = window_key(d, code, character, down);
            if !routed {
                routed = linked_key(d, code, character, down);
            }
            if !routed {
                let ch = if down {
                    character
                } else {
                    u32::from((*d).key_chars[code as usize])
                };
                dg_flash_key(d, code, ch, down);
            }
        }
        if !routed {
            if (*d).key_count == 32 {
                dg_error(d, c"keyboard input".as_ptr(), c"event queue full".as_ptr());
                return;
            }
            let index = (((*d).key_first + (*d).key_count) % 32) as usize;
            (*d).key_count += 1;
            (*d).key_events[index].code = code as u8;
            (*d).key_events[index].character = if down {
                character as u8
            } else {
                (*d).key_chars[code as usize]
            };
            (*d).key_events[index].down = down;
        }
        if dg_p_d10(&(*d).profile) && down {
            (*d).last_input_tick = (*d).ticks;
        }
        if down {
            (*d).keys_down[(code >> 5) as usize] |= bit;
            (*d).key_chars[code as usize] = character as u8;
        } else {
            (*d).keys_down[(code >> 5) as usize] &= !bit;
            (*d).key_chars[code as usize] = 0;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_loaded(d: *mut dg_runtime_t, file: c_uint) -> *const dg_movie_t {
    unsafe {
        for i in 0..(*d).loaded_count as usize {
            if u32::from((*(*d).loaded[i]).id) == file {
                return (*d).loaded[i];
            }
        }
        if dg_p_d10(&(*d).profile) {
            let mut host: *const dg_runtime_t = d;
            while !(*host).linked_parent.is_null() || !(*host).window_parent.is_null() {
                host = if !(*host).linked_parent.is_null() {
                    (*host).linked_parent
                } else {
                    (*host).window_parent
                };
            }
            if !(*host).window_runtime.is_null() {
                let found = linked_loaded((*host).window_runtime, file, core::ptr::null());
                if !found.is_null() {
                    return found;
                }
            }
            return linked_loaded(host, file, core::ptr::null());
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member(d: *mut dg_runtime_t, id: u32) -> *const dg_member_t {
    unsafe {
        if id == 0 {
            return core::ptr::null();
        }
        if (*d).dynamic_count != 0 && dg_p_extended(&(*d).profile) {
            for i in 0..(*d).dynamic_count as usize {
                if (*d).dynamic_members[i].member.id == id {
                    let member = &(*d).dynamic_members[i].member;
                    return if member.type_ == 0 { core::ptr::null() } else { member };
                }
            }
        }
        packaged_member(d, id)
    }
}

pub(super) unsafe fn packaged_member(d: *mut dg_runtime_t, id: u32) -> *const dg_member_t {
    unsafe {
        if (*d).member_cache_movie != (*d).movie
            || (*d).member_cache_window != (*d).window_runtime
            || (*d).member_cache_loaded != (*d).loaded_count
            || (*d).member_cache_linked != (*d).linked_next_instance
        {
            (*d).member_cache_id = [0; 64];
            (*d).member_cache_movie = (*d).movie;
            (*d).member_cache_window = (*d).window_runtime;
            (*d).member_cache_loaded = (*d).loaded_count;
            (*d).member_cache_linked = (*d).linked_next_instance;
        }
        let slot = (((id ^ (id >> 16)).wrapping_mul(2654435761u32)) >> 26) as usize;
        if (*d).member_cache_id[slot] == id {
            return (*d).member_cache_ptr[slot];
        }
        let movie = dg_loaded(d, dg_id_file(id));
        let mut found: *const dg_member_t = core::ptr::null();
        if !movie.is_null() {
            let mut first = 0u32;
            let mut end = u32::from((*movie).member_count);
            while first < end {
                let middle = first + (end - first) / 2;
                let m = (*movie).members.add(middle as usize);
                let key = (*m).id;
                if key == id {
                    found = m;
                    break;
                }
                if key < id {
                    first = middle + 1;
                } else {
                    end = middle;
                }
            }
        }
        if !found.is_null() {
            (*d).member_cache_id[slot] = id;
            (*d).member_cache_ptr[slot] = found;
        }
        found
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member_looping(d: *mut dg_runtime_t, m: *const dg_member_t) -> bool {
    unsafe {
        for i in 0..(*d).loop_count as usize {
            if (*d).loop_members[i] == (*m).id {
                return (*d).loop_values[i];
            }
        }
        if (dg_p_d5(&(*d).profile) || dg_p_d10(&(*d).profile)) && dg_is_video(m) {
            return ((*m).video_flags & 16) != 0;
        }
        if (*m).type_ == 2 {
            (*m).film_loop != 0
        } else {
            (*m).looping != 0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sound_host(mut d: *mut dg_runtime_t) -> *mut dg_runtime_t {
    unsafe {
        while !(*d).linked_parent.is_null() || !(*d).window_parent.is_null() {
            d = if !(*d).linked_parent.is_null() {
                (*d).linked_parent
            } else {
                (*d).window_parent
            };
        }
        d
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_play_member(
    d: *mut dg_runtime_t,
    channel: c_uint,
    m: *const dg_member_t,
) {
    unsafe {
        let ch = channel as usize;
        (*d).sound_paused[ch] = false;
        if dg_p_d10(&(*d).profile)
            && !dg_p_d85(&(*d).profile)
            && !m.is_null()
            && (*m).type_ == 6
            && (*m).source_xtra == 0
            && ((*m).asset.is_null() || *(*m).asset == 0)
        {
            let path = dg_sound_member_file(d, m);
            if !path.is_null() && *path != 0 {
                dg_play_stream_path(d, channel, path);
                return;
            }
        }
        let Some(sound_fn) = (*d).platform.sound else {
            return;
        };
        if dg_p_d10(&(*d).profile) {
            (*dg_sound_host(d)).linked_sound_owner[ch] = if !m.is_null() {
                d
            } else {
                core::ptr::null_mut()
            };
        }
        if dg_p_modern(&(*d).profile) && !m.is_null() {
            let mut effective = *m;
            effective.looping = if dg_member_looping(d, m) { 1 } else { 0 };
            if effective.looping != 0 && effective.loop_end <= effective.loop_start {
                effective.loop_start = 0;
                effective.loop_end = effective.samples;
            }
            sound_fn((*d).context, channel, &effective);
            return;
        }
        sound_fn((*d).context, channel, m);
    }
}

unsafe fn d10_score_sounds(d: *mut dg_runtime_t) {
    unsafe {
        for ch in 0..2usize {
            let owner = (*dg_sound_host(d)).linked_sound_owner[ch];
            if (*d).sound_puppet[ch] || (!owner.is_null() && owner != d && (*owner).sound_puppet[ch])
            {
                continue;
            }
            let mut id = (*d).score[if ch != 0 { 3 } else { 4 }].member;
            let mut selected = 0u32;
            let mut pose = 0u32;
            let mut instance = 0u32;
            let limit_words = dg_p_sprite_limit(&(*d).profile).div_ceil(32) as usize;
            let mut w = limit_words;
            while id == 0 && w > 0 {
                w -= 1;
                let mut bits = (*d).film_channels[w];
                while id == 0 && bits != 0 {
                    let bit = 31 - bits.leading_zeros();
                    bits &= !(1u32 << bit);
                    let i = w * 32 + bit as usize;
                    if i == 0 || i >= DG_SPRITES as usize {
                        continue;
                    }
                    let s = &(*d).sprites[i];
                    let m = (*d).film_loop_member[i];
                    if s.value.type_ != 0 && !m.is_null() {
                        id = dg_film_sound(d, i as u32, ch as u32, &mut pose, &mut instance);
                        if id != 0 {
                            selected = i as u32;
                        }
                    }
                }
            }
            let restart = selected != 0
                && selected == u32::from((*d).film_sound_sprite[ch])
                && (instance != (*d).film_sound_instance[ch]
                    || pose < u32::from((*d).film_sound_pose[ch]));
            (*d).film_sound_sprite[ch] = selected as u16;
            (*d).film_sound_pose[ch] = pose as u16;
            (*d).film_sound_instance[ch] = instance;
            if id == (*d).sounds[ch] && !restart {
                continue;
            }
            let m = dg_member(d, id);
            if id != 0 && (m.is_null() || (*m).type_ != 6) {
                if selected != 0 || !m.is_null() {
                    dg_error(
                        d,
                        c"score/film sound missing".as_ptr(),
                        (*(*(*d).movie).code).name,
                    );
                    return;
                }
                if let Some(trace) = (*d).platform.trace {
                    trace((*d).context, c"SCORE_SOUND_EMPTY".as_ptr());
                }
            }
            (*d).sounds[ch] = id;
            (*d).sound_serial[ch] = (*d).sound_serial[ch].wrapping_add(1);
            if id != 0 || owner.is_null() || owner == d {
                dg_play_member(d, ch as u32, m);
            }
        }
    }
}

// Director 8.5.1r104 uses a 16-bit library field. Ordinary references
// abbreviate the first library, sprite cursor lists retain it explicitly.
pub(super) fn member_number(profile: &dg_profile_t, cast: u32, id: u32) -> u32 {
    let library = if dg_p_d85(profile) && cast > 1 {
        cast << 16
    } else {
        cast.saturating_sub(1) << 17
    };
    library | (id & 0xffff)
}

// Unlike castNum, memberNum only changes the slot within the current
// library in D8.5, even when assigned a fully qualified member number.
pub(super) unsafe fn member_num_args(
    d: *mut dg_runtime_t,
    current: u32,
    value: lv_t,
) -> (lv_t, lv_t) {
    unsafe {
        let n = lv_integer((*d).values, value);
        let slot = if dg_p_d85(&(*d).profile) && n >= 0 {
            lv_num(f64::from(n & 0xffff))
        } else if n >= 131072 {
            return (value, 0);
        } else {
            value
        };
        let cast = if current == 0 { 1 } else { dg_member_cast(d, current) };
        (slot, lv_num(f64::from(cast)))
    }
}

unsafe fn reference_id(d: *mut dg_runtime_t, cast: u32, member: u32) -> u32 {
    unsafe {
        if member == 0 {
            return 0;
        }
        if cast == 0 || cast > u32::from((*(*d).movie).cast_count) || member > 65535 {
            dg_error(d, c"invalid cast".as_ptr(), c"reference".as_ptr());
            return 0;
        }
        let lib = &*(*(*d).movie).casts.add((cast - 1) as usize);
        if dg_p_d10(&(*d).profile) {
            let swap = d10_cast_target(d, lib.name);
            if !swap.is_null() {
                return dg_id(u32::from((*swap).id), 1, member);
            }
        }
        dg_id(u32::from(lib.file), u32::from(lib.cast), member)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member_cast(d: *mut dg_runtime_t, id: u32) -> c_uint {
    unsafe {
        let mv = &*(*d).movie;
        for c in 0..mv.cast_count as usize {
            let cast = &*mv.casts.add(c);
            if dg_p_d10(&(*d).profile) {
                let swap = d10_cast_target(d, cast.name);
                if !swap.is_null() {
                    if u32::from((*swap).id) == dg_id_file(id) && dg_id_cast(id) == 1 {
                        return (c + 1) as u32;
                    }
                    continue;
                }
            }
            if u32::from(cast.file) == dg_id_file(id) && u32::from(cast.cast) == dg_id_cast(id) {
                return (c + 1) as u32;
            }
        }
        0
    }
}

#[derive(Default, Clone, Copy)]
struct MemberOverrides {
    shape_kind: Option<u16>,
    line_direction: Option<u8>,
    direct_to_stage: Option<bool>,
    trim_whitespace: Option<bool>,
    sound_enabled: Option<bool>,
    scripts_enabled: Option<bool>,
}

static MEMBER_OVERRIDE_COUNT: AtomicUsize = AtomicUsize::new(0);

fn member_overrides() -> &'static Mutex<HashMap<(usize, u32), MemberOverrides>> {
    static MAP: OnceLock<Mutex<HashMap<(usize, u32), MemberOverrides>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn dg_member_overrides_clear(d: *const dg_runtime_t) {
    if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) == 0 {
        return;
    }
    let key_d = d as usize;
    if let Ok(mut map) = member_overrides().lock() {
        map.retain(|&(rt, _), _| rt != key_d);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

pub(crate) unsafe fn dg_member_shape_kind(
    d: *const dg_runtime_t,
    m: *const dg_member_t,
) -> c_uint {
    unsafe {
        if m.is_null() {
            return 1;
        }
        if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) != 0
            && let Ok(map) = member_overrides().lock()
            && let Some(ov) = map.get(&(d as usize, (*m).id))
            && let Some(kind) = ov.shape_kind
        {
            return u32::from(kind);
        }
        u32::from((*m).shape)
    }
}

pub(crate) unsafe fn dg_member_line_direction(
    d: *const dg_runtime_t,
    m: *const dg_member_t,
) -> u8 {
    unsafe {
        if m.is_null() {
            return 0;
        }
        if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) != 0
            && let Ok(map) = member_overrides().lock()
            && let Some(ov) = map.get(&(d as usize, (*m).id))
            && let Some(dir) = ov.line_direction
        {
            return dir;
        }
        (*m).line_direction
    }
}

pub(crate) fn dg_member_set_shape_kind(d: *const dg_runtime_t, id: u32, kind: u16) {
    if let Ok(mut map) = member_overrides().lock() {
        map.entry((d as usize, id)).or_default().shape_kind = Some(kind);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

pub(crate) fn dg_member_set_line_direction(d: *const dg_runtime_t, id: u32, dir: u8) {
    if let Ok(mut map) = member_overrides().lock() {
        map.entry((d as usize, id)).or_default().line_direction = Some(dir);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

pub(crate) fn dg_member_direct_to_stage(d: *const dg_runtime_t, id: u32) -> bool {
    if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) != 0
        && let Ok(map) = member_overrides().lock()
        && let Some(ov) = map.get(&(d as usize, id))
        && let Some(v) = ov.direct_to_stage
    {
        return v;
    }
    false
}

pub(crate) fn dg_member_set_direct_to_stage(d: *const dg_runtime_t, id: u32, v: bool) {
    if let Ok(mut map) = member_overrides().lock() {
        map.entry((d as usize, id)).or_default().direct_to_stage = Some(v);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

pub(crate) fn dg_member_trim_whitespace(d: *const dg_runtime_t, id: u32) -> bool {
    if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) != 0
        && let Ok(map) = member_overrides().lock()
        && let Some(ov) = map.get(&(d as usize, id))
        && let Some(v) = ov.trim_whitespace
    {
        return v;
    }
    true
}

pub(crate) fn dg_member_set_trim_whitespace(d: *const dg_runtime_t, id: u32, v: bool) {
    if let Ok(mut map) = member_overrides().lock() {
        map.entry((d as usize, id)).or_default().trim_whitespace = Some(v);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

pub(crate) fn dg_member_sound_enabled(d: *const dg_runtime_t, id: u32) -> bool {
    if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) != 0
        && let Ok(map) = member_overrides().lock()
        && let Some(ov) = map.get(&(d as usize, id))
        && let Some(v) = ov.sound_enabled
    {
        return v;
    }
    true
}

pub(crate) fn dg_member_set_sound_enabled(d: *const dg_runtime_t, id: u32, v: bool) {
    if let Ok(mut map) = member_overrides().lock() {
        map.entry((d as usize, id)).or_default().sound_enabled = Some(v);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

pub(crate) unsafe fn dg_member_scripts_enabled(
    d: *const dg_runtime_t,
    id: u32,
    m: *const dg_member_t,
) -> bool {
    unsafe {
        if MEMBER_OVERRIDE_COUNT.load(Ordering::Relaxed) != 0
            && let Ok(map) = member_overrides().lock()
            && let Some(ov) = map.get(&(d as usize, id))
            && let Some(v) = ov.scripts_enabled
        {
            return v;
        }
        !m.is_null() && ((*m).linked_flags & 1) != 0
    }
}

pub(crate) fn dg_member_set_scripts_enabled(d: *const dg_runtime_t, id: u32, v: bool) {
    if let Ok(mut map) = member_overrides().lock() {
        map.entry((d as usize, id)).or_default().scripts_enabled = Some(v);
        MEMBER_OVERRIDE_COUNT.store(map.len(), Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member_pattern(
    d: *const dg_runtime_t,
    m: *const dg_member_t,
) -> c_uint {
    unsafe {
        if m.is_null() {
            return 1;
        }
        for i in 0..(*d).field_count as usize {
            if (*d).field_members[i] == (*m).id && (*d).field_patterns[i] != 0 {
                return u32::from((*d).field_patterns[i]);
            }
        }
        u32::from((*m).pattern)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_shape_texture(
    d: *const dg_runtime_t,
    m: *const dg_member_t,
    pattern: c_uint,
) -> *const c_char {
    unsafe {
        if m.is_null() || !(57..=64).contains(&pattern) {
            return core::ptr::null();
        }
        if dg_p_modern(&(*d).profile) {
            let owner = dg_loaded(d as *mut dg_runtime_t, dg_id_file((*m).id));
            if !owner.is_null() {
                let cast = dg_id_cast((*m).id);
                if cast != 0 && cast <= u32::from((*owner).cast_count) {
                    let sp = (*(*owner).casts.add((cast - 1) as usize)).shape_patterns;
                    if !sp.is_null() {
                        return *sp.add((pattern - 57) as usize);
                    }
                }
            }
        }
        if pattern == u32::from((*m).pattern) {
            (*m).asset
        } else {
            core::ptr::null()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_palette_command(
    d: *mut dg_runtime_t,
    id: u32,
    score_command: bool,
) -> bool {
    unsafe {
        if id == 0 {
            return true;
        }
        let number = (id & 65535) as u16 as i16 as i32;
        if number == -3 {
            for i in 0..256u32 {
                (*d).active_palette[i as usize] = (255 - i) * 0x010101;
            }
            (*d).palette_active = true;
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            return true;
        }
        if number == -1 || number == -102 {
            dg_system_palette(&mut (*d).active_palette, number == -102);
            (*d).palette_active = true;
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            return true;
        }
        let member = dg_member(d, id);
        if !member.is_null()
            && (*member).type_ == 4
            && (*member).palette_count == 256
            && !(*member).palette.is_null()
        {
            core::ptr::copy_nonoverlapping(
                (*member).palette,
                (*d).active_palette.as_mut_ptr(),
                256,
            );
            (*d).palette_active = true;
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            return true;
        }
        if score_command && number > 0 && (member.is_null() || (*member).type_ != 4) {
            if let Some(trace) = (*d).platform.trace {
                let mname = cstr_bytes((*(*(*d).movie).code).name);
                let reason: &[u8] = if !member.is_null() {
                    b"not-palette"
                } else {
                    b"missing"
                };
                let mut msg = Vec::with_capacity(128);
                msg.extend_from_slice(b"SCORE_PALETTE_UNAVAILABLE movie=");
                msg.extend_from_slice(mname);
                msg.extend_from_slice(
                    format!(" frame={} member={} reason=", (*d).frame, id).as_bytes(),
                );
                msg.extend_from_slice(reason);
                let mut buf = [0 as c_char; 256];
                write_c_buf(&mut buf, &msg);
                trace((*d).context, buf.as_ptr());
            }
            return true;
        }
        dg_error(
            d,
            c"unsupported score palette".as_ptr(),
            (*(*(*d).movie).code).name,
        );
        false
    }
}

unsafe extern "C" fn format_reference(
    r: *mut lv_runtime_t,
    value: lv_t,
    out: *mut c_char,
    capacity: usize,
) -> bool {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let ty = lv_type(value);
        let text = if ty == LV_CASTLIB {
            format!("castLib {}", lv_id(value))
        } else if ty == LV_MEMBER || ty == LV_FIELD {
            let id = lv_id(value) as u32;
            format!("member {} of castLib {}", id & 65535, dg_member_cast(d, id))
        } else {
            return false;
        };
        let bytes = text.as_bytes();
        if capacity > 0 {
            let dst = core::slice::from_raw_parts_mut(out, capacity);
            write_c_buf(dst, bytes);
        }
        if bytes.len() >= capacity {
            lv_fail(r, c"reference string capacity".as_ptr());
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_resolve_script(
    r: *mut lv_runtime_t,
    script: lv_t,
    name: *const c_char,
    owner: *mut *const lv_movie_t,
) -> *const lv_handler_t {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        if lv_type(script) == crate::c_abi::LV_WINDOW && !name.is_null() && dg_p_d10(&(*d).profile) {
            if let Some((movie, handler)) = super::linked_windows::window_told_handler(d, name) {
                *owner = movie;
                return handler;
            }
            return core::ptr::null();
        }
        let sid = lv_id(script) as u32;
        let movie = dg_loaded(d, dg_id_file(sid));
        let cast = dg_id_cast(sid);
        if movie.is_null() || cast == 0 || cast > u32::from((*movie).cast_count) {
            return core::ptr::null();
        }
        let cast_name = (*(*movie).casts.add((cast - 1) as usize)).name;
        let member = sid & 65535;
        if !name.is_null() {
            let h = lv_scan((*movie).code, name, member, cast_name);
            if !h.is_null() {
                *owner = (*movie).code;
            }
            return h;
        }
        let code = &*(*movie).code;
        for i in 0..code.count as usize {
            let h = code.handlers.add(i);
            if u32::from((*h).member) == member && cstr_eq_ci_ptr((*h).cast, cast_name) {
                *owner = (*movie).code;
                return h;
            }
        }
        core::ptr::null()
    }
}

unsafe extern "C" fn script_identity(
    r: *mut lv_runtime_t,
    code: *const lv_movie_t,
    handler: *const lv_handler_t,
) -> lv_t {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let mut movie: *const dg_movie_t = core::ptr::null();
        for i in 0..(*d).loaded_count as usize {
            if (*(*d).loaded[i]).code == code {
                movie = (*d).loaded[i];
                break;
            }
        }
        if movie.is_null() && dg_p_d10(&(*d).profile) {
            let mut host: *const dg_runtime_t = d;
            while !(*host).linked_parent.is_null() || !(*host).window_parent.is_null() {
                host = if !(*host).linked_parent.is_null() {
                    (*host).linked_parent
                } else {
                    (*host).window_parent
                };
            }
            movie = linked_loaded(host, 0, code);
            if movie.is_null() && !(*host).window_runtime.is_null() {
                movie = linked_loaded((*host).window_runtime, 0, code);
            }
        }
        if !movie.is_null() {
            for cast in 0..(*movie).cast_count as usize {
                if cstr_eq_ci_ptr((*(*movie).casts.add(cast)).name, (*handler).cast) {
                    return lv_make(
                        LV_SCRIPT,
                        dg_id(
                            u32::from((*movie).id),
                            (cast + 1) as u32,
                            u32::from((*handler).member),
                        ) as i32,
                    );
                }
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member_name_hash(name: *const c_char) -> u32 {
    unsafe { lv_text_hash(name) }
}

unsafe fn indexed_member(
    d: *mut dg_runtime_t,
    file: *const dg_movie_t,
    cast: u32,
    name: *const c_char,
    hash: u32,
) -> u32 {
    unsafe {
        if name.is_null() || *name == 0 {
            return 0;
        }
        if (*file).member_index.is_null() {
            for i in 0..(*file).member_count as usize {
                let m = &*(*file).members.add(i);
                if u32::from(m.cast) == cast && !m.name.is_null() && cstr_eq_ci_ptr(m.name, name)
                    && core::ptr::eq(dg_member(d, m.id), m) {
                    return u32::from(m.number);
                }
            }
            return 0;
        }
        let mut low = 0u32;
        let mut high = u32::from((*file).member_count);
        while low < high {
            let middle = low + (high - low) / 2;
            if (*(*file).member_index.add(middle as usize)).hash < hash {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        let mut i = low as usize;
        let total = (*file).member_count as usize;
        while i < total && (*(*file).member_index.add(i)).hash == hash {
            let idx = (*(*file).member_index.add(i)).member as usize;
            let m = &*(*file).members.add(idx);
            if u32::from(m.cast) == cast && cstr_eq_ci_ptr(m.name, name)
                    && core::ptr::eq(dg_member(d, m.id), m) {
                return u32::from(m.number);
            }
            i += 1;
        }
        0
    }
}

unsafe fn reference_value(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    mut value: lv_t,
    library: lv_t,
) -> lv_t {
    unsafe {
        let ln = lv_name_id(r, kind);
        let d = (*r).context as *mut dg_runtime_t;
        let modern = dg_p_modern(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        if modern && ln == LN_CASTLIB {
            let mut cast: i32 = 0;
            let vtype = lv_type(value);
            if vtype == LV_STRING || vtype == LV_SYMBOL {
                if d10 {
                    cast = d10_castlib_id(d, lv_cstr(r, value));
                } else {
                    let wanted = lv_cstr(r, value);
                    let mv = &*(*d).movie;
                    for c in 0..mv.cast_count as usize {
                        if cstr_eq_ci_ptr(wanted, (*mv.casts.add(c)).name) {
                            cast = (c as i32) + 1;
                            break;
                        }
                    }
                }
            } else {
                cast = lv_integer(r, value);
            }
            return lv_make(LV_CASTLIB, cast);
        }
        let vtype = lv_type(value);
        if vtype == LV_MEMBER || vtype == LV_FIELD || (modern && vtype == LV_SCRIPT) {
            if modern && ln == LN_SCRIPT {
                value = lv_make(LV_SCRIPT, lv_id(value));
            }
            return value;
        }
        let mut cast: u32 = 1;
        let mut member: u32 = 0;
        let ltype = lv_type(library);
        if ltype == LV_STRING || ltype == LV_SYMBOL {
            cast = 0;
            let wanted = lv_cstr(r, library);
            let mv = &*(*d).movie;
            for i in 0..mv.cast_count as usize {
                if cstr_eq_ci_ptr((*mv.casts.add(i)).name, wanted) {
                    cast = (i + 1) as u32;
                }
            }
            if cast == 0 {
                if d10 {
                    let mut window_id: u32 = 0;
                    let window_hit = d10_window_member(d, lv_cstr(r, library), value, &mut window_id);
                    if window_hit == 1 {
                        let rty = if ln == LN_FIELD {
                            LV_FIELD
                        } else if ln == LN_SCRIPT {
                            LV_SCRIPT
                        } else {
                            LV_MEMBER
                        };
                        return lv_make(rty, window_id as i32);
                    }
                    if window_hit == 2 {
                        if ln != LN_SCRIPT {
                            return lv_make(if ln == LN_FIELD { LV_FIELD } else { LV_MEMBER }, 0);
                        }
                        dg_error(d, c"unknown member name".as_ptr(), lv_cstr(r, value));
                        return 0;
                    }
                }
                dg_error(d, c"unknown cast library".as_ptr(), lv_cstr(r, library));
                return 0;
            }
        } else if ltype == LV_CASTLIB {
            if d10 && lv_id(library) >= 256 {
                let window_lib = d10_castlib(d, lv_id(library));
                let mut window_id: u32 = 0;
                let hit = if !window_lib.is_null() {
                    d10_window_member(d, (*window_lib).name, value, &mut window_id)
                } else {
                    0
                };
                if hit == 1 {
                    let rty = if ln == LN_FIELD {
                        LV_FIELD
                    } else if ln == LN_SCRIPT {
                        LV_SCRIPT
                    } else {
                        LV_MEMBER
                    };
                    return lv_make(rty, window_id as i32);
                }
                if hit == 2 && ln != LN_SCRIPT {
                    return lv_make(if ln == LN_FIELD { LV_FIELD } else { LV_MEMBER }, 0);
                }
                dg_error(d, c"unknown cast library".as_ptr(), c"window".as_ptr());
                return 0;
            }
            cast = lv_id(library) as u32;
        } else if ltype != LV_VOID {
            cast = lv_integer(r, library) as u32;
        }
        if vtype == LV_STRING || vtype == LV_SYMBOL {
            let wanted_member = lv_cstr(r, value);
            let wanted_hash = dg_member_name_hash(wanted_member);
            if dg_p_extended(&(*d).profile) && *wanted_member != 0 {
                for i in 0..(*d).dynamic_count as usize {
                    let m = &(*d).dynamic_members[i].member;
                    if m.type_ == 0 || !cstr_eq_ci_ptr(m.name, wanted_member) {
                        continue;
                    }
                    let mv = &*(*d).movie;
                    for k in 0..mv.cast_count as usize {
                        if (ltype == LV_VOID || (k as u32) + 1 == cast)
                            && u32::from((*mv.casts.add(k)).file) == dg_id_file(m.id)
                        {
                            return lv_make(LV_MEMBER, m.id as i32);
                        }
                    }
                }
            }
            if cast == 0 || cast > u32::from((*(*d).movie).cast_count) {
                if d10 && ln != LN_SCRIPT {
                    return lv_make(if ln == LN_FIELD { LV_FIELD } else { LV_MEMBER }, 0);
                }
                dg_error(d, c"invalid cast".as_ptr(), c"name search".as_ptr());
                return 0;
            }
            let lib = &*(*(*d).movie).casts.add((cast - 1) as usize);
            let mut file = dg_loaded(d, u32::from(lib.file));
            let mut lib_cast = u32::from(lib.cast);
            if d10 {
                let swap = d10_cast_target(d, lib.name);
                if !swap.is_null() {
                    file = swap;
                    lib_cast = 1;
                }
            }
            if !file.is_null() {
                member = indexed_member(d, file, lib_cast, wanted_member, wanted_hash);
            }
            if modern && member == 0 && ltype == LV_VOID {
                let cast_count = u32::from((*(*d).movie).cast_count);
                let mut k = 1u32;
                while k <= cast_count && member == 0 {
                    let other = &*(*(*d).movie).casts.add((k - 1) as usize);
                    let mut ofile = dg_loaded(d, u32::from(other.file));
                    let mut other_cast = u32::from(other.cast);
                    if d10 {
                        let swap = d10_cast_target(d, other.name);
                        if !swap.is_null() {
                            ofile = swap;
                            other_cast = 1;
                        }
                    }
                    if !ofile.is_null() {
                        member = indexed_member(d, ofile, other_cast, wanted_member, wanted_hash);
                        if member != 0 {
                            cast = k;
                        }
                    }
                    k += 1;
                }
            }
            if member == 0 {
                if d10 {
                    let mut window_id: u32 = 0;
                    if ltype == LV_VOID
                        && d10_window_member(d, core::ptr::null(), value, &mut window_id) == 1
                    {
                        let rty = if ln == LN_FIELD {
                            LV_FIELD
                        } else if ln == LN_SCRIPT {
                            LV_SCRIPT
                        } else {
                            LV_MEMBER
                        };
                        return lv_make(rty, window_id as i32);
                    }
                }
                if modern && ln != LN_SCRIPT {
                    return lv_make(if ln == LN_FIELD { LV_FIELD } else { LV_MEMBER }, 0);
                }
                dg_error(d, c"unknown member name".as_ptr(), lv_cstr(r, value));
                return 0;
            }
        } else {
            member = lv_integer(r, value) as u32;
            if ltype == LV_VOID {
                if dg_p_d85(&(*d).profile) && member >= 65536 {
                    cast = member >> 16;
                    member &= 0xffff;
                } else if member >= 131072 {
                    cast = 1 + (member >> 17);
                    member &= 131071;
                }
            } else if (*d).profile.version == 1000 && member >= 131072 && 1 + (member >> 17) == cast {
                // A member's packed number can be paired with its own castLibNum.
                member &= 131071;
            }
        }
        let referenced_type = if ln == LN_FIELD {
            LV_FIELD
        } else if modern && ln == LN_SCRIPT {
            LV_SCRIPT
        } else {
            LV_MEMBER
        };
        lv_make(referenced_type, reference_id(d, cast, member) as i32)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_bounds(
    d: *mut dg_runtime_t,
    index: c_uint,
    left: *mut c_int,
    top: *mut c_int,
    right: *mut c_int,
    bottom: *mut c_int,
) {
    unsafe {
        if index == 0 || index >= dg_p_sprite_limit(&(*d).profile) {
            *left = 0;
            *top = 0;
            *right = 0;
            *bottom = 0;
            return;
        }
        dg_sprite_bounds(d, &(*d).sprites[index as usize], left, top, right, bottom);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sprite_rect(
    d: *mut dg_runtime_t,
    s: *const dg_sprite_t,
    left: *mut c_int,
    top: *mut c_int,
    right: *mut c_int,
    bottom: *mut c_int,
) {
    unsafe {
        let mut m = dg_member(d, (*s).value.member);
        let mut resized: dg_member_t;
        if dg_p_d10(&(*d).profile) || dg_p_modern(&(*d).profile) {
            let image = if !m.is_null() {
                dg_member_image(d, (*m).id)
            } else {
                core::ptr::null()
            };
            if !m.is_null() && (*m).type_ == 1 && !image.is_null() {
                resized = *m;
                resized.width = (*image).width as u16;
                resized.height = (*image).height as u16;
                resized.reg_x = (*image).reg_x as i16;
                resized.reg_y = (*image).reg_y as i16;
                m = &resized;
            }
        }
        let mut text_box: dg_member_t;
        if dg_p_cap_text_box(&(*d).profile) {
            let mut text_width = 0u32;
            let mut text_height = 0u32;
            if !m.is_null()
                && dg_text_dimensions(d, (*m).id, false, &mut text_width, &mut text_height)
            {
                text_box = *m;
                text_box.width = text_width as u16;
                text_box.height = text_height as u16;
                m = &text_box;
            }
        }
        let mut width = i32::from((*s).value.width);
        let mut height = i32::from((*s).value.height);
        let mut rx = width / 2;
        let mut ry = height / 2;
        if !m.is_null() {
            rx = i32::from((*m).reg_x);
            ry = i32::from((*m).reg_y);
            let modern = dg_p_modern(&(*d).profile);
            let unstretched_text = modern
                && ((*m).type_ == 3 || (*m).type_ == 7)
                && dg_button_kind(m) == 0
                && ((*s).auto_mask & DG_SIZE) == 0;
            if (!(*s).stretch || unstretched_text)
                && (((*m).width != 0 && (*m).height != 0)
                    || (dg_p_extended(&(*d).profile) && (*m).type_ == 1))
                && (!modern || dg_button_kind(m) == 0)
            {
                width = i32::from((*m).width);
                height = i32::from((*m).height);
            } else {
                if (*m).width != 0 {
                    rx = rx * width / i32::from((*m).width);
                }
                if (*m).height != 0 {
                    ry = ry * height / i32::from((*m).height);
                }
            }
        }
        *left = i32::from((*s).value.x) - rx;
        *top = i32::from((*s).value.y) - ry;
        *right = *left + width;
        *bottom = *top + height;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sprite_quad(
    d: *mut dg_runtime_t,
    s: *const dg_sprite_t,
    q: *mut f32,
) {
    unsafe {
        let sx = f32::from((*s).value.x);
        let sy = f32::from((*s).value.y);
        if dg_p_modern(&(*d).profile) && (*s).custom_quad {
            for i in 0..4usize {
                *q.add(i * 2) = (*s).quad[i * 2] + sx;
                *q.add(i * 2 + 1) = (*s).quad[i * 2 + 1] + sy;
            }
            return;
        }
        let mut l = 0;
        let mut t = 0;
        let mut r = 0;
        let mut b = 0;
        dg_sprite_rect(d, s, &mut l, &mut t, &mut r, &mut b);
        let x = [l as f32, r as f32, r as f32, l as f32];
        let y = [t as f32, t as f32, b as f32, b as f32];
        if dg_p_modern(&(*d).profile) {
            let radians = ((*s).value.rotation as f32) * (PI_F32 / 18000.0f32);
            let cs = radians.cos();
            let sn = radians.sin();
            let shear = (((*s).value.skew as f32) * (PI_F32 / 18000.0f32)).tan();
            for i in 0..4usize {
                let mut xx = x[i] - sx;
                let mut yy = y[i] - sy;
                if (*s).flip_h {
                    xx = -xx;
                }
                if (*s).flip_v {
                    yy = -yy;
                }
                xx += shear * yy;
                *q.add(2 * i) = sx + cs * xx - sn * yy;
                *q.add(2 * i + 1) = sy + sn * xx + cs * yy;
            }
        } else {
            for i in 0..4usize {
                *q.add(2 * i) = x[i];
                *q.add(2 * i + 1) = y[i];
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_quad_uv(
    q: *const f32,
    x: f32,
    y: f32,
    u: *mut f32,
    v: *mut f32,
) -> bool {
    unsafe {
        let q = core::slice::from_raw_parts(q, 8);
        let bx = q[2] - q[0];
        let by = q[3] - q[1];
        let cx = q[6] - q[0];
        let cy = q[7] - q[1];
        let ex = q[0] - q[2] + q[4] - q[6];
        let ey = q[1] - q[3] + q[5] - q[7];
        let mut determinant = bx * cy - by * cx;
        if determinant.abs() < 0.0001f32 {
            return false;
        }
        *u = ((x - q[0]) * cy - (y - q[1]) * cx) / determinant;
        *v = (bx * (y - q[1]) - by * (x - q[0])) / determinant;
        if ex != 0.0 || ey != 0.0 {
            for _ in 0..6 {
                let uu = *u;
                let vv = *v;
                let px = q[0] + bx * uu + cx * vv + ex * uu * vv - x;
                let py = q[1] + by * uu + cy * vv + ey * uu * vv - y;
                let ux = bx + ex * vv;
                let uy = by + ey * vv;
                let vx = cx + ex * uu;
                let vy = cy + ey * uu;
                determinant = ux * vy - uy * vx;
                if determinant.abs() < 0.0001f32 {
                    return false;
                }
                *u -= (px * vy - py * vx) / determinant;
                *v -= (ux * py - uy * px) / determinant;
            }
        }
        *u >= 0.0 && *u < 1.0 && *v >= 0.0 && *v < 1.0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sprite_bounds(
    d: *mut dg_runtime_t,
    s: *const dg_sprite_t,
    left: *mut c_int,
    top: *mut c_int,
    right: *mut c_int,
    bottom: *mut c_int,
) {
    unsafe {
        if dg_p_modern(&(*d).profile)
            && ((*s).value.rotation != 0
                || (*s).value.skew != 0
                || (*s).flip_h
                || (*s).flip_v
                || (*s).custom_quad)
        {
            let mut q = [0.0f32; 8];
            dg_sprite_quad(d, s, q.as_mut_ptr());
            let mut l = q[0];
            let mut t = q[1];
            let mut r = q[0];
            let mut b = q[1];
            for i in 1..4usize {
                if q[2 * i] < l {
                    l = q[2 * i];
                }
                if q[2 * i] > r {
                    r = q[2 * i];
                }
                if q[2 * i + 1] < t {
                    t = q[2 * i + 1];
                }
                if q[2 * i + 1] > b {
                    b = q[2 * i + 1];
                }
            }
            *left = (l + 0.0001f32).floor() as c_int;
            *top = (t + 0.0001f32).floor() as c_int;
            *right = (r - 0.0001f32).ceil() as c_int;
            *bottom = (b - 0.0001f32).ceil() as c_int;
            return;
        }
        dg_sprite_rect(d, s, left, top, right, bottom);
    }
}

unsafe fn draw_after(d: *const dg_runtime_t, left: u32, right: u32) -> bool {
    unsafe {
        if dg_p_d10(&(*d).profile) {
            let a = ((*d).flash_direct_channels[(left >> 5) as usize] & (1u32 << (left & 31))) != 0;
            let b =
                ((*d).flash_direct_channels[(right >> 5) as usize] & (1u32 << (right & 31))) != 0;
            if a != b {
                return a;
            }
        }
        (*d).sprites[left as usize].value.loc_z > (*d).sprites[right as usize].value.loc_z
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_draw_order(d: *mut dg_runtime_t, out: *mut *const u16) -> c_uint {
    unsafe {
        *out = (*d).order_cache.as_ptr();
        if (*d).order_valid && (*d).order_cached == (*d).order_serial {
            return (*d).order_count;
        }
        let mut count = 0usize;
        (*d).order_valid = true;
        (*d).order_cached = (*d).order_serial;
        let limit = dg_p_sprite_limit(&(*d).profile);
        let modern = dg_p_modern(&(*d).profile);
        if modern && (*d).trail_count == 0 {
            for word in 0..limit.div_ceil(32) {
                let bits = (*d).active_sprites[word as usize];
                if bits == 0 {
                    continue;
                }
                let base = word * 32;
                let last = (base + 32).min(limit);
                let start = if base != 0 { base } else { 1 };
                for i in start..last {
                    if (bits & (1u32 << (i & 31))) == 0 || (*d).sprites[i as usize].value.type_ == 0
                    {
                        continue;
                    }
                    let mut at = count;
                    while at > 0 && draw_after(d, u32::from((*d).order_cache[at - 1]), i) {
                        (*d).order_cache[at] = (*d).order_cache[at - 1];
                        at -= 1;
                    }
                    (*d).order_cache[at] = i as u16;
                    count += 1;
                }
            }
            (*d).order_count = count as u32;
            return count as u32;
        }
        for i in 1..limit {
            let mut at = count;
            if modern {
                if (*d).sprites[i as usize].value.type_ == 0 && (*d).trail_count == 0 {
                    continue;
                }
                while at > 0 && draw_after(d, u32::from((*d).order_cache[at - 1]), i) {
                    (*d).order_cache[at] = (*d).order_cache[at - 1];
                    at -= 1;
                }
            }
            (*d).order_cache[at] = i as u16;
            count += 1;
        }
        (*d).order_count = count as u32;
        count as u32
    }
}

unsafe fn picture_changed(d: *mut dg_runtime_t, a: *const dg_sprite_t, b: *const dg_sprite_t) -> bool {
    unsafe {
        let ar = &*a;
        let br = &*b;
        if dg_p_modern(&(*d).profile) {
            if ar.custom_quad != br.custom_quad || (ar.custom_quad && ar.quad.map(f32::to_bits) != br.quad.map(f32::to_bits)) {
                return true;
            }
            if ar.value.rotation != br.value.rotation
                || ar.value.skew != br.value.skew
                || ar.value.loc_z != br.value.loc_z
                || ar.flip_h != br.flip_h
                || ar.flip_v != br.flip_v
                || ar.value.fore_rgb != br.value.fore_rgb
                || ar.value.back_rgb != br.value.back_rgb
            {
                return true;
            }
        }
        if ar.visible != br.visible
            || ar.stretch != br.stretch
            || ar.value.member != br.value.member
            || ar.value.x != br.value.x
            || ar.value.y != br.value.y
            || ar.value.width != br.value.width
            || ar.value.height != br.value.height
            || dg_sprite_opacity(&*d, ar) != dg_sprite_opacity(&*d, br)
            || ar.value.type_ != br.value.type_
            || ar.value.ink != br.value.ink
            || ar.value.fore != br.value.fore
            || ar.value.back != br.value.back
            || (ar.value.thickness & 15) != (br.value.thickness & 15)
        {
            return true;
        }
        if dg_p_d10(&(*d).profile) && ar.film_instance != 0 {
            let m = dg_member(d, ar.value.member);
            if !m.is_null()
                && (*m).type_ == 2
                && (*m).source_xtra == 0
                && (!(*m).film_tracks.is_null() || !(*m).film_frames.is_null())
            {
                return film_picture_changed(d, a);
            }
        }
        if ar.film_frame == br.film_frame {
            return false;
        }
        let m = dg_member(d, ar.value.member);
        dg_film_pose(m, a) != dg_film_pose(m, b)
    }
}

unsafe fn overlaps(d: *mut dg_runtime_t, a: *const dg_sprite_t, b: *const dg_sprite_t) -> bool {
    unsafe {
        let (mut l, mut t, mut r, mut bb) = (0, 0, 0, 0);
        let (mut ll, mut tt, mut rr, mut bbb) = (0, 0, 0, 0);
        dg_sprite_bounds(d, a, &mut l, &mut t, &mut r, &mut bb);
        dg_sprite_bounds(d, b, &mut ll, &mut tt, &mut rr, &mut bbb);
        l < rr && ll < r && t < bbb && tt < bb
    }
}

unsafe fn film_channel_changed(d: *mut dg_runtime_t, i: u32) {
    unsafe {
        let idx = i as usize;
        let s = &mut (*d).sprites[idx] as *mut dg_sprite_t;
        if (*s).value.member == (*d).film_member[idx] {
            return;
        }
        if dg_p_d10(&(*d).profile) {
            dg_film_reset(d, i);
            let mut n = 0usize;
            while n < (*d).film_child_count as usize {
                if u32::from((*d).film_children[n].parent) == i {
                    (*d).film_child_count -= 1;
                    (*d).film_children[n] = (*d).film_children[(*d).film_child_count as usize];
                } else {
                    n += 1;
                }
            }
            (*s).flash_variant = 0;
            (*s).flash_clock = 0;
            (*s).flash_phase = 0.0;
        }
        (*d).film_member[idx] = (*s).value.member;
        let m = dg_member(d, (*s).value.member);
        let is_loop = !m.is_null() && (*m).type_ == 2 && (*m).film_count != 0;
        (*d).film_loop_channel[idx] = u8::from(is_loop);
        (*d).film_loop_member[idx] = if is_loop { m } else { core::ptr::null() };
        let bit = 1u32 << (i & 31);
        let word = (i >> 5) as usize;
        if dg_p_d10(&(*d).profile) {
            if !m.is_null() && (*m).source_xtra == 1 && (*m).flash_rate != 0 {
                (*s).film_paused = dg_flash_initial_paused(d, m);
            }
            dg_film_stop_action(m, s);
            if !m.is_null() && (*m).type_ == 9 {
                (*d).linked_channels[word] |= bit;
            } else {
                (*d).linked_channels[word] &= !bit;
            }
            if !m.is_null() && (*m).source_xtra == 1 && (*m).flash_direct_to_stage != 0 {
                (*d).flash_direct_channels[word] |= bit;
            } else {
                (*d).flash_direct_channels[word] &= !bit;
            }
        }
        if is_loop {
            (*d).film_channels[word] |= bit;
        } else {
            (*d).film_channels[word] &= !bit;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_event_channel_changed(d: *mut dg_runtime_t, i: c_uint) {
    unsafe {
        if dg_p_d7_or_d10(&(*d).profile) {
            (*d).mouse_hit_valid = false;
        }
        film_channel_changed(d, i);
        let bit = 1u32 << (i & 31);
        let word = (i >> 5) as usize;
        for phase in 0..3usize {
            (*d).event_quiet[phase][word] &= !bit;
        }
        let eligible = (*d).sprites[i as usize].value.member != 0
            || (!(*d).values.is_null()
                && lv_type((*(*d).values).roots[(DG_BEHAVIOR_ROOT + i) as usize]) != LV_VOID);
        if eligible {
            (*d).event_channels[word] |= bit;
        } else {
            (*d).event_channels[word] &= !bit;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sprite_changed(d: *mut dg_runtime_t, i: c_uint) {
    unsafe {
        if i == 0 || i >= DG_SPRITES {
            return;
        }
        if dg_p_modern(&(*d).profile) {
            dg_event_channel_changed(d, i);
        }
        if dg_p_d10(&(*d).profile) {
            let s = &mut (*d).sprites[i as usize];
            let m = dg_member(d, s.value.member);
            if !m.is_null()
                && (*m).flash_variant_count > 1
                && s.flash_variant == 0
                && !(*d).values.is_null()
            {
                let mut x = (*(*d).values).random_state;
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                (*(*d).values).random_state = x;
                s.flash_variant = (1 + x % u32::from((*m).flash_variant_count)) as u8;
            }
        }
        (*d).order_serial = (*d).order_serial.wrapping_add(1);
        (*d).active_sprites[(i >> 5) as usize] |= 1u32 << (i & 31);
        if !(*d).stage_dirty[i as usize] {
            (*d).stage_dirty[i as usize] = true;
            let idx = (*d).stage_count as usize;
            (*d).stage_count += 1;
            (*d).stage_channels[idx] = i as u16;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_update_stage(d: *mut dg_runtime_t) {
    unsafe {
        if dg_p_d10(&(*d).profile) && !(*d).movie.is_null() && !(*(*d).values).failed {
            d10_score_sounds(d);
        }
        for n in 0..(*d).stage_count as usize {
            let i = usize::from((*d).stage_channels[n]);
            let s = &(*d).sprites[i] as *const dg_sprite_t;
            let old = &(*d).staged[i] as *const dg_sprite_t;
            if !picture_changed(d, s, old) {
                continue;
            }
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            crate::diagnostics::event(|| {
                format!("stage {i} {} {}", (*s).value.member, (*d).visual_revision)
            });
            if (*old).trails
                && (*old).visible
                && (*old).value.type_ != 0
                && (dg_sprite_opacity(&*d, &*old) != 0
                    || (dg_p_d10(&(*d).profile)
                        && dg_film_container_effects(&*d, dg_member(d, (*old).value.member))))
            {
                if (*d).trail_count == DG_TRAILS {
                    dg_error(d, c"sprite trail capacity".as_ptr(), c"exceeded".as_ptr());
                    break;
                }
                let tc = (*d).trail_count as usize;
                (*d).trail_count += 1;
                (*d).trails[tc] = dg_trail_t {
                    channel: i as u32,
                    sprite: *old,
                };
                (*d).order_serial = (*d).order_serial.wrapping_add(1);
            }
        }
        for n in 0..(*d).stage_count as usize {
            let i = usize::from((*d).stage_channels[n]);
            let s = &(*d).sprites[i] as *const dg_sprite_t;
            let old = &(*d).staged[i] as *const dg_sprite_t;
            if (*s).trails || (*old).trails || !picture_changed(d, s, old) {
                continue;
            }
            let mut j = 0usize;
            while j < (*d).trail_count as usize {
                let ts = &(*d).trails[j].sprite as *const dg_sprite_t;
                if ((*s).value.type_ != 0 && overlaps(d, ts, s))
                    || ((*old).value.type_ != 0 && overlaps(d, ts, old))
                {
                    (*d).trail_count -= 1;
                    let rem = ((*d).trail_count as usize) - j;
                    if rem > 0 {
                        core::ptr::copy(
                            (*d).trails.as_ptr().add(j + 1),
                            (*d).trails.as_mut_ptr().add(j),
                            rem,
                        );
                    }
                } else {
                    j += 1;
                }
            }
        }
        for n in 0..(*d).stage_count as usize {
            let i = usize::from((*d).stage_channels[n]);
            (*d).staged[i] = (*d).sprites[i];
            if dg_p_d10(&(*d).profile) {
                film_picture_committed(d, &(*d).sprites[i]);
            }
            if (*d).sprites[i].value.type_ == 0 {
                (*d).active_sprites[i >> 5] &= !(1u32 << (i & 31));
                (*d).order_serial = (*d).order_serial.wrapping_add(1);
            }
            (*d).stage_dirty[i] = false;
        }
        (*d).stage_count = 0;
    }
}

const MOUSE_CAST: u32 = 1;
const MOUSE_SCRIPT: u32 = 2;
const MOUSE_CLICK: u32 = 4;
const MOUSE_CAST_CLICK: u32 = 8;

unsafe fn declares_mouse(d: *mut dg_runtime_t, id: u32, query: u32) -> bool {
    unsafe {
        let m = dg_loaded(d, dg_id_file(id));
        let cast = dg_id_cast(id);
        if m.is_null() || cast == 0 || cast > u32::from((*m).cast_count) {
            return false;
        }
        let cast_name = (*(*m).casts.add((cast - 1) as usize)).name;
        let code = &*(*m).code;
        for i in 0..code.count as usize {
            let h = &*code.handlers.add(i);
            if u32::from(h.member) != (id & 65535) || !cstr_eq_ci_ptr(h.cast, cast_name) {
                continue;
            }
            if matches!(query, MOUSE_CAST | MOUSE_CAST_CLICK) {
                if cstr_eq_ci(h.kind, b"CastScript")
                    && (cstr_eq_ci(h.name, b"mousedown")
                        || cstr_eq_ci(h.name, b"mouseup")
                        || (query == MOUSE_CAST
                            && (cstr_eq_ci(h.name, b"mouseenter")
                                || cstr_eq_ci(h.name, b"mouseleave")
                                || cstr_eq_ci(h.name, b"mousewithin"))))
                {
                    return true;
                }
            } else if query == MOUSE_CLICK {
                if cstr_eq_ci(h.name, b"mousedown")
                    || cstr_eq_ci(h.name, b"mouseup")
                    || cstr_eq_ci(h.name, b"mouseupoutside")
                    || cstr_eq_ci(h.name, b"rightmousedown")
                    || cstr_eq_ci(h.name, b"rightmouseup")
                {
                    return true;
                }
            } else if cstr_eq_ci(h.name, b"mousedown")
                || cstr_eq_ci(h.name, b"mouseup")
                || cstr_eq_ci(h.name, b"mouseupoutside")
                || cstr_eq_ci(h.name, b"mouseenter")
                || cstr_eq_ci(h.name, b"mouseleave")
                || cstr_eq_ci(h.name, b"mousewithin")
            {
                return true;
            }
        }
        false
    }
}

unsafe fn memo_mouse(d: *mut dg_runtime_t, id: u32, query: u32) -> bool {
    unsafe {
        let slot = (id.wrapping_mul(0x9e3779b1u32) >> 26) as usize;
        if (*d).mouse_memo[slot].id != id {
            (*d).mouse_memo[slot].id = id;
            (*d).mouse_memo[slot].known = 0;
            (*d).mouse_memo[slot].mouse = 0;
        }
        if (u32::from((*d).mouse_memo[slot].known) & query) == 0 {
            (*d).mouse_memo[slot].known |= query as u8;
            if declares_mouse(d, id, query) {
                (*d).mouse_memo[slot].mouse |= query as u8;
            }
        }
        (u32::from((*d).mouse_memo[slot].mouse) & query) != 0
    }
}

unsafe fn cast_mouse(d: *mut dg_runtime_t, id: u32, click_only: bool) -> bool {
    unsafe { memo_mouse(d, id, if click_only { MOUSE_CAST_CLICK } else { MOUSE_CAST }) }
}

unsafe fn mouse_behavior_query(d: *mut dg_runtime_t, channel: u32, query: u32) -> bool {
    unsafe {
        let r = (*d).values;
        let list = (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
        if lv_type(list) != LV_LIST {
            return false;
        }
        let count = lv_count(r, list);
        for i in 1..=count {
            let mut receiver = lv_at(r, list, i);
            let mut depth = 0u32;
            while lv_type(receiver) == LV_INSTANCE && depth < 64 {
                let script = lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), receiver);
                if memo_mouse(d, lv_id(script) as u32, query) {
                    return true;
                }
                receiver = lv_get(r, core::ptr::null_mut(), c"ancestor".as_ptr(), receiver);
                depth += 1;
            }
        }
        false
    }
}

unsafe fn mouse_behavior(d: *mut dg_runtime_t, channel: u32) -> bool {
    unsafe { mouse_behavior_query(d, channel, MOUSE_SCRIPT) }
}

unsafe fn hit_sprite(
    d: *mut dg_runtime_t,
    x: c_int,
    y: c_int,
    active: bool,
    cursor_only: bool,
    click_only: bool,
) -> u32 {
    unsafe {
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let mut order: *const u16 = core::ptr::null();
        let mut count = dg_draw_order(d, &mut order);
        while count > 0 {
            count -= 1;
            let i = u32::from(*order.add(count as usize));
            let s = &(*d).sprites[i as usize] as *const dg_sprite_t;
            if !(*s).visible || (*s).value.type_ == 0 {
                continue;
            }
            if cursor_only && !dg_cursor_active((*s).cursor) {
                continue;
            }
            if !extended
                && active
                && (*s).value.script == 0
                && (*s).moveable == 0
                && (!modern || dg_button_kind(dg_member(d, (*s).value.member)) == 0)
                && !cast_mouse(d, (*s).value.member, click_only)
            {
                continue;
            }
            let (mut l, mut t, mut r, mut b) = (0, 0, 0, 0);
            dg_bounds(d, i, &mut l, &mut t, &mut r, &mut b);
            if x >= l && x < r && y >= t && y < b {
                if extended
                    && active
                    && (*s).moveable == 0
                    && dg_button_kind(dg_member(d, (*s).value.member)) == 0
                    && !dg_text_editable(d, i)
                {
                    let hm = dg_member(d, (*s).value.member);
                    let txe = if d85 && !hm.is_null() {
                        dg_text_extra(d, (*hm).id)
                    } else {
                        core::ptr::null()
                    };
                    let has_links = !txe.is_null() && (*txe).link_count > 0;
                    let wants_event = if click_only {
                        has_links
                            || mouse_behavior_query(d, i, MOUSE_CLICK)
                            || cast_mouse(d, (*s).value.member, click_only)
                    } else {
                        mouse_behavior(d, i) || cast_mouse(d, (*s).value.member, click_only)
                    };
                    if !wants_event {
                        continue;
                    }
                }
                let m = dg_member(d, (*s).value.member);
                let mut tx = x - l;
                let mut ty = y - t;
                let mut tw = r - l;
                let mut th = b - t;
                if modern {
                    let mut q = [0.0f32; 8];
                    dg_sprite_quad(d, s, q.as_mut_ptr());
                    let mut u = 0.0f32;
                    let mut v = 0.0f32;
                    if !dg_quad_uv(q.as_ptr(), (x as f32) + 0.5f32, (y as f32) + 0.5f32, &mut u, &mut v) {
                        continue;
                    }
                    if (*s).custom_quad {
                        if (*s).flip_h {
                            u = 1.0 - u;
                        }
                        if (*s).flip_v {
                            v = 1.0 - v;
                        }
                    }
                    tx = (u * 65536.0f32) as i32;
                    ty = (v * 65536.0f32) as i32;
                    if tx > 65535 {
                        tx = 65535;
                    }
                    if ty > 65535 {
                        ty = 65535;
                    }
                    tw = 65536;
                    th = 65536;
                }
                if d10 {
                    let image = if !m.is_null() {
                        dg_member_image(d, (*m).id)
                    } else {
                        core::ptr::null()
                    };
                    if !image.is_null() {
                        let px = (tx as u32) * (*image).width / (tw as u32);
                        let py = (ty as u32) * (*image).height / (th as u32);
                        if (*s).value.ink == 8 {
                            if px >= (*image).width || py >= (*image).height {
                                continue;
                            }
                            let at = (py as usize) * ((*image).width as usize) + (px as usize);
                            if (*image).use_alpha {
                                if (*(*image).pixels.add(at) >> 24) == 0 {
                                    continue;
                                }
                            } else {
                                let matte = dg_image_matte(d, image);
                                if matte.is_null() || *matte.add(at) == 0 {
                                    continue;
                                }
                            }
                        }
                        return i;
                    }
                }
                if !m.is_null() && matches!((*m).type_, 1 | 5 | 12) {
                    if let Some(hit_fn) = (*d).platform.hit {
                        let hx = ((i64::from(tx) * i64::from((*m).width)) / i64::from(tw)) as c_int;
                        let hy =
                            ((i64::from(ty) * i64::from((*m).height)) / i64::from(th)) as c_int;
                        if !hit_fn((*d).context, m, u32::from((*s).value.ink), hx, hy) {
                            continue;
                        }
                    }
                }
                return i;
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_hit(d: *mut dg_runtime_t, x: c_int, y: c_int) -> c_uint {
    unsafe { hit_sprite(d, x, y, false, false, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_mouse_hit(d: *mut dg_runtime_t, x: c_int, y: c_int) -> c_uint {
    unsafe {
        if dg_p_d7_or_d10(&(*d).profile) {
            if (*d).mouse_hit_valid && (*d).mouse_hit_x == x && (*d).mouse_hit_y == y {
                return (*d).mouse_hit_result;
            }
            (*d).mouse_hit_x = x;
            (*d).mouse_hit_y = y;
            (*d).mouse_hit_result = hit_sprite(d, x, y, true, false, false);
            (*d).mouse_hit_valid = true;
            return (*d).mouse_hit_result;
        }
        if dg_p_modern(&(*d).profile) && !dg_p_extended(&(*d).profile) {
            return hit_sprite(d, x, y, false, false, false);
        }
        hit_sprite(d, x, y, true, false, false)
    }
}

unsafe fn dg_click_hit(d: *mut dg_runtime_t, x: c_int, y: c_int) -> u32 {
    unsafe {
        if dg_p_d85(&(*d).profile) && dg_p_extended(&(*d).profile) {
            return hit_sprite(d, x, y, true, false, true);
        }
        dg_mouse_hit(d, x, y)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cursor_at(d: *mut dg_runtime_t, x: c_int, y: c_int) -> dg_cursor_t {
    unsafe {
        let channel = hit_sprite(d, x, y, false, true, false);
        if channel != 0 {
            let mut cursor = (*d).sprites[channel as usize].cursor;
            // Keep the original mask reference for Lingo readback. Only
            // pass usable bitmap planes to the compositor.
            if dg_p_d85(&(*d).profile) && cursor.mask != 0
                && !cursor_bitmap_member(dg_member(d, cursor.mask))
            {
                cursor.mask = 0;
            }
            cursor
        } else {
            (*d).cursor
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cursor_current(d: *mut dg_runtime_t) -> dg_cursor_t {
    unsafe {
        if dg_p_d5(&(*d).profile)
            && (*d).native_dialog
            && !(*d).suspended_stage.is_null()
            && ((*d).mouse_x < 0 || (*d).mouse_y < 0 || (*d).mouse_x >= 416 || (*d).mouse_y >= 240)
        {
            return dg_cursor_at(
                (*d).suspended_stage as *mut dg_runtime_t,
                (*d).mouse_x + 112,
                (*d).mouse_y + 100,
            );
        }
        dg_cursor_at(d, (*d).mouse_x, (*d).mouse_y)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_extra(
    d: *mut dg_runtime_t,
    member: u32,
) -> *const dg_text_extra_t {
    unsafe {
        let movie = dg_loaded(d, dg_id_file(member));
        if movie.is_null() {
            return core::ptr::null();
        }
        for i in 0..(*movie).text_extra_count as usize {
            let te = (*movie).text_extras.add(i);
            if (*te).member == member {
                return te;
            }
        }
        core::ptr::null()
    }
}

unsafe fn cursor_bitmap_member(m: *const dg_member_t) -> bool {
    unsafe { !m.is_null() && (*m).type_ == 1 && (*m).width != 0 && (*m).height != 0 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cursor_set(
    d: *mut dg_runtime_t,
    target: *mut dg_cursor_t,
    value: lv_t,
) {
    unsafe {
        let r = (*d).values;
        let mut next = dg_cursor_t {
            resource: 0,
            image: 0,
            mask: 0,
        };
        let sprite = !core::ptr::eq(target, core::ptr::addr_of!((*d).cursor));
        if sprite && dg_p_d85(&(*d).profile) && lv_type(value) == LV_VOID {
            // An uninitialized cursor argument clears the sprite override.
            *target = next;
            return;
        }
        if dg_p_d10(&(*d).profile) && lv_type(value) == LV_MEMBER {
            let m = dg_member(d, lv_id(value) as u32);
            if m.is_null()
                || (*m).source_xtra != 5
                || (*m).type_ != 1
                || (*m).asset.is_null()
                || (*m).width == 0
                || (*m).height == 0
                || (*m).width > 16
                || (*m).height > 16
            {
                dg_error(
                    d,
                    c"cursor member".as_ptr(),
                    c"invalid converted Cursor Xtra".as_ptr(),
                );
                return;
            }
            next.image = (*m).id;
        } else if lv_type(value) == LV_LIST {
            let count = lv_count(r, value);
            if count == 0 {
                dg_error(d, c"cursor bitmap list".as_ptr(), c"empty".as_ptr());
                return;
            }
            let sprite85 = sprite && dg_p_d85(&(*d).profile);
            for i in 0..count.min(2) {
                let item = lv_at(r, value, i + 1);
                if lv_type(item) == LV_NUMBER {
                    let n = lv_integer(r, item);
                    if i != 0 && n == 0 {
                        continue;
                    }
                    if n < 0 {
                        dg_error(d, c"cursor bitmap member".as_ptr(), c"negative".as_ptr());
                        return;
                    }
                }
                let ref_val = dg_reference(r, c"member".as_ptr(), item, 0);
                let m = dg_member(d, lv_id(ref_val) as u32);
                if (*r).failed {
                    return;
                }
                if !cursor_bitmap_member(m) {
                    let id = lv_id(ref_val) as u32;
                    // D8 reads back -1 for a pair with an empty first member.
                    // Keep malformed bitmaps and command-style cursors strict.
                    let fallback = sprite85
                        || (sprite && dg_p_d8(&(*d).profile) && i == 0
                            && m.is_null() && lv_type(item) == LV_MEMBER);
                    crate::diagnostics::feature(|| {
                        let caller = if (*r).depth > 0 {
                            crate::diagnostics::handler_id(
                                &(*r).frames[(*r).depth as usize - 1],
                            )
                        } else {
                            String::new()
                        };
                        let event = if fallback { "cursor-fallback" } else { "cursor-error" };
                        let kind = if m.is_null() { 0 } else { (*m).type_ };
                        format!("{event}/{caller}/{i}/{id}/{kind}")
                    });
                    if fallback {
                        if i == 0 {
                            next.resource = -1;
                            break;
                        }
                        next.mask = id;
                        continue;
                    }
                    if dg_p_d7_or_d10(&(*d).profile) {
                        if let Some(trace) = (*d).platform.trace {
                            let reason = if m.is_null() {
                                c"CURSOR_MEMBER_EMPTY"
                            } else {
                                c"CURSOR_MEMBER_NOT_BITMAP"
                            };
                            trace((*d).context, reason.as_ptr());
                        }
                        return;
                    }
                    dg_error(
                        d,
                        c"cursor bitmap member".as_ptr(),
                        if i != 0 {
                            c"invalid mask".as_ptr()
                        } else {
                            c"invalid image".as_ptr()
                        },
                    );
                    return;
                }
                if i != 0 {
                    next.mask = (*m).id;
                } else {
                    next.image = (*m).id;
                }
            }
        } else {
            if lv_type(value) != LV_NUMBER {
                dg_error(
                    d,
                    c"cursor value".as_ptr(),
                    c"expected built-in number, Cursor Xtra member or bitmap list".as_ptr(),
                );
                return;
            }
            next.resource = lv_integer(r, value);
            if (*r).failed {
                return;
            }
            if !dg_cursor_supported(next.resource) {
                let mut detail = [0 as c_char; 96];
                let s = format!(
                    "{}: expected standard cursor ID or Cursor Xtra member",
                    next.resource
                );
                write_c_buf(&mut detail, s.as_bytes());
                dg_error(
                    d,
                    c"unsupported cursor resource".as_ptr(),
                    detail.as_ptr(),
                );
                return;
            }
        }
        *target = next;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cursor_get(d: *mut dg_runtime_t, value: dg_cursor_t) -> lv_t {
    unsafe { cursor_value(d, value, false) }
}

pub(super) unsafe fn cursor_value(d: *mut dg_runtime_t, value: dg_cursor_t, sprite: bool) -> lv_t {
    unsafe {
        if value.image == 0 {
            return lv_num(f64::from(value.resource));
        }
        if dg_p_d10(&(*d).profile) {
            let m = dg_member(d, value.image);
            if !m.is_null() && (*m).source_xtra == 5 {
                return lv_make(LV_MEMBER, (*m).id as i32);
            }
        }
        let ids = [value.image, value.mask];
        let mut pair = [0u64; 2];
        let sprite85 = sprite && dg_p_d85(&(*d).profile);
        let count = if sprite85 && value.mask == 0 { 1 } else { 2 };
        for i in 0..count {
            let cast = dg_member_cast(d, ids[i]);
            let v = if sprite85 {
                (cast << 16) | (ids[i] & 0xffff)
            } else {
                member_number(&(*d).profile, cast, ids[i])
            };
            pair[i] = lv_num(f64::from(v));
        }
        lv_list((*d).values, count as u32, pair.as_ptr(), false)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sprite(d: *mut dg_runtime_t, owner: lv_t) -> *mut dg_sprite_t {
    unsafe {
        let id = lv_id(owner);
        if lv_type(owner) != LV_SPRITE
            || id < 0
            || (id as u32) >= dg_p_sprite_limit(&(*d).profile)
        {
            if dg_p_d10(&(*d).profile) && lv_type(owner) == LV_SPRITE {
                return core::ptr::null_mut();
            }
            dg_error(d, c"invalid sprite".as_ptr(), c"property access".as_ptr());
            return core::ptr::null_mut();
        }
        &mut (*d).sprites[id as usize]
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_behavior_property(
    d: *mut dg_runtime_t,
    channel: c_uint,
    name: *const c_char,
) -> lv_t {
    unsafe {
        let r = (*d).values;
        let list = (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
        if lv_type(list) == LV_LIST {
            let count = lv_count(r, list);
            for i in 1..=count {
                let instance = lv_at(r, list, i);
                if lv_type(instance) != LV_INSTANCE {
                    continue;
                }
                if lv_has_property(r, instance, name) {
                    return instance;
                }
                let mut owner: *const lv_movie_t = core::ptr::null();
                let script = lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), instance);
                let handler = dg_resolve_script(r, script, core::ptr::null(), &mut owner);
                if !handler.is_null() {
                    for p in 0..(*handler).property_count as usize {
                        if cstr_eq_ci_ptr(*(*handler).property_names.add(p), name) {
                            return instance;
                        }
                    }
                }
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_reference(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    value: lv_t,
    library: lv_t,
) -> lv_t {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        let mut target: *mut dg_runtime_t = core::ptr::null_mut();
        let d10 = dg_p_d10(&(*base).profile);
        if d10 {
            target = window_native_begin(base, 0);
            (*r).context = window_target(base) as *mut c_void;
        }
        let result = reference_value(r, kind, value, library);
        if d10 {
            (*r).context = base as *mut c_void;
            window_native_end(base, target);
        }
        result
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_get(
    r: *mut lv_runtime_t,
    name: *const c_char,
    owner: lv_t,
) -> lv_t {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        let mut target: *mut dg_runtime_t = core::ptr::null_mut();
        let d10 = dg_p_d10(&(*base).profile);
        if d10
            && (!(*base).window_parent.is_null()
                || !(*base).window_runtime.is_null()
                || (*base).tell_depth != 0)
        {
            target = window_native_begin(base, owner);
            (*r).context = if !target.is_null() {
                target
            } else {
                window_access_target(base, owner)
            } as *mut c_void;
        }
        let result = dg_get_value(r, name, owner);
        if !target.is_null() || ((*r).context as *mut dg_runtime_t) != base {
            (*r).context = base as *mut c_void;
            window_native_end(base, target);
        }
        result
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_set(
    r: *mut lv_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: lv_t,
) {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        let mut target: *mut dg_runtime_t = core::ptr::null_mut();
        let d10 = dg_p_d10(&(*base).profile);
        if d10
            && (!(*base).window_parent.is_null()
                || !(*base).window_runtime.is_null()
                || (*base).tell_depth != 0)
        {
            target = window_native_begin(base, owner);
            (*r).context = if !target.is_null() {
                target
            } else {
                window_access_target(base, owner)
            } as *mut c_void;
        }
        dg_set_value(r, name, owner, value);
        if !target.is_null() || ((*r).context as *mut dg_runtime_t) != base {
            (*r).context = base as *mut c_void;
            window_native_end(base, target);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_call(
    r: *mut lv_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
    yield_: *mut bool,
) -> bool {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        let mut target: *mut dg_runtime_t = core::ptr::null_mut();
        let d10 = dg_p_d10(&(*base).profile);
        if d10 {
            target = window_native_begin(base, if argc != 0 { *a } else { 0 });
        }
        let result = dg_call_value(r, name, argc, a, out, yield_);
        if d10 {
            window_native_end(base, target);
        }
        result
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_trace(r: *mut lv_runtime_t, value: lv_t) {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let mut text = [0 as c_char; 512];
        if let Some(trace) = (*d).platform.trace {
            if lv_format(r, value, text.as_mut_ptr(), text.len()) {
                trace((*d).context, text.as_ptr());
            }
        }
    }
}

unsafe extern "C" fn native_text_splice(
    r: *mut lv_runtime_t,
    owner: lv_t,
    kind: *const c_char,
    first: lv_t,
    last: lv_t,
    value: lv_t,
    text: lv_t,
) -> bool {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        let mut target: *mut dg_runtime_t = core::ptr::null_mut();
        let d10 = dg_p_d10(&(*base).profile);
        if d10 {
            target = window_native_begin(base, owner);
            (*r).context = window_access_target(base, owner) as *mut c_void;
        }
        let result = dg_text_format_splice(
            (*r).context as *mut dg_runtime_t,
            lv_id(owner) as u32,
            kind,
            first,
            last,
            value,
            text,
        );
        if d10 {
            (*r).context = base as *mut c_void;
            window_native_end(base, target);
        }
        result
    }
}

unsafe extern "C" fn native_property_get(
    r: *mut lv_runtime_t,
    owner: lv_t,
    name: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        if dg_p_d10(&(*base).profile) {
            let has_window = !(*base).window_parent.is_null()
                || !(*base).window_runtime.is_null()
                || (*base).tell_depth != 0;
            let mut target = core::ptr::null_mut();
            if has_window {
                target = window_native_begin(base, owner);
                (*r).context = if !target.is_null() {
                    target
                } else {
                    window_access_target(base, owner)
                } as *mut c_void;
            }
            let result = dg_text_format_property_get(r, owner, name, out)
                || d10_flash_property_get(r, owner, name, out);
            if has_window {
                (*r).context = base as *mut c_void;
                window_native_end(base, target);
            }
            return result;
        }
        dg_text_format_property_get(r, owner, name, out)
    }
}

unsafe extern "C" fn native_property_set(
    r: *mut lv_runtime_t,
    owner: lv_t,
    name: *const c_char,
    value: lv_t,
) -> bool {
    unsafe {
        let base = (*r).context as *mut dg_runtime_t;
        if dg_p_d10(&(*base).profile) {
            let has_window = !(*base).window_parent.is_null()
                || !(*base).window_runtime.is_null()
                || (*base).tell_depth != 0;
            let mut target = core::ptr::null_mut();
            if has_window {
                target = window_native_begin(base, owner);
                (*r).context = if !target.is_null() {
                    target
                } else {
                    window_access_target(base, owner)
                } as *mut c_void;
            }
            let ctx = (*r).context as *mut dg_runtime_t;
            let result = dg_text_format_property_set(r, owner, name, value)
                || (!(*ctx).flash_state.is_null() && dg_d10_avm_property_set(r, owner, name, value));
            if has_window {
                (*r).context = base as *mut c_void;
                window_native_end(base, target);
            }
            return result;
        }
        dg_text_format_property_set(r, owner, name, value)
    }
}

fn director_services(p: &dg_profile_t) -> lv_services_t {
    let modern = dg_p_modern(p);
    let non_d5_modern = modern && !dg_p_d5(p);
    lv_services_t {
        get: Some(dg_get),
        set: Some(dg_set),
        reference: Some(dg_reference),
        call: Some(dg_call),
        trace: Some(dg_trace),
        resolve: if modern { Some(dg_resolve_script) } else { None },
        script: if modern { Some(script_identity) } else { None },
        format: if modern { Some(format_reference) } else { None },
        property_get: if non_d5_modern {
            Some(native_property_get)
        } else {
            None
        },
        property_set: if non_d5_modern {
            Some(native_property_set)
        } else {
            None
        },
        property_changed: if dg_p_d10(p) {
            Some(d10_flash_property_changed)
        } else {
            None
        },
        text_splice: if non_d5_modern {
            Some(native_text_splice)
        } else {
            None
        },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_init_profile(
    d: *mut dg_runtime_t,
    r: *mut lv_runtime_t,
    profile: dg_profile_t,
    platform: dg_platform_t,
    context: *mut c_void,
    names: *const *const c_char,
    count: c_uint,
    seed: u32,
) {
    unsafe {
        dg_member_overrides_clear(d);
        core::ptr::write_bytes(d, 0, 1);
        (*d).values = r;
        (*d).profile = profile;
        (*d).platform = platform;
        (*d).context = context;
        (*d).mouse_x = 320;
        (*d).mouse_y = 240;
        (*d).sound_level = 7;
        (*d).idle_handler_period = if dg_p_d7_up(&profile) { 1 } else { 0 };
        (*d).color_depth = if dg_p_modern(&profile) { 32 } else { 8 };
        for ch in 0..DG_SOUND_CHANNELS as usize {
            (*d).channel_volume[ch] = 255;
        }
        if profile.color_depth != 0 {
            (*d).color_depth = c_int::from(profile.color_depth);
        }
        (*d).float_precision = 4;
        lv_init_profile(
            r,
            profile,
            director_services(&profile),
            d as *mut c_void,
            names,
            count,
            seed,
        );
        let root_path = [lv_text(r, c"C:\\".as_ptr(), false)];
        (*r).roots[0] = lv_list(r, 1, root_path.as_ptr(), false);
        if dg_p_d5(&profile) {
            (*r).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize] =
                lv_list(r, 0, core::ptr::null(), false);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_set_profile(d: *mut dg_runtime_t, profile: dg_profile_t) {
    unsafe {
        (*d).profile = profile;
        if !(*d).values.is_null() {
            lv_set_profile((*d).values, profile);
            (*(*d).values).services = director_services(&profile);
            if dg_p_d5(&profile)
                && lv_type((*(*d).values).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize])
                    == LV_VOID
            {
                (*(*d).values).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize] =
                    lv_list((*d).values, 0, core::ptr::null(), false);
            }
        }
        (*d).idle_handler_period = if dg_p_d7_up(&profile) { 1 } else { 0 };
        (*d).color_depth = if profile.color_depth != 0 {
            c_int::from(profile.color_depth)
        } else if dg_p_modern(&profile) {
            32
        } else {
            8
        };
    }
}

unsafe fn reset_score(d: *mut dg_runtime_t) {
    unsafe {
        core::ptr::write_bytes((*d).score.as_mut_ptr(), 0, (*d).score.len());
        let d7_up = dg_p_d7_up(&(*d).profile);
        for ch in 6..(*d).score.len() {
            (*d).score[ch].blend = 100;
            if d7_up {
                (*d).score[ch].fore = 255;
                (*d).score[ch].back_rgb = 0xffffff;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_apply_spec(
    d: *const dg_runtime_t,
    s: *mut dg_sprite_t,
    v: *const dg_spec_t,
    mask: c_uint,
) {
    unsafe {
        let empty_d7_up = dg_p_d7_up(&(*d).profile) && (*v).type_ == 0;
        if (mask & DG_MEMBER) != 0 {
            dg_set_member(s, (*v).member);
        }
        if (mask & DG_POSITION) != 0 {
            (*s).value.x = (*v).x;
            (*s).value.y = (*v).y;
        }
        if (mask & (DG_WIDTH | DG_MEMBER)) != 0 {
            (*s).value.width = (*v).width;
        }
        if (mask & (DG_HEIGHT | DG_MEMBER)) != 0 {
            (*s).value.height = (*v).height;
        }
        if (mask & DG_INK) != 0 {
            (*s).value.ink = (*v).ink;
            (*s).stretch = (*v).stretch != 0;
            (*s).trails = (*v).trails != 0;
        }
        if (mask & DG_FORE) != 0 {
            (*s).value.fore_rgb = if empty_d7_up { 0 } else { (*v).fore_rgb };
            (*s).value.flags =
                ((*s).value.flags & !16u8) | if empty_d7_up { 0 } else { (*v).flags & 16 };
        }
        if (mask & DG_BACK) != 0 {
            (*s).value.back_rgb = if empty_d7_up { 0xffffff } else { (*v).back_rgb };
            (*s).value.flags =
                ((*s).value.flags & !32u8) | if empty_d7_up { 0 } else { (*v).flags & 32 };
        }
        if (mask & DG_ROTATION) != 0 {
            (*s).value.rotation = (*v).rotation;
        }
        if (mask & DG_SKEW) != 0 {
            (*s).value.skew = (*v).skew;
        }
        if (mask & DG_FORE) != 0 {
            (*s).value.fore = if empty_d7_up { 255 } else { (*v).fore };
        }
        if (mask & DG_BACK) != 0 {
            (*s).value.back = if empty_d7_up { 0 } else { (*v).back };
        }
        if (mask & DG_THICKNESS) != 0 {
            (*s).value.thickness = (*v).thickness;
            if dg_p_modern(&(*d).profile) {
                if ((*s).auto_mask & DG_AUTO_FLIP_H) == 0 {
                    (*s).flip_h = (u32::from((*v).thickness) & DG_FLIP_H) != 0;
                }
                if ((*s).auto_mask & DG_AUTO_FLIP_V) == 0 {
                    (*s).flip_v = (u32::from((*v).thickness) & DG_FLIP_V) != 0;
                }
            }
        }
        if (mask & DG_BLEND) != 0 {
            (*s).value.blend = (*v).blend;
        }
        if (mask & DG_TYPE) != 0 {
            (*s).value.type_ = (*v).type_;
        }
        if (mask & DG_MOVEABLE) != 0 {
            (*s).value.flags = if empty_d7_up {
                (*v).flags & !48u8
            } else {
                (*v).flags
            };
            (*s).moveable = u8::from(((*v).flags & 128) != 0);
        }
    }
}

unsafe fn schedule_frame(d: *mut dg_runtime_t, base: u64, reset: bool) {
    unsafe {
        let mut tempo = if (*d).puppet_tempo != 0 {
            (*d).puppet_tempo
        } else {
            (*d).tempo
        };
        if dg_p_d10(&(*d).profile) && !(*d).linked_parent.is_null() {
            let host = &*(*d).linked_parent;
            tempo = if host.puppet_tempo != 0 {
                host.puppet_tempo
            } else {
                host.tempo
            };
            (*d).tempo = tempo;
        }
        if tempo == 0 {
            tempo = 30;
        }
        if reset || tempo != (*d).clock_tempo {
            (*d).frame_remainder = 0;
        }
        (*d).clock_tempo = tempo;
        let mut period = 60_000_000u64 / u64::from(tempo);
        (*d).frame_remainder += 60_000_000u32 % tempo;
        if (*d).frame_remainder >= tempo {
            period += 1;
            (*d).frame_remainder -= tempo;
        }
        if dg_p_modern(&(*d).profile) && (*d).score_delay != 0 && (*d).puppet_tempo == 0 {
            period = u64::from((*d).score_delay) * 60_000_000u64;
        }
        if dg_p_d5(&(*d).profile) {
            let raw = u32::from((*d).score[1].type_);
            (*d).score_wait = if (128..196).contains(&raw) { raw } else { 0 };
        }
        if dg_p_d5(&(*d).profile) || dg_p_d10(&(*d).profile) {
            (*d).actor_cursor = 0;
        }
        (*d).frame_deadline = base.wrapping_add(period);
        (*d).frame_stalled = false;
        if dg_p_d85(&(*d).profile) {
            (*d).tempo_clicked = false;
        }
    }
}

unsafe fn attach_behaviors(
    d: *mut dg_runtime_t,
    channel: u32,
    behaviors: *const dg_behavior_t,
    count: u32,
) {
    unsafe {
        if dg_p_d10(&(*d).profile)
            && !(*d).linked_parent.is_null()
            && (((*d).linked_flags & 16) == 0 || (channel == 0 && !has_frame_scripts(d)))
        {
            return;
        }
        let r = (*d).values;
        let list = lv_list(r, 0, core::ptr::null(), false);
        (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize] = list;
        let mut attached = 0u32;
        for n in 0..count as usize {
            if (*r).failed {
                break;
            }
            let behavior = &*behaviors.add(n);
            crate::diagnostics::event(|| format!("attach-attempt {channel} {}", behavior.script));
            let script_id = if dg_p_d85(&(*d).profile) {
                d10_swap_member(d, behavior.script)
            } else {
                behavior.script
            };
            if dg_p_d10_family(&(*d).profile) && dg_member(d, script_id).is_null() {
                // A hole inside a loaded D8.5 frame cast leaves the instance
                // list empty (video-cast-slot.lingo). Unresolved casts and
                // out-of-range references still need the missing-script trace.
                if channel == 0 && dg_p_d85(&(*d).profile) && script_id & 0xffff != 0
                    && dg_member_cast(d, script_id) != 0
                {
                    let file = dg_loaded(d, dg_id_file(script_id));
                    if !file.is_null() && (0..usize::from((*file).member_count)).any(|i| {
                        let id = (*(*file).members.add(i)).id;
                        dg_id_cast(id) == dg_id_cast(script_id) && id > script_id
                    }) {
                        crate::diagnostics::feature(|| format!("behavior-empty/{channel}/{script_id}"));
                        continue;
                    }
                }
                if let Some(trace) = (*d).platform.trace {
                    let mut text = [0 as c_char; 64];
                    let s = format!("BEHAVIOR_MEMBER_ABSENT {script_id}");
                    write_c_buf(&mut text, s.as_bytes());
                    trace((*d).context, text.as_ptr());
                }
                continue;
            }
            let script = lv_make(LV_SCRIPT, script_id as i32);
            let instance = lv_instance(r, script);
            attached += 1;
            lv_set_at(r, list, attached, instance);
            let mut owner: *const lv_movie_t = core::ptr::null();
            if !dg_resolve_script(r, script, c"new".as_ptr(), &mut owner).is_null() {
                let caller = if (*r).depth != 0 {
                    (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize)
                } else {
                    core::ptr::null_mut()
                };
                lv_dispatch_method(r, caller, c"new".as_ptr(), instance, 0, core::ptr::null());
            }
            lv_set(
                r,
                core::ptr::null_mut(),
                c"spritenum".as_ptr(),
                instance,
                lv_num(f64::from(channel)),
            );
            if !behavior.parameters.is_null() && *behavior.parameters != 0 {
                let parameters = lv_literal(r, behavior.parameters);
                (*r).roots[DG_SCRATCH_ROOT as usize] = parameters;
                if lv_type(parameters) != LV_PROPLIST {
                    dg_error(
                        d,
                        c"invalid behavior parameters".as_ptr(),
                        behavior.parameters,
                    );
                    (*r).roots[DG_SCRATCH_ROOT as usize] = 0;
                    return;
                }
                let pcount = lv_count(r, parameters);
                for p in 1..=pcount {
                    let key = lv_cstr(r, lv_at(r, parameters, p * 2 - 1));
                    let val = lv_at(r, parameters, p * 2);
                    lv_set(r, core::ptr::null_mut(), key, instance, val);
                }
                (*r).roots[DG_SCRATCH_ROOT as usize] = 0;
            }
        }
    }
}

unsafe fn has_frame_scripts(d: *const dg_runtime_t) -> bool {
    unsafe {
        (*d).linked_parent.is_null()
            || (dg_p_d85(&(*d).profile) && ((*d).linked_flags & 16) != 0)
    }
}

unsafe fn advance_frame_serial(d: *mut dg_runtime_t) {
    unsafe {
        (*d).frame_serial = (*d).frame_serial.wrapping_add(1);
        if !(*d).linked_parent.is_null() {
            (*d).linked_frame_serial = (*(*d).linked_parent).frame_serial;
        }
    }
}

fn tracks_sprite_spans(profile: &dg_profile_t) -> bool {
    dg_p_d85(profile) || profile.version == 700
}

// A rewind rebuilds the score from frame one, replaying historical
// DG_SPAN markers. Cleanup and attachment must agree about the live span.
fn same_sprite_span(
    profile: &dg_profile_t,
    current: u16,
    target: u16,
    live: *const dg_behavior_t,
    authored: *const dg_behavior_t,
) -> bool {
    tracks_sprite_spans(profile) && target != 0 && current == target && live == authored
}

unsafe fn seek_now(d: *mut dg_runtime_t, mut frame: u32) -> bool {
    unsafe {
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let d5 = dg_p_d5(&(*d).profile);
        let sprite_limit = dg_p_sprite_limit(&(*d).profile);
        let score_limit = sprite_limit + 5;
        let last = if (*(*d).movie).frame_count != 0 {
            u32::from((*(*d).movie).frame_count)
        } else {
            1
        };
        if frame == 0 || frame > last {
            if let Some(trace) = (*d).platform.trace {
                let mname = cstr_bytes((*(*(*d).movie).code).name);
                let mut msg = Vec::with_capacity(80);
                msg.extend_from_slice(format!("FRAME_CLAMPED {} of {} ", frame, last).as_bytes());
                msg.extend_from_slice(&mname[..mname.len().min(20)]);
                let mut report = [0 as c_char; 80];
                write_c_buf(&mut report, &msg);
                trace((*d).context, report.as_ptr());
            }
            frame = if frame != 0 { last } else { 1 };
        }
        if (*d).pending_puppet_release {
            (*d).pending_puppet_release = false;
            for i in 1..sprite_limit as usize {
                let s = &mut (*d).sprites[i];
                if s.auto_mask & RELEASE_POSITION == 0 {
                    continue;
                }
                s.auto_mask &= !RELEASE_POSITION;
                if !s.puppet && s.auto_mask & DG_POSITION == 0 {
                    dg_apply_spec(d, s, &(*d).score[i + 5], DG_POSITION);
                    dg_sprite_changed(d, i as u32);
                }
            }
        }
        let rewind = frame <= (*d).frame;
        crate::diagnostics::event(|| format!("seek {} {frame}", (*d).frame));
        if frame == (*d).frame {
            // A score loop schedules another frame cycle without reapplying
            // score deltas. Linked movies advance on that cycle as usual.
            advance_frame_serial(d);
            if modern {
                if (*d).score[1].tempo != 0 || (*d).score[1].delay != 0 {
                    (*d).puppet_tempo = 0;
                }
            } else if (*d).score[1].type_ != 0 {
                (*d).puppet_tempo = 0;
            }
            schedule_frame(d, (*d).clock, true);
            return true;
        }
        let first = if rewind { 1 } else { (*d).frame + 1 };
        let mut tempo_command = false;
        let old_tempo = (*d).tempo;
        if rewind {
            reset_score(d);
            if modern {
                (*d).score_delay = 0;
            }
            (*d).tempo = if (*(*d).movie).tempo != 0 {
                u32::from((*(*d).movie).tempo)
            } else {
                30
            };
        }
        let frame_count = u32::from((*(*d).movie).frame_count);
        for f in first..=frame.min(frame_count) {
            let source = &*(*(*d).movie).frames.add((f - 1) as usize);
            for n in 0..u32::from(source.count) {
                let delta = &*(*(*d).movie).deltas.add((source.first + n) as usize);
                let ch = u32::from(delta.channel);
                if ch >= score_limit {
                    dg_error(
                        d,
                        c"score channel out of range".as_ptr(),
                        (*(*(*d).movie).code).name,
                    );
                    return false;
                }
                if d10
                    && !(*d).linked_parent.is_null()
                    && ch < 6
                    && ch != 3
                    && ch != 4
                    && !(ch == 0 && has_frame_scripts(d))
                {
                    continue;
                }
                (*d).score[ch as usize] = delta.value;
                if ch == 2 && f == frame && delta.value.member != 0 && !(*d).transition_pending {
                    let transition = dg_member(d, delta.value.member);
                    if transition.is_null()
                        || (*transition).type_ != 14
                        || !(*transition).transition_present
                    {
                        dg_error(
                            d,
                            c"missing converted score transition".as_ptr(),
                            (*(*(*d).movie).code).name,
                        );
                        return false;
                    }
                    if !queue_transition(
                        d,
                        u32::from((*transition).transition_type),
                        u32::from((*transition).transition_ms),
                        u32::from((*transition).transition_chunk),
                        u32::from((*transition).transition_area),
                    ) {
                        return false;
                    }
                }
                if ch == 5
                    && !(*d).palette_puppet
                    && !dg_palette_command(d, delta.value.member, true)
                {
                    return false;
                }
                if ch == 5
                    && !(*d).palette_puppet
                    && delta.value.member != 0
                    && delta.value.ink != 0
                {
                    if (*d).color_depth <= 8 {
                        dg_error(
                            d,
                            c"indexed palette interpolation is unavailable".as_ptr(),
                            (*(*(*d).movie).code).name,
                        );
                        return false;
                    }
                    if let Some(trace) = (*d).platform.trace {
                        trace(
                            (*d).context,
                            c"PALETTE_TRANSITION_HIGH_COLOR_SKIP".as_ptr(),
                        );
                    }
                }
                let command_tempo = if modern {
                    let ct = u32::from(delta.value.tempo);
                    if ch == 1 {
                        (*d).score_delay = delta.value.delay;
                        if ct != 0 || delta.value.delay != 0 {
                            tempo_command = true;
                        }
                    }
                    ct
                } else {
                    u32::from(delta.value.type_)
                };
                if ch == 1 && command_tempo != 0 {
                    if command_tempo > dg_p_max_tempo(&(*d).profile) {
                        dg_error(
                            d,
                            c"invalid normalized score tempo".as_ptr(),
                            (*(*(*d).movie).code).name,
                        );
                        return false;
                    }
                    (*d).tempo = command_tempo;
                    tempo_command = true;
                }
                if ch >= 6 {
                    let ci = (ch - 5) as usize;
                    (*d).seek_changed[ci] |= delta.mask | (DG_TOUCHED as u16);
                    if tracks_sprite_spans(&(*d).profile) && (u32::from(delta.mask) & DG_SPAN) != 0 {
                        (*d).seek_span[ci] = f as u16;
                    }
                }
            }
        }
        if d85 || d10 {
            if extended {
                if (*d).score[0].behaviors != (*d).frame_behaviors
                    || (*d).score[0].script != (*d).frame_script_member
                {
                    (*d).frame_behaviors = (*d).score[0].behaviors;
                    (*d).frame_script_member = (*d).score[0].script;
                    let bh = (*d).score[0].behaviors;
                    let bc = u32::from((*d).score[0].behavior_count);
                    attach_behaviors(d, 0, bh, bc);
                    (*d).frame_script_begin_pending = (*d).frame_script_member != 0 || bc != 0;
                }
            } else if (*d).score[0].script != (*d).frame_script_member {
                (*d).frame_script_member = (*d).score[0].script;
                (*d).frame_script_begin_pending = (*d).frame_script_member != 0;
            }
        }
        if modern {
            core::ptr::write_bytes((*d).event_quiet.as_mut_ptr(), 0, (*d).event_quiet.len());
            if dg_p_d7_or_d10(&(*d).profile) {
                (*d).mouse_hit_valid = false;
            }
        }
        for i in 1..sprite_limit {
            let idx = i as usize;
            if !rewind && (*d).seek_changed[idx] == 0 {
                continue;
            }
            let s = &mut (*d).sprites[idx] as *mut dg_sprite_t;
            let v = &(*d).score[idx + 5] as *const dg_spec_t;
            let mut span_kept = false;
            if modern {
                if extended {
                    let marked = (u32::from((*d).seek_changed[idx]) & DG_SPAN) != 0;
                    let continued = marked && same_sprite_span(
                        &(*d).profile,
                        (*d).span_start[idx],
                        (*d).seek_span[idx],
                        (*s).value.behaviors,
                        (*v).behaviors,
                    );
                    let new_span = marked && !continued;
                    // D7 projector evidence covers sprites with live behaviors.
                    span_kept = rewind && continued && (d85 || (*v).behavior_count != 0);
                    if tracks_sprite_spans(&(*d).profile)
                        && (new_span || (*v).type_ == 0 || (*s).value.behaviors != (*v).behaviors)
                    {
                        (*d).span_start[idx] = if new_span && (*v).type_ != 0 {
                            (*d).seek_span[idx]
                        } else {
                            0
                        };
                    }
                    if (*s).value.behaviors != (*v).behaviors
                        || (new_span && (*v).behavior_count != 0)
                    {
                        attach_behaviors(d, i, (*v).behaviors, u32::from((*v).behavior_count));
                        (*s).value.behaviors = (*v).behaviors;
                        (*s).value.behavior_count = (*v).behavior_count;
                        (*d).begin_pending[idx] = (*v).behavior_count > 0;
                        if (*d).begin_pending[idx] && u32::from((*d).begin_cursor) > i {
                            (*d).begin_cursor = i as u16;
                        }
                    }
                } else if (*s).value.script != (*v).script {
                    let r = (*d).values;
                    let mut list = lv_list(r, 0, core::ptr::null(), false);
                    (*r).roots[(DG_BEHAVIOR_ROOT + i) as usize] = list;
                    if (*v).script != 0 {
                        let instance = lv_instance(r, lv_make(LV_SCRIPT, (*v).script as i32));
                        (*r).roots[(DG_BEHAVIOR_ROOT + i) as usize] = instance;
                        lv_set(
                            r,
                            core::ptr::null_mut(),
                            c"spritenum".as_ptr(),
                            instance,
                            lv_num(f64::from(i)),
                        );
                        list = lv_list(r, 1, &instance, false);
                        (*r).roots[(DG_BEHAVIOR_ROOT + i) as usize] = list;
                        (*d).begin_pending[idx] = true;
                        if u32::from((*d).begin_cursor) > i {
                            (*d).begin_cursor = i as u16;
                        }
                    }
                }
            }
            (*s).value.script = (*v).script;
            let mut mask = if rewind {
                DG_ALL
            } else {
                u32::from((*d).seek_changed[idx]) & DG_ALL
            };
            if mask != 0 {
                let release = mask
                    | if (mask & DG_MEMBER) != 0 { DG_SIZE } else { 0 }
                    | if (mask & DG_THICKNESS) != 0 {
                        DG_AUTO_FLIP_H | DG_AUTO_FLIP_V
                    } else {
                        0
                    };
                if !(*s).puppet && !span_kept {
                    (*s).auto_mask &= !release;
                }
                mask &= !(*s).auto_mask;
                if !(*s).puppet && mask != 0 {
                    dg_apply_spec(d, s, v, mask);
                    if d10 && (mask & DG_MEMBER) != 0 {
                        let swapped = d10_swap_member(d, (*s).value.member);
                        dg_set_member(s, swapped);
                    }
                    if d5 {
                        d5_media_init(d, s);
                    }
                    dg_sprite_changed(d, i);
                }
            }
            if modern {
                dg_event_channel_changed(d, i);
            }
        }
        for f in first..=frame.min(frame_count) {
            let source = &*(*(*d).movie).frames.add((f - 1) as usize);
            for n in 0..u32::from(source.count) {
                let ch = u32::from((*(*(*d).movie).deltas.add((source.first + n) as usize)).channel);
                if ch >= 6 {
                    (*d).seek_changed[(ch - 5) as usize] = 0;
                }
            }
        }
        (*d).frame = frame;
        (*d).frame_tick = (*d).ticks;
        advance_frame_serial(d);
        if d10 {
            dg_flash_sync(d);
        }
        if tempo_command || old_tempo != (*d).tempo {
            (*d).puppet_tempo = 0;
        }
        schedule_frame(d, (*d).clock, true);
        if d5 {
            d5_score_sounds(d);
        } else if d10 {
            d10_score_sounds(d);
        } else {
            for ch in 0..2usize {
                if (*d).sound_puppet[ch] {
                    continue;
                }
                let id = (*d).score[if ch != 0 { 3 } else { 4 }].member;
                if id != (*d).sounds[ch] {
                    let m = dg_member(d, id);
                    if !m.is_null() && (*m).type_ != 6 {
                        // D6 scores can reference a non-sound member here.
                        // That playback request leaves the active sound alone.
                        // ScummVM 41ac2b31847622d0662d22c03fe6979e3b43cfbc,
                        // DirectorSound::playCastMember, agrees.
                        if (*d).profile.version == 600 {
                            if let Some(trace) = (*d).platform.trace {
                                let mut message = b"SCORE_SOUND_WRONG_TYPE movie=".to_vec();
                                message.extend_from_slice(cstr_bytes((*(*(*d).movie).code).name));
                                message.extend_from_slice(
                                    format!(
                                        " frame={frame} channel={} cast={} member={} type={}",
                                        ch + 1,
                                        dg_id_cast(id),
                                        (*m).number,
                                        (*m).type_,
                                    )
                                    .as_bytes(),
                                );
                                let mut buf = [0 as c_char; 256];
                                write_c_buf(&mut buf, &message);
                                trace((*d).context, buf.as_ptr());
                            }
                            continue;
                        }
                        dg_error(
                            d,
                            c"score sound missing".as_ptr(),
                            (*(*(*d).movie).code).name,
                        );
                        return false;
                    }
                    if id != 0 && m.is_null() {
                        if let Some(trace) = (*d).platform.trace {
                            trace((*d).context, c"SCORE_SOUND_EMPTY".as_ptr());
                        }
                    }
                    (*d).sounds[ch] = id;
                    (*d).sound_serial[ch] = (*d).sound_serial[ch].wrapping_add(1);
                    dg_play_member(d, ch as u32, m);
                }
            }
        }
        !(*(*d).values).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_seek(d: *mut dg_runtime_t, frame: c_uint) -> bool {
    unsafe {
        if dg_p_extended(&(*d).profile) && d6_queue_cleanup(d, frame, false, false, false) {
            return !(*(*d).values).failed;
        }
        seek_now(d, frame)
    }
}

// Above the score and flip masks. An empty D8.5 channel retains its last
// puppet location through exitFrame, including a same-frame go.
pub(super) const RELEASE_POSITION: u32 = 1 << 18;

const EVENT_PREPARE: u32 = 1 << 0;
const EVENT_ENTER: u32 = 1 << 1;
const EVENT_EXIT: u32 = 1 << 2;
const EVENT_BEGIN: u32 = 1 << 3;
const EVENT_DOWN: u32 = 1 << 4;
const EVENT_UP: u32 = 1 << 5;

unsafe fn standard_event(event: *const c_char) -> u32 {
    unsafe {
        const NAMES: [&[u8]; 6] = [
            b"prepareframe",
            b"enterframe",
            b"exitframe",
            b"beginsprite",
            b"mousedown",
            b"mouseup",
        ];
        for (i, &n) in NAMES.iter().enumerate() {
            if cstr_eq_ci(event, n) {
                return 1u32 << i;
            }
        }
        0
    }
}

unsafe fn next_event_channel(d: *const dg_runtime_t, cursor: u32, quiet: *const u32) -> u32 {
    unsafe {
        let limit = dg_p_sprite_limit(&(*d).profile);
        if cursor >= limit {
            return limit;
        }
        let mut word = (cursor >> 5) as usize;
        let bit = 1u32 << (cursor & 31);
        let qmask = |w: usize| if !quiet.is_null() { *quiet.add(w) } else { 0 };
        let mut active = (*d).event_channels[word] & !qmask(word);
        if (active & bit) != 0 {
            return cursor;
        }
        active &= !(bit - 1);
        let word_limit = limit.div_ceil(32) as usize;
        while active == 0 {
            word += 1;
            if word >= word_limit {
                break;
            }
            active = (*d).event_channels[word] & !qmask(word);
        }
        let mut next = limit;
        if active != 0 {
            next = (word as u32) * 32 + active.trailing_zeros();
            if next > limit {
                next = limit;
            }
        }
        next
    }
}

unsafe fn skip_empty_events(d: *mut dg_runtime_t, guard: &mut u32, quiet: *const u32) {
    unsafe {
        if u32::from((*d).begin_cursor) < dg_p_sprite_limit(&(*d).profile) {
            return;
        }
        let mut skipped = next_event_channel(d, (*d).event_cursor, quiet) - (*d).event_cursor;
        if skipped > 4096 - *guard {
            skipped = 4096 - *guard;
        }
        (*d).event_cursor += skipped;
        *guard += skipped;
    }
}

#[inline]
fn quiet_row(mask: u32) -> usize {
    if mask == EVENT_PREPARE {
        0
    } else if mask == EVENT_ENTER {
        1
    } else {
        2
    }
}

unsafe fn sprite_member_script(d: *mut dg_runtime_t, channel: u32) -> u32 {
    unsafe {
        let member = (*d).sprites[channel as usize].value.member;
        if dg_p_d85(&(*d).profile) && member != 0 {
            let m = dg_member(d, member);
            if !m.is_null() && (*m).type_ == 11 {
                return 0;
            }
        }
        member
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sprite_event(
    d: *mut dg_runtime_t,
    event: *const c_char,
    channel: c_uint,
    mask: c_uint,
) -> bool {
    unsafe {
        if dg_p_d10(&(*d).profile) && !(*d).linked_parent.is_null() && ((*d).linked_flags & 16) == 0
        {
            return false;
        }
        if channel == 0 || channel >= dg_p_sprite_limit(&(*d).profile) {
            return false;
        }
        crate::diagnostics::event(|| {
            format!(
                "dispatch {} {channel} {}",
                crate::diagnostics::name(event),
                (*d).sprites[channel as usize].value.member
            )
        });
        let list = (*(*d).values).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
        if lv_type(list) == LV_VOID {
            let member = sprite_member_script(d, channel);
            let started = member != 0 && event_with_mask(d, event, member, mask);
            if !started && (mask & (EVENT_PREPARE | EVENT_ENTER | EVENT_EXIT)) != 0 {
                (*d).event_quiet[quiet_row(mask)][(channel >> 5) as usize] |= 1u32 << (channel & 31);
            }
            if started {
                (*d).current_event_sprite = channel as u16;
            }
            return started;
        }
        (*d).current_event_sprite = channel as u16;
        let count = lv_count((*d).values, list);
        for i in 1..=count {
            let instance = lv_at((*d).values, list, i);
            if lv_start_method((*d).values, instance, event, 0, core::ptr::null()) {
                if dg_p_extended(&(*d).profile) {
                    (*d).behavior_channel = channel as u16;
                    (*d).behavior_cursor = (i + 1) as u16;
                    write_c_buf(&mut (*d).behavior_event, cstr_bytes(event));
                }
                return true;
            }
        }
        let member = sprite_member_script(d, channel);
        let started = member != 0 && event_with_mask(d, event, member, mask);
        if !started && (mask & (EVENT_PREPARE | EVENT_ENTER | EVENT_EXIT)) != 0 {
            (*d).event_quiet[quiet_row(mask)][(channel >> 5) as usize] |= 1u32 << (channel & 31);
        }
        started
    }
}

unsafe fn dispatch_phase(
    d: *mut dg_runtime_t,
    event: *const c_char,
    mask: u32,
    guard: &mut u32,
) -> bool {
    unsafe {
        let limit = dg_p_sprite_limit(&(*d).profile);
        let quiet = (*d).event_quiet[quiet_row(mask)].as_ptr();
        loop {
            skip_empty_events(d, guard, quiet);
            if *guard >= 4096 || (*d).event_cursor >= limit {
                return false;
            }
            let channel = (*d).event_cursor;
            (*d).event_cursor += 1;
            if dg_sprite_event(d, event, channel, mask) || (*(*d).values).failed {
                return true;
            }
            *guard += 1;
            if *guard >= 4096 {
                return false;
            }
            if u32::from((*d).begin_cursor) < limit {
                return false;
            }
        }
    }
}

unsafe fn frame_event(d: *mut dg_runtime_t, event: *const c_char, member: u32, mask: u32) -> bool {
    unsafe {
        crate::diagnostics::event(|| format!("phase {} {member}", crate::diagnostics::name(event)));
        if dg_p_d10(&(*d).profile) && !has_frame_scripts(d) {
            return false;
        }
        if dg_p_extended(&(*d).profile) {
            let r = (*d).values;
            let list = (*r).roots[DG_BEHAVIOR_ROOT as usize];
            if lv_type(list) != LV_VOID {
                (*d).current_event_sprite = 0;
                let count = lv_count(r, list);
                for i in 1..=count {
                    if !lv_start_method(r, lv_at(r, list, i), event, 0, core::ptr::null()) {
                        continue;
                    }
                    (*d).behavior_channel = 0;
                    (*d).behavior_cursor = (i + 1) as u16;
                    write_c_buf(&mut (*d).behavior_event, cstr_bytes(event));
                    return true;
                }
            }
        }
        event_with_mask(d, event, member, mask)
    }
}

unsafe fn cue_dispatch(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let Some(sound_position) = (*d).platform.sound_position else {
            return false;
        };
        let r = (*d).values;
        let sound_max = dg_p_sound_channels(&(*d).profile) as usize;
        for ch in 0..sound_max {
            if (*d).cue_state[ch].serial != (*d).sound_serial[ch] {
                (*d).cue_state[ch].serial = (*d).sound_serial[ch];
                (*d).cue_state[ch].member = dg_member(d, (*d).sounds[ch]);
                (*d).cue_state[ch].next = 0;
            }
            let m = (*d).cue_state[ch].member;
            if m.is_null() || (*d).cue_state[ch].next >= (*m).cue_count {
                continue;
            }
            let cue = &*(*m).cues.add((*d).cue_state[ch].next as usize);
            if (*d).cue_state[ch].polled != (*d).ticks {
                (*d).cue_state[ch].polled = (*d).ticks;
                (*d).cue_state[ch].position = sound_position((*d).context, ch as u32);
            }
            if (*d).cue_state[ch].position < cue.milliseconds {
                continue;
            }
            (*d).cue_state[ch].next += 1;
            let mut channel_name = [0 as c_char; 16];
            let s = format!("sound{}", ch + 1);
            write_c_buf(&mut channel_name, s.as_bytes());
            let args = [
                lv_text(r, channel_name.as_ptr(), true),
                lv_num(f64::from((*d).cue_state[ch].next)),
                lv_text(r, cue.name, false),
            ];
            (*r).roots[DG_SCRATCH_ROOT as usize] = args[2];
            let mut started = false;
            let list = (*r).roots[DG_BEHAVIOR_ROOT as usize];
            if lv_type(list) != LV_VOID {
                let count = lv_count(r, list);
                let mut i = 1;
                while i <= count && !started {
                    started = lv_start_method(r, lv_at(r, list, i), c"cuepassed".as_ptr(), 3, args.as_ptr());
                    i += 1;
                }
            }
            let member = (*d).score[0].script;
            let frame_movie = if started {
                core::ptr::null()
            } else {
                dg_loaded(d, dg_id_file(member))
            };
            let cast = dg_id_cast(member);
            if !frame_movie.is_null() && cast != 0 && cast <= u32::from((*frame_movie).cast_count) {
                started = lv_start_cast_args(
                    r,
                    (*frame_movie).code,
                    c"cuepassed".as_ptr(),
                    member & 65535,
                    (*(*frame_movie).casts.add((cast - 1) as usize)).name,
                    3,
                    args.as_ptr(),
                );
            }
            let mut i = 0usize;
            while i < (*d).loaded_count as usize && !started {
                started = lv_start(
                    r,
                    (*(*d).loaded[i]).code,
                    c"cuepassed".as_ptr(),
                    0,
                    3,
                    args.as_ptr(),
                );
                i += 1;
            }
            (*r).roots[DG_SCRATCH_ROOT as usize] = 0;
            if started || (*r).failed {
                return true;
            }
        }
        false
    }
}

unsafe fn event_with_mask(
    d: *mut dg_runtime_t,
    event: *const c_char,
    member: u32,
    bit: u32,
) -> bool {
    unsafe {
        let modern = dg_p_modern(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        if d10
            && !(*d).linked_parent.is_null()
            && (member == 0 || ((*d).linked_flags & 16) == 0)
        {
            return false;
        }
        if member == 0 {
            if lv_start((*d).values, (*(*d).movie).code, event, 0, 0, core::ptr::null()) {
                return true;
            }
            if modern {
                for i in 1..(*d).loaded_count as usize {
                    if d10 && d10_window_only(d, (*d).loaded[i]) {
                        continue;
                    }
                    if lv_start(
                        (*d).values,
                        (*(*d).loaded[i]).code,
                        event,
                        0,
                        0,
                        core::ptr::null(),
                    ) {
                        return true;
                    }
                }
            }
            return false;
        }
        let slot = (member.wrapping_mul(0x9e3779b1u32) >> 23) as usize;
        if modern
            && bit != 0
            && (*d).event_misses[slot].member == member
            && (u32::from((*d).event_misses[slot].missing) & bit) != 0
        {
            return false;
        }
        let movie = dg_loaded(d, dg_id_file(member));
        if movie.is_null() {
            return false;
        }
        let cast = dg_id_cast(member);
        if cast == 0 || cast > u32::from((*movie).cast_count) {
            return false;
        }
        let started = lv_start_cast(
            (*d).values,
            (*movie).code,
            event,
            member & 65535,
            (*(*movie).casts.add((cast - 1) as usize)).name,
        );
        if modern && bit != 0 && !started {
            if (*d).event_misses[slot].member != member {
                (*d).event_misses[slot].member = member;
                (*d).event_misses[slot].missing = 0;
            }
            (*d).event_misses[slot].missing |= bit as u8;
        }
        started
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_event(
    d: *mut dg_runtime_t,
    event: *const c_char,
    member: c_uint,
) -> bool {
    unsafe {
        let mask = if dg_p_modern(&(*d).profile) {
            standard_event(event)
        } else {
            0
        };
        event_with_mask(d, event, member, mask)
    }
}

unsafe fn d6_input(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        if d10 {
            if (*d).input_stage == 19 {
                (*d).input_stage = 20;
                if (*d).key_dispatch_down
                    && (*d).key_down_script[0] != 0
                    && dg_event(d, (*d).key_down_script.as_ptr(), 0)
                {
                    return true;
                }
            }
            let key_event = if (*d).key_dispatch_down {
                c"keydown".as_ptr()
            } else {
                c"keyup".as_ptr()
            };
            if (*d).input_stage == 20 {
                (*d).input_stage = 21;
                (*d).pass_event = false;
                if dg_text_editable(d, (*d).input_channel)
                    && dg_sprite_event(d, key_event, (*d).input_channel, 0)
                {
                    return true;
                }
                (*d).pass_event = true;
            }
            if (*d).input_stage == 21 {
                (*d).input_stage = 22;
                if (*d).pass_event {
                    (*d).pass_event = false;
                    if frame_event(d, key_event, (*d).score[0].script, 0) {
                        return true;
                    }
                    (*d).pass_event = true;
                }
            }
            if (*d).input_stage == 22 {
                (*d).input_stage = 0;
                if (*d).pass_event && dg_event(d, key_event, 0) {
                    return true;
                }
            }
        }
        if (*d).input_stage == 10 {
            (*d).input_stage = 11;
            (*d).pass_event = false;
            if dg_sprite_event(d, c"keydown".as_ptr(), (*d).text_sprite, 0) {
                return true;
            }
            (*d).pass_event = true;
        }
        if (*d).input_stage == 11 {
            (*d).input_stage = 12;
            if d85 {
                (*d).text_passed = (*d).pass_event;
            }
            if (*d).pass_event && dg_event(d, c"keydown".as_ptr(), 0) {
                return true;
            }
        }
        if d85 && (*d).input_stage == 12 && (*d).text_passed {
            let m = dg_member(d, (*d).sprites[(*d).text_sprite as usize].value.member);
            let mut text = [0 as c_char; 21];
            let existing = cstr_bytes(d6_text(d, m));
            write_c_buf(&mut text, existing);
            let mut length = existing.len().min(20);
            if (*d).text_key != 8 && length < 20 {
                text[length] = (*d).text_key as u8 as c_char;
                length += 1;
                text[length] = 0;
                if !text_box_accepts_key(d, (*m).id, text.as_ptr()) {
                    (*d).text_passed = false;
                    return !(*(*d).values).failed;
                }
            }
            let r = (*d).values;
            let tv = lv_text(r, text.as_ptr(), false);
            dg_set(r, c"text".as_ptr(), lv_make(LV_MEMBER, (*m).id as i32), tv);
            (*d).sel_start = length as u32;
            (*d).sel_end = length as u32;
            (*d).text_passed = false;
        }
        if (*d).input_stage == 12 {
            (*d).input_stage = 13;
            if event_with_mask(d, c"idle".as_ptr(), (*d).score[0].script, 0) {
                return true;
            }
        }
        if (*d).input_stage == 13 {
            (*d).input_stage = 0;
            if (*d).text_replacement[(*d).text_index as usize] == 0 {
                (*d).text_pending = false;
            }
        }
        if (*d).input_stage == 0 && (*d).text_pending {
            let m = dg_member(d, (*d).sprites[(*d).text_sprite as usize].value.member);
            if m.is_null() || !dg_text_editable(d, (*d).text_sprite) {
                (*d).text_pending = false;
                (*d).text_reset = false;
                if let Some(trace) = (*d).platform.trace {
                    trace((*d).context, c"TEXT_TARGET_DISAPPEARED".as_ptr());
                }
                return true;
            }
            if (*d).text_reset {
                let r = (*d).values;
                let empty = lv_text(r, c"".as_ptr(), false);
                dg_set(r, c"text".as_ptr(), lv_make(LV_MEMBER, (*m).id as i32), empty);
                (*d).sel_start = 0;
                (*d).sel_end = 0;
                (*d).text_reset = false;
            }
            let mut text = [0 as c_char; 21];
            let existing = cstr_bytes(d6_text(d, m));
            write_c_buf(&mut text, existing);
            let mut length = existing.len().min(20);
            (*d).text_key = u32::from((*d).text_replacement[(*d).text_index as usize] as u8);
            let mut apply_text = !d85;
            if (*d).text_key != 0 {
                if !d85 && length < 20 {
                    text[length] = (*d).text_key as u8 as c_char;
                    length += 1;
                    text[length] = 0;
                    if !text_box_accepts_key(d, (*m).id, text.as_ptr()) {
                        length -= 1;
                        text[length] = 0;
                        apply_text = false;
                    }
                }
                (*d).text_index += 1;
                (*d).text_key_code = 0;
            } else {
                (*d).text_key = 8;
                (*d).text_key_code = 51;
            }
            if apply_text {
                let r = (*d).values;
                let tv = lv_text(r, text.as_ptr(), false);
                dg_set(r, c"text".as_ptr(), lv_make(LV_MEMBER, (*m).id as i32), tv);
            }
            (*d).sel_start = length as u32;
            (*d).sel_end = length as u32;
            (*d).input_stage = 10;
            if (*d).key_down_script[0] != 0 && dg_event(d, (*d).key_down_script.as_ptr(), 0) {
                return true;
            }
            return true;
        }
        if (*d).input_stage == 1 {
            (*d).input_stage = 0;
            if dg_sprite_event(d, c"mouseenter".as_ptr(), (*d).input_channel, 0) {
                return true;
            }
        }
        // A pending mouseDown already has its target from the displayed
        // frame. Don't let a roll-out replace that channel before dispatch.
        if (*d).mouse_pressed || (*d).mouse_down_dispatch {
            return false;
        }
        if (*d).hover_tick == (*d).ticks {
            return false;
        }
        (*d).hover_tick = (*d).ticks;
        let hit = dg_mouse_hit(d, (*d).mouse_x, (*d).mouse_y);
        if (*d).input_stage == 0 && hit != u32::from((*d).hover_sprite) {
            let old = u32::from((*d).hover_sprite);
            (*d).hover_sprite = hit as u16;
            (*d).input_channel = hit;
            (*d).input_stage = 1;
            if dg_sprite_event(d, c"mouseleave".as_ptr(), old, 0) {
                return true;
            }
            return true;
        }
        false
    }
}

unsafe fn d6_idle(d: *mut dg_runtime_t) -> bool {
    unsafe {
        if (*d).input_stage == 2 {
            (*d).input_stage = 3;
            (*d).pass_event = false;
            if event_with_mask(d, c"idle".as_ptr(), (*d).score[0].script, 0) {
                (*d).idle_handled = true;
            } else {
                (*d).pass_event = true;
            }
            return true;
        }
        if (*d).input_stage == 3 {
            (*d).input_stage = 0;
            let handled = (*d).pass_event && dg_event(d, c"idle".as_ptr(), 0);
            (*d).idle_handled |= handled;
            return handled;
        }
        if dg_p_d10(&(*d).profile)
            && (*d).input_stage == 0
            && (*d).clock >= (*d).frame_deadline.wrapping_add(1_000_000)
        {
            return false;
        }
        let mut due = (*d).idle_tick != (*d).ticks;
        if dg_p_d10(&(*d).profile) {
            due = !(*d).idle_started
                || if (*d).idle_handler_period > 0 {
                    (*d).ticks.wrapping_sub((*d).idle_tick) >= ((*d).idle_handler_period as u32)
                } else {
                    (*d).idle_tick != (*d).ticks
                };
        }
        if (*d).input_stage == 0 && due {
            (*d).idle_tick = (*d).ticks;
            (*d).idle_started = true;
            (*d).idle_handled = false;
            (*d).input_stage = 2;
            if dg_sprite_event(d, c"mousewithin".as_ptr(), u32::from((*d).hover_sprite), 0) {
                (*d).idle_handled = true;
                return true;
            }
            return true;
        }
        false
    }
}

unsafe fn stop_sounds_filtered(
    d: *mut dg_runtime_t,
    shared: *const *const dg_movie_t,
    count: c_uint,
) {
    unsafe {
        let modern = dg_p_modern(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let sound_max = dg_p_sound_channels(&(*d).profile) as usize;
        let can_preserve = d10 && (*d).linked_parent.is_null() && !shared.is_null() && count != 0;
        let shared_slice = if can_preserve {
            core::slice::from_raw_parts(shared, count as usize)
        } else {
            &[]
        };
        for ch in 0..sound_max {
            if can_preserve && (*d).sound_puppet[ch] && (*d).sounds[ch] != 0 {
                let file = (*d).sounds[ch] >> crate::c_abi::DG_ID_FILE_SHIFT;
                let in_shared = shared_slice
                    .iter()
                    .any(|&m| !m.is_null() && u32::from((*m).id) == file);
                let still_busy = (*d)
                    .platform
                    .sound_busy
                    .is_none_or(|f| f((*d).context, ch as u32));
                if in_shared && still_busy {
                    continue;
                }
            }
            if modern {
                dg_cancel_fade(d, ch as u32);
            }
            if (*d).sounds[ch] != 0 || (*d).sound_puppet[ch] {
                if d10 {
                    let owner = (*dg_sound_host(d)).linked_sound_owner[ch];
                    if owner.is_null() || owner == d {
                        dg_play_member(d, ch as u32, core::ptr::null());
                    }
                } else {
                    dg_play_member(d, ch as u32, core::ptr::null());
                }
                (*d).sound_serial[ch] = (*d).sound_serial[ch].wrapping_add(1);
            }
            (*d).sounds[ch] = 0;
            (*d).sound_puppet[ch] = false;
            if d85 {
                (*d).sound_chain[ch] = false;
                (*d).sound_queue_count[ch] = 0;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_stop_sounds(d: *mut dg_runtime_t) {
    unsafe {
        stop_sounds_filtered(d, core::ptr::null(), 0);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_enter(
    d: *mut dg_runtime_t,
    movie: *const dg_movie_t,
    mut frame: c_uint,
    shared: *const *const dg_movie_t,
    count: c_uint,
) -> bool {
    unsafe {
        if (*(*d).values).depth != 0
            || count + 1 > DG_FILES
            || count > LV_SHARED
            || movie.is_null()
        {
            dg_error(
                d,
                c"invalid scene transition".as_ptr(),
                c"state".as_ptr(),
            );
            return false;
        }
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let d5 = dg_p_d5(&(*d).profile);
        if d10 {
            (*d).tell_depth = 0;
            (*d).tell_window = false;
        }
        if d5 && (*d).window_open {
            let stage = c_malloc(core::mem::size_of::<dg_runtime_t>()) as *mut dg_runtime_t;
            if stage.is_null() {
                dg_error(
                    d,
                    c"movie window memory".as_ptr(),
                    c"allocation".as_ptr(),
                );
                return false;
            }
            core::ptr::copy_nonoverlapping(d, stage, 1);
            (*stage).window_open = false;
            (*stage).next_movie[0] = 0;
            (*stage).native_dialog = false;
            let r = (*d).values;
            let snapshot = lv_list(r, LV_ROOTS, (*r).roots.as_ptr(), false);
            (*r).roots[(LV_ROOTS - 1) as usize] = snapshot;
            if (*r).failed {
                c_free(stage as *mut u8);
                return false;
            }
            (*d).suspended_stage = stage as *mut c_void;
            (*d).window_open = false;
            (*d).native_dialog = true;
            (*d).source_paused = false;
            (*r).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize] =
                lv_list(r, 0, core::ptr::null(), false);
        }
        if d10 {
            linked_reset(d);
            dg_flash_dispose(d);
        }
        stop_sounds_filtered(d, shared, count);
        (*d).movie = movie;
        (*d).transition_active = false;
        (*d).palette_active = false;
        (*d).palette_puppet = false;
        (*d).cursor = dg_cursor_t {
            resource: 0,
            image: 0,
            mask: 0,
        };
        if modern && (*d).next_movie_label[0] != 0 {
            let lbl = lv_text((*d).values, (*d).next_movie_label.as_ptr(), false);
            frame = dg_frame_number(d, lbl);
            (*d).next_movie_label[0] = 0;
            if (*(*d).values).failed {
                recover_script_error(d);
            }
            if frame == 0 {
                frame = 1;
            }
        }
        (*(*d).values).current = (*movie).code;
        if extended {
            (*d).behavior_channel = 0;
            (*d).behavior_cursor = 0;
            (*d).cleanup_active = false;
            (*d).ending_sprites = false;
            (*d).beginning_sprites = false;
            (*d).movie_ready = false;
            (*d).quit_requested = false;
            core::ptr::write_bytes((*d).cue_state.as_mut_ptr(), 0, (*d).cue_state.len());
        }
        (*d).loaded[0] = movie;
        (*d).loaded_count = 1;
        (*d).member_cache_id = [0; 64];
        let r = (*d).values;
        (*r).shared_count = 0;
        core::ptr::write_bytes((*r).call_cache.as_mut_ptr(), 0, (*r).call_cache.len());
        (*r).call_generation = (*r).call_generation.wrapping_add(1);
        (*r).name_id_for = core::ptr::null();
        (*r).symbol_for = core::ptr::null();
        core::ptr::write_bytes((*d).mouse_memo.as_mut_ptr(), 0, (*d).mouse_memo.len());
        if modern {
            core::ptr::write_bytes((*d).event_misses.as_mut_ptr(), 0, (*d).event_misses.len());
            core::ptr::write_bytes(
                (*d).event_channels.as_mut_ptr(),
                0,
                (*d).event_channels.len(),
            );
            core::ptr::write_bytes((*d).event_quiet.as_mut_ptr(), 0, (*d).event_quiet.len());
            core::ptr::write_bytes((*d).film_member.as_mut_ptr(), 0, (*d).film_member.len());
            if d10 {
                core::ptr::write_bytes(
                    (*d).linked_channels.as_mut_ptr(),
                    0,
                    (*d).linked_channels.len(),
                );
                core::ptr::write_bytes(
                    (*d).flash_direct_channels.as_mut_ptr(),
                    0,
                    (*d).flash_direct_channels.len(),
                );
                dg_films_dispose(d);
                (*d).film_child_count = 0;
            }
            core::ptr::write_bytes(
                (*d).film_loop_channel.as_mut_ptr(),
                0,
                (*d).film_loop_channel.len(),
            );
            core::ptr::write_bytes(
                (*d).film_channels.as_mut_ptr(),
                0,
                (*d).film_channels.len(),
            );
            core::ptr::write_bytes(
                (*d).film_loop_member.as_mut_ptr(),
                0,
                (*d).film_loop_member.len(),
            );
        }
        core::ptr::write_bytes((*d).seek_changed.as_mut_ptr(), 0, (*d).seek_changed.len());
        if tracks_sprite_spans(&(*d).profile) {
            core::ptr::write_bytes((*d).span_start.as_mut_ptr(), 0, (*d).span_start.len());
        }
        for i in 0..count as usize {
            let sm = *shared.add(i);
            let lc = (*d).loaded_count as usize;
            (*d).loaded_count += 1;
            (*d).loaded[lc] = sm;
            let sc = (*r).shared_count as usize;
            (*r).shared_count += 1;
            (*r).shared[sc] = (*sm).code;
        }
        if d10 {
            d10_window_share(d);
            for i in 0..(*d).flash_object_count as usize {
                (*r).roots[DG_FLASH_ROOT as usize + i] = 0;
            }
            (*d).flash_object_count = 0;
        }
        if extended {
            d6_restore_casts(d);
        }
        reset_score(d);
        core::ptr::write_bytes((*d).sprites.as_mut_ptr(), 0, (*d).sprites.len());
        core::ptr::write_bytes((*d).staged.as_mut_ptr(), 0, (*d).staged.len());
        core::ptr::write_bytes((*d).stage_dirty.as_mut_ptr(), 0, (*d).stage_dirty.len());
        (*d).stage_count = 0;
        (*d).trail_count = 0;
        (*d).order_serial = (*d).order_serial.wrapping_add(1);
        let sprite_limit = dg_p_sprite_limit(&(*d).profile);
        let d7_up = dg_p_d7_up(&(*d).profile);
        for i in 1..sprite_limit {
            let idx = i as usize;
            (*d).sprites[idx].visible = true;
            if modern {
                (*d).sprites[idx].value.loc_z = i as i16;
                (*d).begin_pending[idx] = false;
                (*r).roots[(DG_BEHAVIOR_ROOT + i) as usize] = 0;
            }
            if d7_up {
                (*d).sprites[idx].value.fore = 255;
                (*d).sprites[idx].value.back_rgb = 0xffffff;
            }
            (*d).sprites[idx].value.blend = 100;
            dg_sprite_changed(d, i);
        }
        if modern {
            (*d).stage_color = (*movie).stage_color;
            (*d).score_delay = 0;
            (*d).begin_cursor = 1;
            (*d).hover_sprite = 0;
        }
        if d85 || d10 {
            (*d).frame_script_member = 0;
            (*d).frame_script_begin_pending = false;
            if extended {
                (*d).frame_behaviors = core::ptr::null();
                (*r).roots[DG_BEHAVIOR_ROOT as usize] = 0;
            }
        }
        if d10 {
            (*d).linked_focus = 0;
            (*d).film_sound_sprite = [0; 2];
            (*d).film_sound_pose = [0; 2];
            (*d).film_sound_instance = [0; 2];
        }
        (*d).frame = 0;
        (*d).next_frame = 0;
        (*d).phase = 0;
        (*d).event_cursor = 0;
        (*d).puppet_tempo = 0;
        (*d).tempo = if (*movie).tempo != 0 {
            u32::from((*movie).tempo)
        } else {
            30
        };
        (*d).next_movie[0] = 0;
        (*d).mouse_up_script[0] = 0;
        if extended {
            (*d).mouse_down_script[0] = 0;
            (*d).key_down_script[0] = 0;
            (*d).key_up_script[0] = 0;
            (*d).mouse_down_dispatch = false;
            (*d).text_pending = false;
            (*d).input_stage = 0;
            (*d).text_sprite = 0;
            if d10 {
                (*d).keyboard_focus = 0;
                (*d).key_dispatch_down = false;
            }
            (*d).sel_start = 0;
            (*d).sel_end = 0;
            (*d).idle_tick = u32::MAX;
            (*d).idle_started = false;
            (*d).idle_handled = false;
            core::ptr::write_bytes(
                (*d).sprite_editable.as_mut_ptr(),
                0,
                (*d).sprite_editable.len(),
            );
        }
        if d5 {
            (*d).mouse_down_script[0] = 0;
            (*d).input_event = 0;
            (*d).rollover_sprite = 0;
            (*d).stopped_movie = false;
        }
        (*d).resume_tick = (*d).ticks;
        if !extended {
            (*d).field_count = 0;
            if modern {
                core::ptr::write_bytes((*d).field_fonts.as_mut_ptr(), 0, (*d).field_fonts.len());
                core::ptr::write_bytes(
                    (*d).field_text_changed.as_mut_ptr(),
                    0,
                    (*d).field_text_changed.len(),
                );
                (*d).text_format_count = 0;
                core::ptr::write_bytes(
                    (*d).field_font_changed.as_mut_ptr(),
                    0,
                    (*d).field_font_changed.len(),
                );
                core::ptr::write_bytes(
                    (*d).field_face_changed.as_mut_ptr(),
                    0,
                    (*d).field_face_changed.len(),
                );
                core::ptr::write_bytes(
                    (*d).field_size_changed.as_mut_ptr(),
                    0,
                    (*d).field_size_changed.len(),
                );
            }
        }
        (*d).click_on = 0;
        (*d).drag_sprite = 0;
        (*d).await_release = (*d).mouse_down;
        (*d).mouse_down = false;
        (*d).mouse_pressed = false;
        (*d).mouse_released = false;
        (*d).mouse_up_dispatch = false;
        if !extended {
            for i in DG_FIELD_TEXT_ROOT..(DG_FIELD_COLOR_ROOT + DG_FIELDS) {
                (*r).roots[i as usize] = 0;
            }
        }
        if !dg_seek(d, if frame != 0 { frame } else { 1 }) {
            return false;
        }
        if modern {
            (*d).start_movie_pending = true;
            dg_event(d, c"preparemovie".as_ptr(), 0);
        } else {
            dg_event(d, c"startmovie".as_ptr(), 0);
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_edit_text(
    d: *mut dg_runtime_t,
    channel: c_uint,
    text: *const c_char,
) -> bool {
    unsafe {
        if dg_p_d10(&(*d).profile) && (channel & DG_WINDOW_SPRITE) != 0 {
            if !(*d).window_visible || (*d).window_runtime.is_null() {
                return false;
            }
            let child = dg_window_begin(d);
            if child.is_null() {
                return false;
            }
            let ok = dg_edit_text(child, channel & !DG_WINDOW_SPRITE, text);
            dg_window_end(d);
            if ok {
                (*d).window_focus = true;
            }
            return ok;
        }
        let text_bytes = cstr_bytes(text);
        if channel == 0 || channel >= dg_p_sprite_limit(&(*d).profile) || text_bytes.len() > 20 {
            return false;
        }
        let m = dg_member(d, (*d).sprites[channel as usize].value.member);
        if !dg_text_editable(d, channel) || (*d).text_pending {
            return false;
        }
        let d10 = dg_p_d10(&(*d).profile);
        for &b in text_bytes {
            if d10 && matches!(b, 0xC4 | 0xD6 | 0xDC | 0xDF | 0xE4 | 0xF6 | 0xFC) {
                continue;
            }
            if !(32..=126).contains(&b) || b == b'"' {
                return false;
            }
        }
        let r = (*d).values;
        let before_val = dg_get(r, c"text".as_ptr(), lv_make(LV_MEMBER, (*m).id as i32));
        let before = cstr_bytes(lv_cstr(r, before_val));
        if before != text_bytes {
            write_c_buf(&mut (*d).text_replacement, text_bytes);
            (*d).text_index = 0;
            (*d).text_sprite = channel;
            (*d).text_pending = true;
            (*d).text_reset = true;
        }
        !(*r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_dispatch_begin_sprite(d: *mut dg_runtime_t, channel: c_uint) {
    unsafe {
        let r = (*d).values;
        if channel == 0
            || channel >= dg_p_sprite_limit(&(*d).profile)
            || !(*d).begin_pending[channel as usize]
            || (*r).failed
        {
            return;
        }
        (*d).begin_pending[channel as usize] = false;
        let list = (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
        let previous = (*d).current_event_sprite;
        let prev_begin = (*d).beginning_sprites;
        (*d).current_event_sprite = channel as u16;
        (*d).beginning_sprites = true;
        let count = lv_count(r, list);
        for n in 1..=count {
            if (*r).failed {
                break;
            }
            let instance = lv_at(r, list, n);
            let script = lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), instance);
            let mut owner: *const lv_movie_t = core::ptr::null();
            if !dg_resolve_script(r, script, c"beginsprite".as_ptr(), &mut owner).is_null() {
                let caller = if (*r).depth != 0 {
                    (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize)
                } else {
                    core::ptr::null_mut()
                };
                lv_dispatch_method(
                    r,
                    caller,
                    c"beginsprite".as_ptr(),
                    instance,
                    0,
                    core::ptr::null(),
                );
            }
        }
        (*d).beginning_sprites = prev_begin;
        (*d).current_event_sprite = previous;
    }
}

unsafe fn dispatch_frame_begin_sprite(d: *mut dg_runtime_t) {
    unsafe {
        let r = (*d).values;
        if !(*d).frame_script_begin_pending || (*r).failed {
            return;
        }
        let list = (*r).roots[DG_BEHAVIOR_ROOT as usize];
        if lv_type(list) != LV_LIST || lv_count(r, list) == 0 {
            return;
        }
        (*d).frame_script_begin_pending = false;
        let previous = (*d).current_event_sprite;
        let prev_begin = (*d).beginning_sprites;
        (*d).current_event_sprite = 0;
        (*d).beginning_sprites = true;
        let count = lv_count(r, list);
        for n in 1..=count {
            if (*r).failed {
                break;
            }
            let instance = lv_at(r, list, n);
            let script = lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), instance);
            let mut owner: *const lv_movie_t = core::ptr::null();
            if !dg_resolve_script(r, script, c"beginsprite".as_ptr(), &mut owner).is_null() {
                let caller = if (*r).depth != 0 {
                    (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize)
                } else {
                    core::ptr::null_mut()
                };
                lv_dispatch_method(
                    r,
                    caller,
                    c"beginsprite".as_ptr(),
                    instance,
                    0,
                    core::ptr::null(),
                );
            }
        }
        (*d).beginning_sprites = prev_begin;
        (*d).current_event_sprite = previous;
    }
}

unsafe fn dispatch_pending_begin_sprites(d: *mut dg_runtime_t) {
    unsafe {
        let r = (*d).values;
        let d85 = dg_p_d85(&(*d).profile);
        let sprite_limit = dg_p_sprite_limit(&(*d).profile);
        let frame_behaviors = (*r).roots[DG_BEHAVIOR_ROOT as usize];
        let frame_begin_ready = (d85 || dg_p_d10(&(*d).profile))
            && (*d).frame_script_begin_pending
            && lv_type(frame_behaviors) == LV_LIST
            && lv_count(r, frame_behaviors) > 0;
        if (u32::from((*d).begin_cursor) >= sprite_limit && !frame_begin_ready)
            || ((*d).start_movie_pending && (*r).depth != 0)
        {
            return;
        }
        if d85 {
            (*r).roots[DG_HELD_RESULT_ROOT as usize] = (*r).result;
        }
        if frame_begin_ready {
            dispatch_frame_begin_sprite(d);
        }
        for i in 1..sprite_limit {
            if (*r).failed {
                break;
            }
            if (*d).begin_pending[i as usize] {
                dg_dispatch_begin_sprite(d, i);
            }
        }
        if d85 {
            (*r).result = (*r).roots[DG_HELD_RESULT_ROOT as usize];
            (*r).roots[DG_HELD_RESULT_ROOT as usize] = 0;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_tick(
    d: *mut dg_runtime_t,
    mut x: c_int,
    mut y: c_int,
    mut down: bool,
    budget: c_uint,
) -> bool {
    unsafe {
        let modern = dg_p_modern(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let d5 = dg_p_d5(&(*d).profile);
        if !dg_user_request().is_null() {
            return !(*(*d).values).failed;
        }
        if dg_p_d7_or_d10(&(*d).profile) {
            (*d).mouse_hit_valid = false;
        }
        if d5 && (*d).native_dialog {
            x -= 112;
            y -= 100;
        }
        (*d).ticks = (*d).ticks.wrapping_add(1);
        if d10 {
            window_pointer(d, &mut x, &mut y, &mut down);
        }
        if d5 {
            d5_media_tick(d);
        }
        if d10 {
            d10_video_tick(d);
        }
        if modern {
            let sound_max = dg_p_sound_channels(&(*d).profile) as usize;
            for ch in 0..sound_max {
                if (*d).fade_duration[ch] != 0 {
                    let elapsed = (*d).ticks.wrapping_sub((*d).fade_start[ch]);
                    let duration = (*d).fade_duration[ch];
                    (*d).channel_volume[ch] = if elapsed >= duration {
                        (*d).fade_target[ch]
                    } else {
                        ((u64::from((*d).fade_volume[ch]) * u64::from(duration - elapsed)
                            + u64::from((*d).fade_target[ch]) * u64::from(elapsed))
                            / u64::from(duration)) as u16
                    };
                    if elapsed >= duration && !(*d).fade_restore[ch] {
                        (*d).fade_duration[ch] = 0;
                    }
                }
            }
        }
        (*d).clock = (*d).clock.wrapping_add(1_000_000);
        (*d).mouse_x = x;
        (*d).mouse_y = y;
        if (*d).await_release {
            if !down {
                (*d).await_release = false;
            }
            down = false;
        }
        if d5 && (*d).native_dialog && down && (x < 0 || y < 0 || x >= 416 || y >= 240) {
            let r = (*d).values;
            let global = lv_global_id(r, c"gcontrol".as_ptr());
            if (*r).depth == 0 && global >= 0 {
                lv_start_method(
                    r,
                    (*r).globals[global as usize],
                    c"miawzu".as_ptr(),
                    0,
                    core::ptr::null(),
                );
            }
            down = false;
        }
        if (*d).transition_active {
            (*d).mouse_pressed = down && !(*d).mouse_down;
            (*d).mouse_down = down;
            (*d).mouse_released = false;
            (*d).mouse_up_dispatch = false;
            if (*d).mouse_pressed {
                (*d).await_release = true;
            }
            return dg_service(d, budget);
        }
        let pressed = down && !(*d).mouse_down;
        if pressed {
            (*d).click_x = x;
            (*d).click_y = y;
        }
        if d10 {
            dg_flash_pointer(d, x, y, down);
            if pressed {
                let hit = dg_hit(d, x, y);
                let m = if hit != 0 {
                    dg_member(d, (*d).sprites[hit as usize].value.member)
                } else {
                    core::ptr::null()
                };
                (*d).linked_focus = if !m.is_null() && (*m).type_ == 9 {
                    hit
                } else {
                    0
                };
            }
        }
        if d5 && !down && (*d).mouse_down {
            (*d).mouse_up_sprite = dg_mouse_hit(d, x, y);
        }
        if modern && !down && (*d).mouse_down {
            let click_on = (*d).click_on;
            let inside = click_on != 0 && dg_click_hit(d, x, y) == click_on;
            button_release(d, click_on, inside);
        }
        (*d).mouse_pressed |= pressed;
        (*d).mouse_released |= !down && (*d).mouse_down;
        (*d).mouse_down = down;
        if d85 && pressed {
            (*d).tempo_clicked = true;
        }
        if d10 && (pressed || (!down && (*d).mouse_released)) {
            (*d).last_input_tick = (*d).ticks;
        }
        if pressed {
            if d5 && (*d).score_wait == 128 {
                (*d).score_wait = 0;
            }
            (*d).click_on = dg_click_hit(d, x, y);
            if modern {
                button_press(d, (*d).click_on);
            }
            let click_on = (*d).click_on;
            let s = &(*d).sprites[click_on as usize];
            if click_on != 0 && s.moveable != 0 {
                (*d).drag_sprite = click_on;
                (*d).drag_offset_x = i32::from(s.value.x) - x;
                (*d).drag_offset_y = i32::from(s.value.y) - y;
            }
        }
        if (*d).drag_sprite != 0 {
            let ds = (*d).drag_sprite;
            let s = &mut (*d).sprites[ds as usize] as *mut dg_sprite_t;
            dg_set_position(d, s, x + (*d).drag_offset_x, y + (*d).drag_offset_y);
            dg_sprite_changed(d, ds);
            (*s).auto_mask |= DG_POSITION;
            if !down {
                (*d).drag_sprite = 0;
            }
        }
        dg_service(d, budget)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_clock_advance(
    phase: *mut u64,
    elapsed_us: u64,
    steps: *mut c_uint,
) -> bool {
    unsafe {
        *steps = 0;
        if elapsed_us > (u64::MAX - *phase) / 60 {
            return false;
        }
        *phase += elapsed_us * 60;
        let available = *phase / 1_000_000;
        *steps = if available > 4 { 4 } else { available as u32 };
        *phase -= u64::from(*steps) * 1_000_000;
        true
    }
}

unsafe fn advance_frame(d: *mut dg_runtime_t, next: u32, timed: bool) -> bool {
    unsafe {
        let modern = dg_p_modern(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        if dg_p_extended(&(*d).profile) && d6_queue_cleanup(d, next, true, timed, false) {
            return !(*(*d).values).failed;
        }
        let mut base = if timed && !(*d).frame_stalled {
            (*d).frame_deadline
        } else {
            (*d).clock
        };
        if (*d).clock > base && (*d).clock - base > 1_000_000 {
            base = (*d).clock;
        }
        let remainder = (*d).frame_remainder;
        let tempo = (*d).clock_tempo;
        let sprite_limit = dg_p_sprite_limit(&(*d).profile);
        if modern {
            for word in 0..sprite_limit.div_ceil(32) {
                let mut bits = (*d).film_channels[word as usize];
                let mut n = 0u32;
                while bits != 0 {
                    if (bits & 1) != 0 {
                        let i = word * 32 + n;
                        let s = &mut (*d).sprites[i as usize] as *mut dg_sprite_t;
                        if (*s).value.type_ != 0 {
                            let m = (*d).film_loop_member[i as usize];
                            if d10 {
                                if (*m).source_xtra == 1 {
                                    if !((*m).flash_direct_to_stage != 0
                                        && dg_flash_rate(d, m, s, core::ptr::null_mut()) != 0)
                                    {
                                        if dg_flash_step_sprite(d, s, m) {
                                            dg_sprite_changed(d, i);
                                        }
                                    }
                                    n += 1;
                                    bits >>= 1;
                                    continue;
                                }
                                if (*m).flash_variant_count > 1 {
                                    (*s).flash_clock = ((u32::from((*s).flash_clock) + 1)
                                        % u32::from((*m).flash_variant_count))
                                        as u8;
                                    dg_sprite_changed(d, i);
                                }
                            }
                            if !(*s).film_paused {
                                let old = dg_film_pose(m, s);
                                let fc = u32::from((*m).film_count);
                                (*s).film_frame = if (*m).film_loop != 0 {
                                    (old + 1) % fc
                                } else {
                                    old + u32::from(old + 1 < fc)
                                };
                                if d10 && (*s).film_frame != old {
                                    dg_film_stop_action(m, s);
                                }
                                if (*s).film_frame != old {
                                    dg_sprite_changed(d, i);
                                }
                            }
                        }
                    }
                    n += 1;
                    bits >>= 1;
                }
            }
        } else {
            for i in 1..sprite_limit {
                let s = &mut (*d).sprites[i as usize] as *mut dg_sprite_t;
                if (*s).value.type_ == 0 || (*s).film_paused {
                    continue;
                }
                let m = dg_member(d, (*s).value.member);
                if m.is_null() || (*m).type_ != 2 || (*m).film_count == 0 {
                    continue;
                }
                let old = dg_film_pose(m, s);
                let fc = u32::from((*m).film_count);
                (*s).film_frame = if (*m).film_loop != 0 {
                    (old + 1) % fc
                } else {
                    old + u32::from(old + 1 < fc)
                };
                if (*s).film_frame != old {
                    dg_sprite_changed(d, i);
                }
            }
        }
        if d10 {
            dg_films_present(d, false);
        }
        if !seek_now(d, next) {
            return false;
        }
        (*d).clock_tempo = tempo;
        (*d).frame_remainder = remainder;
        schedule_frame(d, base, !timed);
        (*d).phase = 0;
        (*d).event_cursor = 0;
        true
    }
}

unsafe extern "C" fn d6_cleanup_step(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let locals = (*f).locals;
        let pairs = *locals.add(0);
        let count = lv_count(r, pairs);
        while (*f).pc < count {
            let channel = lv_integer(r, lv_at(r, pairs, (*f).pc + 1)) as u32;
            let list = lv_at(r, pairs, (*f).pc + 2);
            let index = lv_integer(r, *locals.add(5)) as u32;
            if index < lv_count(r, list) {
                *locals.add(5) = lv_num(f64::from(index + 1));
                (*d).current_event_sprite = channel as u16;
                if lv_start_method(
                    r,
                    lv_at(r, list, index + 1),
                    c"endsprite".as_ptr(),
                    0,
                    core::ptr::null(),
                ) {
                    return LV_CALL;
                }
            } else {
                (*f).pc += 2;
                *locals.add(5) = lv_num(0.0);
            }
        }
        (*d).ending_sprites = false;
        let movie = lv_truth(r, *locals.add(4));
        if (*f).pc == count {
            (*f).pc += 1;
            (*d).current_event_sprite = 0;
            if movie && dg_event(d, c"stopmovie".as_ptr(), 0) {
                return LV_CALL;
            }
        }
        (*d).current_event_sprite = lv_integer(r, *locals.add(6)) as u16;
        if movie {
            (*d).movie_ready = true;
            if (*d).quit_requested {
                (*d).quit = true;
            }
        } else if lv_truth(r, *locals.add(2)) {
            advance_frame(
                d,
                lv_integer(r, *locals.add(1)) as u32,
                lv_truth(r, *locals.add(3)),
            );
        } else {
            seek_now(d, lv_integer(r, *locals.add(1)) as u32);
        }
        (*d).cleanup_active = false;
        (*r).result = *locals.add(7);
        // A D8.5 go caller may still be on the VM stack. Install and start
        // destination behaviors before returning control to that caller.
        if !movie && (*r).depth > 1 && dg_p_d85(&(*d).profile) {
            dispatch_pending_begin_sprites(d);
        }
        LV_RETURN
    }
}

struct SyncHandler(lv_handler_t);
unsafe impl Sync for SyncHandler {}
struct SyncMovie(lv_movie_t);
unsafe impl Sync for SyncMovie {}

static D6_CLEANUP_HANDLER: SyncHandler = SyncHandler(lv_handler_t {
    name: c"cleanup".as_ptr(),
    member: 0,
    cast: core::ptr::null(),
    kind: c"MovieScript".as_ptr(),
    arguments: 8,
    locals: 8,
    entry: 0,
    step: Some(d6_cleanup_step),
    local_names: core::ptr::null(),
    property_count: 0,
    property_names: core::ptr::null(),
    code: core::ptr::null(),
    code_size: 0,
});

static D6_CLEANUP_MOVIE: SyncMovie = SyncMovie(lv_movie_t {
    name: c"<D6 cleanup>".as_ptr(),
    count: 1,
    handlers: &D6_CLEANUP_HANDLER.0,
    names: core::ptr::null(),
    doubles: core::ptr::null(),
    handler_order: core::ptr::null(),
    handler_buckets: core::ptr::null(),
    bucket_count: 0,
});

unsafe fn behavior_list_has_handler(
    r: *mut lv_runtime_t,
    list: lv_t,
    name: *const c_char,
) -> bool {
    unsafe {
        if lv_type(list) != LV_LIST {
            return false;
        }
        let count = lv_count(r, list);
        for n in 1..=count {
            let mut receiver = lv_at(r, list, n);
            let mut depth = 0u32;
            while lv_type(receiver) == LV_INSTANCE && depth < 64 {
                let script = lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), receiver);
                let mut owner: *const lv_movie_t = core::ptr::null();
                if !dg_resolve_script(r, script, name, &mut owner).is_null() {
                    return true;
                }
                receiver = lv_get(r, core::ptr::null_mut(), c"ancestor".as_ptr(), receiver);
                depth += 1;
            }
        }
        false
    }
}

unsafe fn d6_queue_cleanup(
    d: *mut dg_runtime_t,
    frame: u32,
    advance: bool,
    timed: bool,
    movie: bool,
) -> bool {
    unsafe {
        if (*d).cleanup_active || (*d).frame == 0 {
            return false;
        }
        let last = if (*(*d).movie).frame_count != 0 {
            u32::from((*(*d).movie).frame_count)
        } else {
            1
        };
        let mut target_frame = frame;
        if !movie {
            if target_frame == 0 || target_frame > last {
                target_frame = if target_frame != 0 { last } else { 1 };
            }
            if target_frame == (*d).frame {
                return false;
            }
        }
        let d85 = dg_p_d85(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let sprite_limit = dg_p_sprite_limit(&(*d).profile);
        let score_limit = sprite_limit + 5;
        let mut target = [core::ptr::null::<dg_behavior_t>(); DG_SPRITES as usize];
        let mut target_count = [0u8; DG_SPRITES as usize];
        let mut target_span = [0u16; DG_SPRITES as usize];
        let mut target_frame_behaviors: *const dg_behavior_t = core::ptr::null();
        let mut target_frame_script: u32 = 0;
        if !movie {
            if target_frame > (*d).frame {
                target_frame_behaviors = (*d).score[0].behaviors;
                target_frame_script = (*d).score[0].script;
                for i in 1..sprite_limit as usize {
                    target[i] = (*d).score[i + 5].behaviors;
                    target_count[i] = (*d).score[i + 5].behavior_count;
                }
            }
            let start_f = if target_frame > (*d).frame {
                (*d).frame + 1
            } else {
                1
            };
            for f in start_f..=target_frame {
                let source = &*(*(*d).movie).frames.add((f - 1) as usize);
                for n in 0..u32::from(source.count) {
                    let delta = &*(*(*d).movie).deltas.add((source.first + n) as usize);
                    let ch = u32::from(delta.channel);
                    if ch == 0 {
                        target_frame_behaviors = delta.value.behaviors;
                        target_frame_script = delta.value.script;
                    } else if ch >= 6 && ch < score_limit {
                        let i = (ch - 5) as usize;
                        target[i] = delta.value.behaviors;
                        target_count[i] = delta.value.behavior_count;
                        if (u32::from(delta.mask) & DG_SPAN) != 0 {
                            target_span[i] = f as u16;
                        }
                    }
                }
            }
        }
        let r = (*d).values;
        let mut pairs: lv_t = 0;
        let mut entries: u32 = 0;
        for i in 1..sprite_limit {
            let idx = i as usize;
            let list = (*r).roots[(DG_BEHAVIOR_ROOT + i) as usize];
            if lv_type(list) != LV_LIST {
                continue;
            }
            if !movie {
                let new_span = target_span[idx] != 0 && !same_sprite_span(
                    &(*d).profile,
                    (*d).span_start[idx],
                    target_span[idx],
                    (*d).sprites[idx].value.behaviors,
                    target[idx],
                );
                if (*d).sprites[idx].value.behaviors == target[idx]
                    && !(new_span && target_count[idx] != 0)
                {
                    continue;
                }
            }
            if !behavior_list_has_handler(r, list, c"endsprite".as_ptr()) {
                continue;
            }
            if lv_type(pairs) == LV_VOID {
                pairs = lv_list(r, 0, core::ptr::null(), false);
            }
            entries += 1;
            lv_set_at(r, pairs, entries, lv_num(f64::from(i)));
            let size = lv_count(r, list);
            let snapshot = lv_list(r, 0, core::ptr::null(), false);
            for n in 1..=size {
                lv_set_at(r, snapshot, n, lv_at(r, list, n));
            }
            entries += 1;
            lv_set_at(r, pairs, entries, snapshot);
        }
        if d85 || d10 {
            let list = (*r).roots[DG_BEHAVIOR_ROOT as usize];
            let frame_replacing = movie
                || target_frame_behaviors != (*d).frame_behaviors
                || target_frame_script != (*d).frame_script_member;
            if frame_replacing && behavior_list_has_handler(r, list, c"endsprite".as_ptr()) {
                if lv_type(pairs) == LV_VOID {
                    pairs = lv_list(r, 0, core::ptr::null(), false);
                }
                entries += 1;
                lv_set_at(r, pairs, entries, lv_num(0.0));
                let size = lv_count(r, list);
                let snapshot = lv_list(r, 0, core::ptr::null(), false);
                for n in 1..=size {
                    lv_set_at(r, snapshot, n, lv_at(r, list, n));
                }
                entries += 1;
                lv_set_at(r, pairs, entries, snapshot);
            }
        }
        if entries == 0 && !movie {
            return false;
        }
        if lv_type(pairs) == LV_VOID {
            pairs = lv_list(r, 0, core::ptr::null(), false);
        }
        let args = [
            pairs,
            lv_num(f64::from(frame)),
            lv_num(if advance { 1.0 } else { 0.0 }),
            lv_num(if timed { 1.0 } else { 0.0 }),
            lv_num(if movie { 1.0 } else { 0.0 }),
            lv_num(0.0),
            lv_num(f64::from((*d).current_event_sprite)),
            (*r).result,
        ];
        (*d).cleanup_active = true;
        (*d).ending_sprites = true;
        lv_start(r, &D6_CLEANUP_MOVIE.0, c"cleanup".as_ptr(), 0, 8, args.as_ptr());
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_transition_ready(d: *const dg_runtime_t) -> bool {
    unsafe {
        (*d).next_movie[0] != 0
            && (*(*d).values).depth == 0
            && (!dg_p_extended(&(*d).profile) || (*d).movie_ready)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_service(d: *mut dg_runtime_t, mut budget: c_uint) -> bool {
    unsafe {
        let r = (*d).values;
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let d5 = dg_p_d5(&(*d).profile);
        let sprite_limit = dg_p_sprite_limit(&(*d).profile);
        if d10
            && !(*r).failed
            && !dg_flash_service(d, if budget != 0 { budget } else { DG_SERVICE_BUDGET })
        {
            return false;
        }
        let mut guard: u32 = 0;
        'service: while guard < 4096 && !(*d).quit {
            let mut should_break = false;
            'step: {
                if transition_waiting(d) {
                    should_break = true;
                    break 'step;
                }
                if (*r).failed && !recover_script_error(d) {
                    should_break = true;
                    break 'step;
                }
                if ((*d).ticks.wrapping_sub((*d).resume_tick) as i32) < 0 {
                    (*d).frame_stalled = true;
                    should_break = true;
                    break 'step;
                }
                if (*d).next_frame != 0 && (!extended || !(*d).cleanup_active) {
                    let next = (*d).next_frame;
                    (*d).next_frame = 0;
                    let timed = (*d).phase >= 2 && (*d).clock >= (*d).frame_deadline;
                    if !advance_frame(d, next, timed) {
                        if (*r).failed && (*r).script_error {
                            break 'step;
                        }
                        should_break = true;
                        break 'step;
                    }
                }
                if extended && !(*d).cleanup_active {
                    dispatch_pending_begin_sprites(d);
                }
                if d85
                    && (*d).next_movie[0] != 0
                    && (*r).depth != 0
                    && (*r).yielded
                    && !(*d).movie_ready
                    && !(*d).cleanup_active
                    && d6_queue_cleanup(d, 0, false, false, true)
                {
                    break 'step;
                }
                if (*r).depth != 0 {
                    if budget == 0 {
                        (*d).frame_stalled = true;
                        should_break = true;
                        break 'step;
                    }
                    let before = (*r).steps;
                    if dg_p_d7_or_d10(&(*d).profile) {
                        (*d).mouse_hit_valid = false;
                    }
                    lv_run(r, budget);
                    let used = (*r).steps.wrapping_sub(before);
                    budget = if used >= budget { 0 } else { budget - used };
                    if (*r).failed {
                        break 'step;
                    }
                    if (*d).next_frame != 0
                        || ((*d).next_movie[0] != 0
                            && (*r).depth != 0
                            && (*r).yielded
                            && (!extended || !(*d).cleanup_active))
                    {
                        break 'step;
                    }
                    if (*r).depth != 0 || (*r).yielded {
                        (*d).frame_stalled = true;
                        should_break = true;
                        break 'step;
                    }
                }
                if extended
                    && ((*d).next_movie[0] != 0 || (*d).quit_requested)
                    && !(*d).movie_ready
                {
                    if d6_queue_cleanup(d, 0, false, false, true) {
                        break 'step;
                    }
                }
                if (*d).next_movie[0] != 0 {
                    if d5 && !(*d).window_open && !(*d).stopped_movie {
                        (*d).stopped_movie = true;
                        if dg_event(d, c"stopmovie".as_ptr(), 0) {
                            break 'step;
                        }
                    }
                    should_break = true;
                    break 'step;
                }
                if extended {
                    if (*d).behavior_cursor != 0 {
                        let list = (*r).roots
                            [(DG_BEHAVIOR_ROOT + u32::from((*d).behavior_channel)) as usize];
                        if u32::from((*d).behavior_cursor) <= lv_count(r, list) {
                            let cur = u32::from((*d).behavior_cursor);
                            (*d).behavior_cursor += 1;
                            let instance = lv_at(r, list, cur);
                            (*d).current_event_sprite = (*d).behavior_channel;
                            lv_start_method(
                                r,
                                instance,
                                (*d).behavior_event.as_ptr(),
                                0,
                                core::ptr::null(),
                            );
                            break 'step;
                        }
                        (*d).behavior_channel = 0;
                        (*d).behavior_cursor = 0;
                    }
                    if cue_dispatch(d) {
                        break 'step;
                    }
                }
                if d85 || d10 {
                    d85_sound_service(d);
                }
                if d5 && (*d).source_paused {
                    should_break = true;
                    break 'step;
                }
                if modern {
                    if (d85 || d10) && (*d).frame_script_begin_pending {
                        (*d).frame_script_begin_pending = false;
                        (*d).current_event_sprite = 0;
                        if frame_event(
                            d,
                            c"beginsprite".as_ptr(),
                            (*d).frame_script_member,
                            EVENT_BEGIN,
                        ) {
                            break 'step;
                        }
                    }
                    if (*d).start_movie_pending {
                        (*d).start_movie_pending = false;
                        if dg_event(d, c"startmovie".as_ptr(), 0) {
                            break 'step;
                        }
                    }
                    while u32::from((*d).begin_cursor) < sprite_limit
                        && !(*d).begin_pending[usize::from((*d).begin_cursor)]
                    {
                        (*d).begin_cursor += 1;
                    }
                    if u32::from((*d).begin_cursor) < sprite_limit {
                        let i = u32::from((*d).begin_cursor);
                        (*d).begin_cursor += 1;
                        (*d).begin_pending[i as usize] = false;
                        if dg_sprite_event(d, c"beginsprite".as_ptr(), i, EVENT_BEGIN) {
                            break 'step;
                        }
                    }
                }
                if extended && d6_input(d) {
                    break 'step;
                }
                if dg_p_cap_keyboard(&(*d).profile)
                    && (*d).key_count != 0
                    && (*d).key_event_tick != (*d).ticks
                {
                    let index = (*d).key_first as usize;
                    let down = (*d).key_events[index].down;
                    if down {
                        (*d).key_code = (*d).key_events[index].code;
                        (*d).key_character = (*d).key_events[index].character;
                    }
                    (*d).key_first = ((index + 1) % 32) as u32;
                    (*d).key_count -= 1;
                    (*d).key_event_tick = (*d).ticks;
                    if d10 {
                        (*d).key_dispatch_down = down;
                        (*d).text_key = 0;
                        (*d).input_channel = (*d).keyboard_focus;
                        (*d).input_stage = 19;
                        break 'step;
                    }
                    if dg_event(
                        d,
                        if down {
                            c"keydown".as_ptr()
                        } else {
                            c"keyup".as_ptr()
                        },
                        0,
                    ) {
                        break 'step;
                    }
                }
                if d5 && d5_input(d) {
                    break 'step;
                }
                if extended && (*d).mouse_pressed {
                    (*d).mouse_pressed = false;
                    (*d).mouse_down_dispatch = true;
                    if (*d).mouse_down_script[0] != 0
                        && dg_event(d, (*d).mouse_down_script.as_ptr(), 0)
                    {
                        break 'step;
                    }
                }
                if if extended {
                    (*d).mouse_down_dispatch
                } else {
                    (*d).mouse_pressed
                } {
                    if extended {
                        (*d).mouse_down_dispatch = false;
                    } else {
                        (*d).mouse_pressed = false;
                    }
                    if d5 {
                        (*d).input_event = 1;
                        (*d).input_stage = 0;
                        (*d).input_channel = (*d).click_on;
                        (*d).pass_event = true;
                        break 'step;
                    } else if modern {
                        if dg_sprite_event(d, c"mousedown".as_ptr(), (*d).click_on, EVENT_DOWN)
                            || ((*d).score[0].script != 0
                                && frame_event(
                                    d,
                                    c"mousedown".as_ptr(),
                                    (*d).score[0].script,
                                    EVENT_DOWN,
                                ))
                            || dg_event(d, c"mousedown".as_ptr(), 0)
                        {
                            break 'step;
                        }
                    } else {
                        let click_on = (*d).click_on;
                        let id = (*d).sprites[click_on as usize].value.script;
                        if (id != 0 && dg_event(d, c"mousedown".as_ptr(), id))
                            || (click_on != 0
                                && dg_event(
                                    d,
                                    c"mousedown".as_ptr(),
                                    (*d).sprites[click_on as usize].value.member,
                                ))
                        {
                            break 'step;
                        }
                    }
                }
                if (*d).mouse_released {
                    (*d).mouse_released = false;
                    if d5 {
                        let hit = (*d).mouse_up_sprite;
                        if hit != 0 {
                            (*d).click_on = hit;
                        }
                        (*d).input_event = 2;
                        (*d).input_stage = 0;
                        (*d).input_channel = hit;
                        (*d).pass_event = true;
                        break 'step;
                    }
                    (*d).mouse_up_dispatch = true;
                    if (*d).mouse_up_script[0] != 0
                        && dg_event(d, (*d).mouse_up_script.as_ptr(), 0)
                    {
                        break 'step;
                    }
                }
                'mouse_up: {
                    if !(*d).mouse_up_dispatch {
                        break 'mouse_up;
                    }
                    (*d).mouse_up_dispatch = false;
                    let hit = dg_click_hit(d, (*d).mouse_x, (*d).mouse_y);
                    if d85 {
                        let pressed_sprite = (*d).click_on;
                        if pressed_sprite != 0 && hit != pressed_sprite {
                            if hit != 0 {
                                (*d).click_on = hit;
                            }
                            if dg_sprite_event(
                                d,
                                c"mouseupoutside".as_ptr(),
                                pressed_sprite,
                                EVENT_UP,
                            ) || ((*d).score[0].script != 0
                                && frame_event(
                                    d,
                                    c"mouseup".as_ptr(),
                                    (*d).score[0].script,
                                    EVENT_UP,
                                ))
                                || dg_event(d, c"mouseup".as_ptr(), 0)
                            {
                                break 'step;
                            }
                            break 'mouse_up;
                        }
                        let linked = if hit != 0 {
                            dg_member(d, (*d).sprites[hit as usize].value.member)
                        } else {
                            core::ptr::null()
                        };
                        let extra = if !linked.is_null() {
                            dg_text_extra(d, (*linked).id)
                        } else {
                            core::ptr::null()
                        };
                        if !extra.is_null() && (*extra).link_count != 0 {
                            if let Some(text_char_at) = (*d).platform.text_char_at {
                                let sprite = &(*d).sprites[hit as usize] as *const dg_sprite_t;
                                let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
                                let mut at: i32 = 0;
                                dg_sprite_rect(d, sprite, &mut l, &mut t, &mut rr, &mut b);
                                let mut quad = [0.0f32; 8];
                                let mut u = 0.0f32;
                                let mut v = 0.0f32;
                                dg_sprite_quad(d, sprite, quad.as_mut_ptr());
                                if rr > l
                                    && b > t
                                    && dg_quad_uv(
                                        quad.as_ptr(),
                                        ((*d).mouse_x as f32) + 0.5f32,
                                        ((*d).mouse_y as f32) + 0.5f32,
                                        &mut u,
                                        &mut v,
                                    )
                                {
                                    if (*sprite).custom_quad {
                                        if (*sprite).flip_h {
                                            u = 1.0 - u;
                                        }
                                        if (*sprite).flip_v {
                                            v = 1.0 - v;
                                        }
                                    }
                                    let mut x = (u * ((rr - l) as f32)) as i32;
                                    let mut y = (v * ((b - t) as f32)) as i32;
                                    if x >= rr - l {
                                        x = rr - l - 1;
                                    }
                                    if y >= b - t {
                                        y = b - t - 1;
                                    }
                                    at = text_char_at((*d).context, (*linked).id, hit, x, y) + 1;
                                }
                                let list = (*r).roots[(DG_BEHAVIOR_ROOT + hit) as usize];
                                let mut started = false;
                                if at > 0 {
                                    for k in 0..(*extra).link_count as usize {
                                        let link = &*(*extra).links.add(k);
                                        if (at as u32) < link.first || (at as u32) > link.last {
                                            continue;
                                        }
                                        let range = [
                                            lv_num(f64::from(link.first as i32)),
                                            lv_num(f64::from(link.last as i32)),
                                        ];
                                        let args = [
                                            lv_text(r, link.data, false),
                                            lv_list(r, 2, range.as_ptr(), false),
                                        ];
                                        (*d).click_on = hit;
                                        (*d).current_event_sprite = hit as u16;
                                        if lv_type(list) == LV_LIST {
                                            let count = lv_count(r, list);
                                            let mut n = 1;
                                            while !started && n <= count {
                                                started = lv_start_method(
                                                    r,
                                                    lv_at(r, list, n),
                                                    c"hyperlinkclicked".as_ptr(),
                                                    2,
                                                    args.as_ptr(),
                                                );
                                                n += 1;
                                            }
                                        }
                                        break;
                                    }
                                }
                                if started {
                                    break 'step;
                                }
                            }
                        }
                    }
                    if hit != 0 {
                        (*d).click_on = hit;
                    }
                    if modern {
                        if dg_sprite_event(d, c"mouseup".as_ptr(), hit, EVENT_UP)
                            || ((*d).score[0].script != 0
                                && frame_event(
                                    d,
                                    c"mouseup".as_ptr(),
                                    (*d).score[0].script,
                                    EVENT_UP,
                                ))
                            || dg_event(d, c"mouseup".as_ptr(), 0)
                        {
                            break 'step;
                        }
                    } else if hit != 0
                        && (((*d).sprites[hit as usize].value.script != 0
                            && dg_event(
                                d,
                                c"mouseup".as_ptr(),
                                (*d).sprites[hit as usize].value.script,
                            ))
                            || dg_event(
                                d,
                                c"mouseup".as_ptr(),
                                (*d).sprites[hit as usize].value.member,
                            ))
                    {
                        break 'step;
                    }
                }
                if extended && d6_idle(d) {
                    break 'step;
                }
                if d10 && (*d).phase == 2 && (*d).event_cursor == 0 && d10_timeouts(d) {
                    break 'step;
                }
                if (*d).phase == 0 {
                    if d5 || d10 {
                        let actors = (*r).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize];
                        if lv_type(actors) != LV_VOID && (*d).actor_cursor < lv_count(r, actors) {
                            (*d).actor_cursor += 1;
                            let actor = lv_at(r, actors, (*d).actor_cursor);
                            lv_start_method(r, actor, c"stepframe".as_ptr(), 0, core::ptr::null());
                            break 'step;
                        }
                    }
                    if d10 {
                        if d10_timeouts(d) {
                            break 'step;
                        }
                        if d85_idle_timeout(d) {
                            break 'step;
                        }
                    }
                    if modern {
                        if (*d).event_cursor == 0 {
                            (*d).event_cursor += 1;
                            if frame_event(
                                d,
                                c"prepareframe".as_ptr(),
                                (*d).score[0].script,
                                EVENT_PREPARE,
                            ) {
                                break 'step;
                            }
                            break 'step;
                        } else if (*d).event_cursor < sprite_limit {
                            if dispatch_phase(
                                d,
                                c"prepareframe".as_ptr(),
                                EVENT_PREPARE,
                                &mut guard,
                            ) {
                                break 'step;
                            }
                            if guard >= 4096 {
                                should_break = true;
                                break 'step;
                            }
                            if (*d).event_cursor < sprite_limit {
                                break 'step;
                            }
                        }
                    }
                    (*d).phase = 1;
                    (*d).event_cursor = 0;
                    if begin_transition(d) {
                        should_break = true;
                        break 'step;
                    }
                } else if (*d).phase == 1 || (*d).phase == 2 {
                    if d5 && (*d).phase == 2 && (*d).event_cursor == 0 && d5_waiting(d) {
                        should_break = true;
                        break 'step;
                    }
                    if (*d).phase == 2
                        && (*d).event_cursor == 0
                        && if d10 && !(*d).linked_parent.is_null() {
                            (*d).linked_frame_serial == (*(*d).linked_parent).frame_serial
                        } else {
                            (*d).clock < (*d).frame_deadline
                        }
                    {
                        if d10 && extended && (*d).idle_handler_period <= 0 && (*d).idle_handled {
                            (*d).idle_started = false;
                            break 'step;
                        }
                        should_break = true;
                        break 'step;
                    }
                    if d85 && (*d).phase == 2 && (*d).event_cursor == 0 {
                        let wait = u32::from((*d).score[1].type_);
                        if (wait == 255 || wait == 254)
                            && (*d)
                                .platform
                                .sound_busy
                                .is_some_and(|f| f((*d).context, if wait == 255 { 0 } else { 1 }))
                        {
                            should_break = true;
                            break 'step;
                        }
                        if wait == 248 && !(*d).tempo_clicked {
                            should_break = true;
                            break 'step;
                        }
                    }
                    let event = if (*d).phase == 1 {
                        c"enterframe".as_ptr()
                    } else {
                        c"exitframe".as_ptr()
                    };
                    let mask = if (*d).phase == 1 {
                        EVENT_ENTER
                    } else {
                        EVENT_EXIT
                    };
                    if extended {
                        if (*d).event_cursor == 0 {
                            (*d).event_cursor = 1;
                        }
                        if (*d).event_cursor < sprite_limit {
                            if dispatch_phase(d, event, mask, &mut guard) {
                                break 'step;
                            }
                            if guard >= 4096 {
                                should_break = true;
                                break 'step;
                            }
                            if (*d).event_cursor < sprite_limit {
                                break 'step;
                            }
                        }
                        if (*d).event_cursor == sprite_limit {
                            (*d).event_cursor += 1;
                            (*d).current_event_sprite = 0;
                            if frame_event(d, event, (*d).score[0].script, mask) {
                                break 'step;
                            }
                        }
                        (*d).phase += 1;
                        (*d).event_cursor = 0;
                    } else if (*d).event_cursor == 0 {
                        (*d).event_cursor += 1;
                        let started = if modern {
                            event_with_mask(d, event, (*d).score[0].script, mask)
                        } else {
                            dg_event(d, event, (*d).score[0].script)
                        };
                        if started {
                            break 'step;
                        }
                    } else if (*d).event_cursor < sprite_limit {
                        if modern {
                            if dispatch_phase(d, event, mask, &mut guard) {
                                break 'step;
                            }
                            if guard >= 4096 {
                                should_break = true;
                                break 'step;
                            }
                            if (*d).event_cursor >= sprite_limit {
                                (*d).phase += 1;
                                (*d).event_cursor = 0;
                            }
                        } else {
                            let i = (*d).event_cursor;
                            (*d).event_cursor += 1;
                            let sc = (*d).sprites[i as usize].value.script;
                            if sc != 0 && dg_event(d, event, sc) {
                                break 'step;
                            }
                        }
                    } else {
                        (*d).phase += 1;
                        (*d).event_cursor = 0;
                    }
                } else {
                    if d10
                        && !(*d).linked_parent.is_null()
                        && ((*d).linked_flags & 32) != 0
                        && (*d).frame >= u32::from((*(*d).movie).frame_count)
                    {
                        (*d).linked_paused = true;
                        should_break = true;
                        break 'step;
                    }
                    let next = if (*d).frame < u32::from((*(*d).movie).frame_count) {
                        (*d).frame + 1
                    } else {
                        1
                    };
                    if !advance_frame(d, next, true) {
                        if (*r).failed && (*r).script_error {
                            break 'step;
                        }
                        should_break = true;
                        break 'step;
                    }
                }
            }
            if should_break {
                break 'service;
            }
            guard += 1;
        }
        if (*r).failed {
            recover_script_error(d);
        }
        if d10 && !(*r).failed {
            let b = if budget != 0 {
                budget
            } else {
                DG_SERVICE_BUDGET
            };
            dg_flash_service(d, b);
            if !(*r).failed {
                linked_update(d, b);
            }
            if !(*r).failed {
                window_update(d, b);
            }
        }
        !(*r).failed
    }
}
