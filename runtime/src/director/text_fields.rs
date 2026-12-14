//! Text fields, text-box chrome/measurement, rich-text format runs, and native
//! button controls.
//!
//! Replaces `runtime/director/text_fields.c` and `runtime/director/buttons.h`.

use core::ffi::{c_char, c_int, c_uint};

use crate::c_abi::{
    DG_BEHAVIOR_ROOT, DG_BUTTON_PUSH, DG_BUTTON_RADIO, DG_FIELD_COLOR_ROOT, DG_FIELD_TEXT_ROOT,
    DG_FIELDS, DG_HELD_RESULT_ROOT, DG_SPRITES, DG_TEXT_PROBE_ROOT, LN_ALIGNMENT, LN_BGCOLOR,
    LN_BORDER, LN_BOXDROPSHADOW, LN_BOXTYPE, LN_CHARSPACING, LN_COLOR, LN_FIXEDLINESPACE, LN_FONT,
    LN_FONTSIZE, LN_FONTSTYLE, LN_FORECOLOR, LN_HEIGHT, LN_MARGIN, LN_RECT, LN_WIDTH, LN_WORDWRAP,
    LV_COLOR, LV_FIELD, LV_LIST, LV_MEMBER, LV_PROPLIST, LV_ROOTS, LV_STRING, LV_SYMBOL, LV_VOID,
    dg_error, dg_hit, dg_member, dg_member_t, dg_runtime_t, dg_sprite_bounds,
    dg_text_box_settings_t, dg_text_format_t, dg_text_style_t, lv_at, lv_byte_count, lv_chunk,
    lv_chunk_count, lv_chunk_range, lv_count, lv_cstr, lv_get, lv_integer, lv_list, lv_num,
    lv_runtime_t, lv_set_at, lv_symbol, lv_t, lv_text, lv_truth,
};
use crate::c_alloc::{c_free, c_malloc};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, dg_p_d85, lv_id, lv_make, lv_name_id, lv_numeric, lv_type, write_c_buf,
};

// Separate from field slots: checkbox state survives text edits, casts and
// window context switches, without consuming the bounded mutable field table.
const DG_BUTTON_STATE_ROOT: usize = (LV_ROOTS - 2) as usize;
const _: () = assert!((DG_BEHAVIOR_ROOT + DG_SPRITES) < (LV_ROOTS - 2));
const _: () = assert!(DG_HELD_RESULT_ROOT < (LV_ROOTS - 2));

const ZERO_FORMAT: dg_text_format_t = dg_text_format_t {
    offset: 0,
    rgb: 0,
    font: 0,
    size: 0,
    face: 0,
    align: 0,
    ascent: 0,
    line_height: 0,
    char_spacing: 0,
    layout_flags: 0,
};

#[inline]
unsafe fn dg_stage_palette(mut d: *const dg_runtime_t) -> *const u32 {
    unsafe {
        while !(*d).linked_parent.is_null() {
            d = (*d).linked_parent;
        }
        if (*d).palette_active {
            (*d).active_palette.as_ptr()
        } else if !(*d).movie.is_null() {
            (*(*d).movie).palette
        } else {
            core::ptr::null()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_field(d: *mut dg_runtime_t, member: u32) -> c_int {
    unsafe {
        for i in 0..(*d).field_count as usize {
            if (*d).field_members[i] == member {
                return i as c_int;
            }
        }
        if (*d).field_count == DG_FIELDS {
            dg_error(d, c"field capacity".as_ptr(), c"exceeded".as_ptr());
            return -1;
        }
        let i = (*d).field_count as usize;
        (*d).field_count += 1;
        (*d).field_members[i] = member;
        (*d).field_patterns[i] = 0;
        let m = dg_member(d, member);
        let r = (*d).values;
        (*r).roots[DG_FIELD_COLOR_ROOT as usize + i] = 0;
        let initial_text = if !m.is_null() && !(*m).text.is_null() {
            (*m).text
        } else {
            c"".as_ptr()
        };
        (*r).roots[DG_FIELD_TEXT_ROOT as usize + i] = lv_text(r, initial_text, false);
        let font_name = if !m.is_null()
            && !(*m).text_style.is_null()
            && !(*(*m).text_style).font_name.is_null()
        {
            cstr_bytes((*(*m).text_style).font_name)
        } else {
            b""
        };
        write_c_buf(&mut (*d).field_fonts[i], font_name);
        (*d).field_text_changed[i] = false;
        (*d).field_font_changed[i] = false;
        (*d).field_face_changed[i] = false;
        (*d).field_size_changed[i] = false;
        (*d).field_scroll[i] = 0;
        (*d).field_sizes[i] = 0;
        (*d).field_align[i] = 0;
        (*d).field_faces[i] = 0;
        (*d).field_line_space[i] = 0;
        (*d).field_char_spacing[i] = 0;
        (*d).field_spacing_changed[i] = false;
        let has_box = !m.is_null() && (*m).text_box_present;
        (*d).field_box_live[i] = has_box;
        (*d).field_box_types[i] = if has_box { (*m).text_box_type } else { 1 };
        (*d).field_margins[i] = if has_box { (*m).text_margin } else { 0 };
        (*d).field_borders[i] = if has_box { (*m).text_border } else { 0 };
        (*d).field_box_shadows[i] = if has_box { (*m).text_box_shadow } else { 0 };
        (*d).field_box_bg[i] = if has_box { (*m).text_box_bg } else { 0xffffff };
        (*d).field_box_paint[i] = has_box;
        (*d).field_word_wrap[i] = !has_box || (*m).text_word_wrap;
        (*d).field_widths[i] = if !m.is_null() { (*m).width } else { 0 };
        (*d).field_heights[i] = if !m.is_null() { (*m).height } else { 0 };
        (*d).field_content_heights[i] = 0;
        (*d).field_measure_revision[i] = 0;
        (*d).field_editable[i] = !m.is_null() && (*m).editable;
        i as c_int
    }
}

// Original8.5 distinguishes intrinsic text bounds from the displayed page:
// fixed/scroll retain pageHeight, while adjust follows wrapped content height.
// Host line placement is shared by visible glyphs, images and text hit testing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_box_settings(
    d: *mut dg_runtime_t,
    id: u32,
    out: *mut dg_text_box_settings_t,
) -> bool {
    unsafe {
        let m = dg_member(d, id);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        let has_box = (*m).text_box_present;
        *out = dg_text_box_settings_t {
            margin: if has_box { u32::from((*m).text_margin) } else { 0 },
            border: if has_box { u32::from((*m).text_border) } else { 0 },
            shadow: if has_box { u32::from((*m).text_box_shadow) } else { 0 },
            bg_rgb: if has_box { (*m).text_box_bg } else { 0xffffff },
            present: has_box,
            wrap: !has_box || (*m).text_word_wrap,
        };
        for i in 0..(*d).field_count as usize {
            if (*d).field_members[i] == id {
                (*out).margin = u32::from((*d).field_margins[i]);
                (*out).border = u32::from((*d).field_borders[i]);
                (*out).shadow = u32::from((*d).field_box_shadows[i]);
                (*out).wrap = (*d).field_word_wrap[i];
                (*out).bg_rgb = (*d).field_box_bg[i];
                (*out).present = (*d).field_box_paint[i];
                break;
            }
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn text_box_property(
    d: *mut dg_runtime_t,
    ln: c_uint,
    id: u32,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if !matches!(
            ln,
            LN_MARGIN | LN_BORDER | LN_BOXDROPSHADOW | LN_WORDWRAP | LN_BGCOLOR
        ) {
            return false;
        }
        let mut settings = dg_text_box_settings_t {
            margin: 0,
            border: 0,
            shadow: 0,
            bg_rgb: 0,
            wrap: false,
            present: false,
        };
        if !dg_text_box_settings(d, id, &mut settings) {
            return false;
        }
        if ln == LN_BGCOLOR {
            *out = lv_make(LV_COLOR, settings.bg_rgb as i32);
            return true;
        }
        let v = match ln {
            LN_MARGIN => f64::from(settings.margin),
            LN_BORDER => f64::from(settings.border),
            LN_BOXDROPSHADOW => f64::from(settings.shadow),
            _ => {
                if settings.wrap {
                    1.0
                } else {
                    0.0
                }
            }
        };
        *out = lv_num(v);
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn text_mouse_line(d: *mut dg_runtime_t) -> c_int {
    unsafe {
        let channel = dg_hit(d, (*d).mouse_x, (*d).mouse_y);
        if channel == 0 || channel >= DG_SPRITES {
            return -1;
        }
        let m = dg_member(d, (*d).sprites[channel as usize].value.member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return -1;
        }
        let (mut l, mut t, mut r, mut b) = (0 as c_int, 0 as c_int, 0 as c_int, 0 as c_int);
        dg_sprite_bounds(d, &(*d).sprites[channel as usize], &mut l, &mut t, &mut r, &mut b);
        let x = (*d).mouse_x - l;
        let y = (*d).mouse_y - t;
        let width = r - l;
        if width <= 0 || b <= t || x < 0 || x >= width || y < 0 || y >= b - t {
            return -1;
        }
        let text = lv_get(
            (*d).values,
            core::ptr::null_mut(),
            c"text".as_ptr(),
            lv_make(LV_MEMBER, (*m).id as i32),
        );
        let lines = lv_chunk_count((*d).values, c"line".as_ptr(), text);
        if lines == 0 {
            return -1;
        }
        let mut index: c_int = -1;
        if let Some(text_char_at) = (*d).platform.text_char_at {
            index = text_char_at((*d).context, (*m).id, channel, x, y);
            // A line remains selectable to the right of its final glyph. Query its
            // first occupied cell instead of requiring ink under the pointer.
            if index < 0 {
                index = text_char_at((*d).context, (*m).id, channel, 0, y);
            }
        }
        if index >= 0 {
            let mut line: u32 = 1;
            if index != 0 {
                let prefix = lv_chunk(
                    (*d).values,
                    c"char".as_ptr(),
                    text,
                    lv_num(1.0),
                    lv_num(f64::from(index)),
                );
                let s = lv_cstr((*d).values, prefix);
                let byte_count = lv_byte_count((*d).values, prefix) as usize;
                for i in 0..byte_count {
                    if *s.add(i) == b'\r' as c_char {
                        line += 1;
                    }
                }
            }
            return line as c_int;
        }
        let pitch = lv_integer(
            (*d).values,
            lv_get(
                (*d).values,
                core::ptr::null_mut(),
                c"lineHeight".as_ptr(),
                lv_make(LV_MEMBER, (*m).id as i32),
            ),
        );
        let mut scroll: c_int = 0;
        for i in 0..(*d).field_count as usize {
            if (*d).field_members[i] == (*m).id {
                scroll = (*d).field_scroll[i];
            }
        }
        let line: u32 = if pitch > 0 {
            ((y + if scroll > 0 { scroll } else { 0 }) / pitch) as u32 + 1
        } else {
            0
        };
        if line != 0 && line <= lines {
            line as c_int
        } else {
            -1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_dimensions(
    d: *mut dg_runtime_t,
    id: u32,
    content: bool,
    width: *mut c_uint,
    height: *mut c_uint,
) -> bool {
    unsafe {
        let m = dg_member(d, id);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        if dg_button_kind(m) != 0 {
            return false;
        }
        for i in 0..(*d).field_count as usize {
            if (*d).field_members[i] == id && (*d).field_box_live[i] {
                *width = u32::from((*d).field_widths[i]);
                if !content && (*d).field_box_types[i] != 1 {
                    *height = u32::from((*d).field_heights[i]);
                    return true;
                }
                let target_rev = (*d).visual_revision.wrapping_add(1);
                if *width != 0 && (*d).field_measure_revision[i] != target_rev {
                    let measured = if let Some(text_height) = (*d).platform.text_height {
                        text_height((*d).context, id, *width)
                    } else {
                        -1
                    };
                    if !(1..=4096).contains(&measured) {
                        dg_error(
                            d,
                            c"text box line measurement unavailable or outside 1..4096 pixels"
                                .as_ptr(),
                            (*m).name,
                        );
                        return true;
                    }
                    (*d).field_content_heights[i] = measured as u16;
                    (*d).field_measure_revision[i] = (*d).visual_revision.wrapping_add(1);
                }
                *height = if content || (*d).field_box_types[i] == 1 {
                    u32::from((*d).field_content_heights[i])
                } else {
                    u32::from((*d).field_heights[i])
                };
                return true;
            }
        }
        *width = u32::from((*m).width);
        *height = u32::from((*m).height);
        if (*m).text_box_present && *width != 0 && (content || (*m).text_box_type == 1) {
            let measured = if let Some(text_height) = (*d).platform.text_height {
                text_height((*d).context, id, *width)
            } else {
                -1
            };
            if !(1..=4096).contains(&measured) {
                dg_error(
                    d,
                    c"source text box line measurement unavailable or outside 1..4096 pixels"
                        .as_ptr(),
                    (*m).name,
                );
            } else {
                *height = measured as c_uint;
            }
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn text_box_accepts_key(
    d: *mut dg_runtime_t,
    id: u32,
    proposed: *const c_char,
) -> bool {
    unsafe {
        let m = dg_member(d, id);
        if m.is_null() {
            return false;
        }
        let mut kind: u32 = if (*m).text_box_present {
            u32::from((*m).text_box_type)
        } else {
            1
        };
        for i in 0..(*d).field_count as usize {
            if (*d).field_members[i] == id {
                kind = u32::from((*d).field_box_types[i]);
            }
        }
        if kind != 4 {
            return true;
        }
        let fi = dg_field(d, id);
        if fi < 0 {
            return false;
        }
        let fi = fi as usize;
        if (*d).field_widths[fi] == 0 || (*d).field_heights[fi] == 0 {
            return false;
        }
        let r = (*d).values;
        if lv_type((*r).roots[DG_TEXT_PROBE_ROOT as usize]) != LV_VOID {
            dg_error(
                d,
                c"recursive limited field measurement".as_ptr(),
                (*m).name,
            );
            return false;
        }
        (*r).roots[DG_TEXT_PROBE_ROOT as usize] = (*r).roots[DG_FIELD_TEXT_ROOT as usize + fi];
        let value = lv_text(r, proposed, false);
        let changed = (*d).field_text_changed[fi];
        (*r).roots[DG_FIELD_TEXT_ROOT as usize + fi] = value;
        (*d).field_text_changed[fi] = true;
        let width = u32::from((*d).field_widths[fi]);
        let height = u32::from((*d).field_heights[fi]);
        let measured = if let Some(text_height) = (*d).platform.text_height {
            text_height((*d).context, id, width)
        } else {
            -1
        };
        let mut accepted = measured >= 1 && (measured as u32) <= height;
        if measured < 1 {
            dg_error(
                d,
                c"limited field line measurement unavailable".as_ptr(),
                (*m).name,
            );
        }
        if accepted && !(*d).field_word_wrap[fi] {
            let mut x: c_int = 0;
            let mut y: c_int = 0;
            let position = lv_chunk_count(r, c"char".as_ptr(), value) + 1;
            let positioned = (*d)
                .platform
                .text_position
                .is_some_and(|tp| tp((*d).context, id, position as c_int, &mut x, &mut y));
            if !positioned {
                dg_error(
                    d,
                    c"limited field caret measurement unavailable".as_ptr(),
                    (*m).name,
                );
                accepted = false;
            } else {
                accepted = x >= 0 && (x as u32) <= width;
            }
        }
        (*r).roots[DG_FIELD_TEXT_ROOT as usize + fi] = (*r).roots[DG_TEXT_PROBE_ROOT as usize];
        (*r).roots[DG_TEXT_PROBE_ROOT as usize] = 0;
        (*d).field_text_changed[fi] = changed;
        accepted && !(*r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn text_box_set(
    d: *mut dg_runtime_t,
    ln: c_uint,
    id: u32,
    value: lv_t,
) -> bool {
    unsafe {
        let m = dg_member(d, id);
        if m.is_null()
            || ((*m).type_ != 3 && (*m).type_ != 7)
            || !matches!(
                ln,
                LN_WIDTH
                    | LN_HEIGHT
                    | LN_RECT
                    | LN_BOXTYPE
                    | LN_MARGIN
                    | LN_BORDER
                    | LN_BOXDROPSHADOW
                    | LN_WORDWRAP
                    | LN_BGCOLOR
            )
        {
            return false;
        }
        let index = dg_field(d, id);
        if index < 0 {
            return true;
        }
        let i = index as usize;
        (*d).field_box_live[i] = true;
        if ln == LN_BGCOLOR {
            let rgb = lv_integer((*d).values, value) as u32;
            let palette = dg_stage_palette(d);
            (*d).field_box_bg[i] =
                if lv_type(value) == LV_COLOR || rgb > 255 || palette.is_null() {
                    rgb & 0xffffff
                } else {
                    *palette.add(rgb as usize)
                };
            (*d).field_box_paint[i] = true;
            return true;
        }
        if ln == LN_WORDWRAP {
            (*d).field_word_wrap[i] = lv_truth((*d).values, value);
            return true;
        }
        if matches!(ln, LN_MARGIN | LN_BORDER | LN_BOXDROPSHADOW) {
            (*d).field_box_paint[i] = true;
            let n = lv_integer((*d).values, value);
            if !(0..=255).contains(&n) {
                dg_error(
                    d,
                    c"text box decoration outside 0..255".as_ptr(),
                    (*m).name,
                );
                return true;
            }
            if ln == LN_MARGIN {
                (*d).field_margins[i] = n as u8;
            } else if ln == LN_BORDER {
                (*d).field_borders[i] = n as u8;
            } else {
                (*d).field_box_shadows[i] = n as u8;
            }
            return true;
        }
        if ln == LN_BOXTYPE {
            let kind = lv_cstr((*d).values, value);
            if cstr_eq_ci(kind, b"adjust") {
                (*d).field_box_types[i] = 1;
            } else if cstr_eq_ci(kind, b"fixed") {
                (*d).field_box_types[i] = 2;
            } else if cstr_eq_ci(kind, b"scroll") {
                (*d).field_box_types[i] = 3;
            } else if cstr_eq_ci(kind, b"limit") {
                (*d).field_box_types[i] = 4;
            } else {
                dg_error(d, c"invalid text boxType".as_ptr(), kind);
            }
            return true;
        }
        let mut width = i32::from((*d).field_widths[i]);
        let mut height = i32::from((*d).field_heights[i]);
        if ln == LN_WIDTH {
            width = lv_integer((*d).values, value);
        } else if ln == LN_HEIGHT {
            height = lv_integer((*d).values, value);
        } else {
            if lv_type(value) != LV_LIST || lv_count((*d).values, value) != 4 {
                dg_error(d, c"invalid text rectangle".as_ptr(), (*m).name);
                return true;
            }
            let r = (*d).values;
            width = lv_integer(r, lv_at(r, value, 3)).wrapping_sub(lv_integer(r, lv_at(r, value, 1)));
            height =
                lv_integer(r, lv_at(r, value, 4)).wrapping_sub(lv_integer(r, lv_at(r, value, 2)));
        }
        if !(0..=4096).contains(&width) || !(0..=4096).contains(&height) {
            dg_error(
                d,
                c"text dimensions outside 0..4096 pixels".as_ptr(),
                (*m).name,
            );
            return true;
        }
        (*d).field_widths[i] = width as u16;
        (*d).field_heights[i] = height as u16;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_button_kind(m: *const dg_member_t) -> c_uint {
    unsafe {
        if !m.is_null()
            && (*m).type_ == 7
            && u32::from((*m).shape) >= DG_BUTTON_PUSH
            && u32::from((*m).shape) <= DG_BUTTON_RADIO
        {
            u32::from((*m).shape)
        } else {
            0
        }
    }
}

unsafe fn button_slot(d: *mut dg_runtime_t, member: u32) -> u32 {
    unsafe {
        let r = (*d).values;
        let state = (*r).roots[DG_BUTTON_STATE_ROOT];
        if lv_type(state) != LV_PROPLIST {
            return 0;
        }
        let count = lv_count(r, state);
        for i in 1..=count {
            if (lv_numeric(lv_at(r, state, i * 2 - 1)) as u32) == member {
                return i;
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_button_hilite(d: *mut dg_runtime_t, member: u32) -> bool {
    unsafe {
        let m = dg_member(d, member);
        if m.is_null() || (*m).type_ != 7 {
            return false;
        }
        let slot = button_slot(d, member);
        let value = if slot != 0 {
            lv_at((*d).values, (*(*d).values).roots[DG_BUTTON_STATE_ROOT], slot * 2)
        } else {
            0
        };
        if lv_type(value) == LV_VOID {
            dg_button_kind(m) != 0 && (*m).filled != 0
        } else {
            lv_truth((*d).values, value)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_button_set_hilite(
    d: *mut dg_runtime_t,
    member: u32,
    value: bool,
) {
    unsafe {
        let m = dg_member(d, member);
        if m.is_null() || (*m).type_ != 7 {
            return;
        }
        if dg_button_hilite(d, member) == value {
            return;
        }
        let r = (*d).values;
        let mut slot = button_slot(d, member);
        if lv_type((*r).roots[DG_BUTTON_STATE_ROOT]) == LV_VOID {
            (*r).roots[DG_BUTTON_STATE_ROOT] = lv_list(r, 0, core::ptr::null(), true);
        }
        let state = (*r).roots[DG_BUTTON_STATE_ROOT];
        if slot == 0 {
            slot = lv_count(r, state) + 1;
            lv_set_at(r, state, slot * 2 - 1, lv_num(f64::from(member)));
        }
        lv_set_at(r, state, slot * 2, lv_num(if value { 1.0 } else { 0.0 }));
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn button_forget(d: *mut dg_runtime_t, member: u32) {
    unsafe {
        let slot = button_slot(d, member);
        if slot != 0 {
            lv_set_at(
                (*d).values,
                (*(*d).values).roots[DG_BUTTON_STATE_ROOT],
                slot * 2,
                0,
            );
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn button_press(d: *mut dg_runtime_t, channel: c_uint) {
    unsafe {
        let m = if channel < DG_SPRITES {
            dg_member(d, (*d).sprites[channel as usize].value.member)
        } else {
            core::ptr::null()
        };
        if dg_button_kind(m) == DG_BUTTON_PUSH {
            dg_button_set_hilite(d, (*m).id, true);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn button_release(d: *mut dg_runtime_t, channel: c_uint, inside: bool) {
    unsafe {
        let m = if channel < DG_SPRITES {
            dg_member(d, (*d).sprites[channel as usize].value.member)
        } else {
            core::ptr::null()
        };
        let kind = dg_button_kind(m);
        if kind == 0 {
            return;
        }
        if kind == DG_BUTTON_PUSH {
            dg_button_set_hilite(d, (*m).id, false);
        } else if inside {
            let next = kind == DG_BUTTON_RADIO || !dg_button_hilite(d, (*m).id);
            dg_button_set_hilite(d, (*m).id, next);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_name_id(r: *mut lv_runtime_t, name: *const c_char) -> c_uint {
    unsafe {
        let ln = lv_name_id(r, name);
        if ln < crate::c_abi::LB_NAME_COUNT {
            return ln;
        }
        if cstr_eq_ci(name, b"textfont") {
            return LN_FONT;
        }
        if cstr_eq_ci(name, b"textsize") {
            return LN_FONTSIZE;
        }
        if cstr_eq_ci(name, b"textstyle") {
            return LN_FONTSTYLE;
        }
        if cstr_eq_ci(name, b"textcolor") {
            return LN_COLOR;
        }
        ln
    }
}

// Initial source runs plus bounded, member-owned formatting overlays. The
// compiler preserves a chunk reference only for formatting property access;
// ordinary chunk expressions remain strings.
unsafe fn format_name_equal(a: *const c_char, b: *const c_char) -> bool {
    unsafe {
        let ab = cstr_bytes(a);
        let bb = cstr_bytes(b);
        let mut an = ab.len();
        let mut bn = bb.len();
        while an > 0 && (ab[an - 1] == b'*' || ab[an - 1] == b' ') {
            an -= 1;
        }
        while bn > 0 && (bb[bn - 1] == b'*' || bb[bn - 1] == b' ') {
            bn -= 1;
        }
        ab[..an].eq_ignore_ascii_case(&bb[..bn])
    }
}

unsafe fn format_font(
    d: *mut dg_runtime_t,
    name: *const c_char,
    id: u32,
    size: u32,
) -> *const dg_text_style_t {
    unsafe {
        let mut best: *const dg_text_style_t = core::ptr::null();
        let mut distance: u32 = u32::MAX;
        for file in 0..(*d).loaded_count as usize {
            let movie = (*d).loaded[file];
            if movie.is_null() {
                continue;
            }
            for j in 0..(*movie).member_count as usize {
                let m = (*movie).members.add(j);
                let styles = [(*m).text_style, (*m).text_insert_style];
                for s in styles {
                    if s.is_null() || (*s).font_id == 0 {
                        continue;
                    }
                    let matched = if !name.is_null() {
                        !(*s).font_name.is_null() && format_name_equal((*s).font_name, name)
                    } else {
                        u32::from((*s).font_id) == id
                    };
                    if matched {
                        let delta = u32::from((*s).size).abs_diff(size);
                        if delta < distance {
                            best = s;
                            distance = delta;
                        }
                    }
                }
            }
        }
        best
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_units(text: *const c_char, bytes: usize) -> c_uint {
    unsafe {
        let mut count: u32 = 0;
        let mut i: usize = 0;
        while i < bytes && *text.add(i) != 0 {
            let p = text.add(i) as *const u8;
            let p0 = *p;
            let mut n: usize = 1;
            let mut units: u32 = 1;
            if (0xc2..=0xdf).contains(&p0) && i + 1 < bytes && (*p.add(1) & 0xc0) == 0x80 {
                n = 2;
            } else if (0xe0..=0xef).contains(&p0)
                && i + 2 < bytes
                && (*p.add(1) & 0xc0) == 0x80
                && (*p.add(2) & 0xc0) == 0x80
            {
                n = 3;
            } else if (0xf0..=0xf4).contains(&p0)
                && i + 3 < bytes
                && (*p.add(1) & 0xc0) == 0x80
                && (*p.add(2) & 0xc0) == 0x80
                && (*p.add(3) & 0xc0) == 0x80
            {
                n = 4;
                units = 2;
            }
            i += n;
            count += units;
        }
        count
    }
}

unsafe fn format_byte(text: *const c_char, units: u32) -> usize {
    unsafe {
        let mut i: usize = 0;
        let mut count: u32 = 0;
        while *text.add(i) != 0 && count < units {
            let p = text.add(i) as *const u8;
            let p0 = *p;
            let mut n: usize = 1;
            if (0xc2..=0xdf).contains(&p0) && *p.add(1) != 0 && (*p.add(1) & 0xc0) == 0x80 {
                n = 2;
            } else if (0xe0..=0xef).contains(&p0)
                && *p.add(1) != 0
                && *p.add(2) != 0
                && (*p.add(1) & 0xc0) == 0x80
                && (*p.add(2) & 0xc0) == 0x80
            {
                n = 3;
            } else if (0xf0..=0xf4).contains(&p0)
                && *p.add(1) != 0
                && *p.add(2) != 0
                && *p.add(3) != 0
                && (*p.add(1) & 0xc0) == 0x80
                && (*p.add(2) & 0xc0) == 0x80
                && (*p.add(3) & 0xc0) == 0x80
            {
                n = 4;
            }
            count += if n == 4 { 2 } else { 1 };
            i += n;
        }
        i
    }
}

unsafe fn format_pool(d: *mut dg_runtime_t, member: u32, count: *mut c_uint) -> u32 {
    unsafe {
        let total = usize::from((*d).text_format_count);
        let mut start: usize = 0;
        while start < total && (*d).text_format_members[start] != member {
            start += 1;
        }
        let mut end = start;
        while end < total && (*d).text_format_members[end] == member {
            end += 1;
        }
        *count = (end - start) as c_uint;
        start as u32
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_formats(
    d: *mut dg_runtime_t,
    member: u32,
    count: *mut c_uint,
) -> *const dg_text_format_t {
    unsafe {
        let start = format_pool(d, member, count);
        if *count != 0 {
            (*d).text_format_runs.as_ptr().add(start as usize)
        } else {
            core::ptr::null()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_clear(d: *mut dg_runtime_t, member: u32) {
    unsafe {
        let total = usize::from((*d).text_format_count);
        let mut at: usize = 0;
        for i in 0..total {
            if (*d).text_format_members[i] != member {
                (*d).text_format_members[at] = (*d).text_format_members[i];
                (*d).text_format_runs[at] = (*d).text_format_runs[i];
                at += 1;
            }
        }
        (*d).text_format_count = at as u16;
    }
}

unsafe fn format_base(d: *mut dg_runtime_t, m: *const dg_member_t, fi: usize) -> dg_text_format_t {
    unsafe {
        let s = if (*d).field_text_changed[fi] && !(*m).text_insert_style.is_null() {
            (*m).text_insert_style
        } else {
            (*m).text_style
        };
        let mut f = dg_text_format_t {
            offset: 0,
            rgb: if !s.is_null() { (*s).color } else { 0 },
            font: if !s.is_null() { (*s).font_id } else { 0 },
            size: if !s.is_null() { (*s).size } else { 12 },
            face: 0,
            align: if !s.is_null() { (*s).align } else { 0 },
            ascent: if !s.is_null() { (*s).ascent } else { 12 },
            line_height: if !s.is_null() { (*s).line_height } else { 15 },
            char_spacing: 0,
            layout_flags: 0,
        };
        if (*m).text_format_count != 0 {
            let idx = if (*d).field_text_changed[fi] {
                usize::from((*m).text_format_count) - 1
            } else {
                0
            };
            f.face = (*(*m).text_formats.add(idx)).face;
            f.char_spacing = (*(*m).text_formats).char_spacing;
        }
        f
    }
}

unsafe fn format_globals(d: *mut dg_runtime_t, fi: usize, f: &mut dg_text_format_t) {
    unsafe {
        if (*d).field_font_changed[fi] {
            let target_size = if f.size != 0 { u32::from(f.size) } else { 12 };
            let mut s = format_font(d, (*d).field_fonts[fi].as_ptr(), 0, target_size);
            if s.is_null() && dg_p_d85(&(*d).profile) {
                s = format_font(d, c"Arial".as_ptr(), 0, target_size);
            }
            if s.is_null() {
                dg_error(
                    d,
                    c"text range font unavailable".as_ptr(),
                    (*d).field_fonts[fi].as_ptr(),
                );
                return;
            }
            let size = if (*s).size != 0 {
                i32::from((*s).size)
            } else {
                12
            };
            f.font = (*s).font_id;
            let effective = if f.size != 0 { i32::from(f.size) } else { 12 };
            f.ascent = ((i32::from((*s).ascent) * effective + size / 2) / size) as i16;
            f.line_height = ((i32::from((*s).line_height) * effective + size / 2) / size) as i16;
        }
        if (*d).field_size_changed[fi] {
            let old = if f.size != 0 { i32::from(f.size) } else { 12 };
            f.size = (*d).field_sizes[fi];
            let effective = if f.size != 0 { i32::from(f.size) } else { 12 };
            f.ascent = ((i32::from(f.ascent) * effective + old / 2) / old) as i16;
            f.line_height = ((i32::from(f.line_height) * effective + old / 2) / old) as i16;
        }
        if (*d).field_align[fi] != 0 {
            f.align = (*d).field_align[fi] - 1;
        }
        if (*d).field_face_changed[fi] {
            f.face = (*d).field_faces[fi];
        }
        if (*d).field_line_space[fi] > 0 {
            f.line_height = (*d).field_line_space[fi];
        }
        if (*d).field_spacing_changed[fi] {
            f.char_spacing = (*d).field_char_spacing[fi];
        }
        let color = (*(*d).values).roots[DG_FIELD_COLOR_ROOT as usize + fi];
        if lv_type(color) != LV_VOID {
            let n = lv_integer((*d).values, color) as u32;
            let palette = dg_stage_palette(d);
            f.rgb = if lv_type(color) == LV_COLOR || n > 255 || palette.is_null() {
                n
            } else {
                *palette.add(n as usize)
            };
        }
    }
}

unsafe fn format_collect(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    fi: usize,
    out: &mut [dg_text_format_t],
) -> usize {
    unsafe {
        let mut count: c_uint = 0;
        let live = dg_text_formats(d, (*m).id, &mut count);
        if !live.is_null() {
            let n = count as usize;
            core::ptr::copy_nonoverlapping(live, out.as_mut_ptr(), n);
            return n;
        }
        let n = if !(*d).field_text_changed[fi] && (*m).text_format_count != 0 {
            let n = usize::from((*m).text_format_count);
            if n > 1024 {
                dg_error(
                    d,
                    c"mutable text formatting capacity".as_ptr(),
                    c"over 1024 runs".as_ptr(),
                );
                return 0;
            }
            core::ptr::copy_nonoverlapping((*m).text_formats, out.as_mut_ptr(), n);
            n
        } else {
            out[0] = format_base(d, m, fi);
            1
        };
        for item in out.iter_mut().take(n) {
            format_globals(d, fi, item);
        }
        if (*(*d).values).failed { 0 } else { n }
    }
}

fn format_at(f: &[dg_text_format_t], count: usize, offset: u32) -> usize {
    let mut i: usize = 0;
    while i + 1 < count && f[i + 1].offset <= offset {
        i += 1;
    }
    i
}

fn format_boundary(f: &mut [dg_text_format_t], count: &mut usize, offset: u32) {
    let i = format_at(f, *count, offset);
    if f[i].offset == offset {
        return;
    }
    f.copy_within((i + 1)..*count, i + 2);
    f[i + 1] = f[i];
    f[i + 1].offset = offset;
    *count += 1;
}

fn format_same(a: &dg_text_format_t, b: &dg_text_format_t) -> bool {
    a.rgb == b.rgb
        && a.font == b.font
        && a.size == b.size
        && a.face == b.face
        && a.align == b.align
        && a.ascent == b.ascent
        && a.line_height == b.line_height
        && a.char_spacing == b.char_spacing
}

unsafe fn format_faces(d: *mut dg_runtime_t, value: lv_t) -> u32 {
    unsafe {
        let mut face: u32 = 0;
        if lv_type(value) == LV_STRING {
            let mut p = lv_cstr((*d).values, value);
            while *p != 0 {
                while *p == b' ' as c_char || *p == b',' as c_char {
                    p = p.add(1);
                }
                let start = p;
                while *p != 0 && *p != b',' as c_char {
                    p = p.add(1);
                }
                let mut length = p.offset_from(start) as usize;
                while length > 0 && *start.add(length - 1) == b' ' as c_char {
                    length -= 1;
                }
                let mut style = [0 as c_char; 32];
                if length >= style.len() {
                    dg_error(d, c"unsupported text fontStyle".as_ptr(), start);
                    return 0;
                }
                core::ptr::copy_nonoverlapping(start, style.as_mut_ptr(), length);
                style[length] = 0;
                let sp = style.as_ptr();
                if cstr_eq_ci(sp, b"bold") {
                    face |= 1;
                } else if cstr_eq_ci(sp, b"italic") {
                    face |= 2;
                } else if cstr_eq_ci(sp, b"underline") {
                    face |= 4;
                } else if cstr_eq_ci(sp, b"strikeout") {
                    face |= 8;
                } else if !cstr_eq_ci(sp, b"plain") {
                    dg_error(d, c"unsupported text fontStyle".as_ptr(), sp);
                    return 0;
                }
            }
            return face;
        }
        if lv_type(value) != LV_LIST {
            dg_error(
                d,
                c"fontStyle requires a style list".as_ptr(),
                c"text range".as_ptr(),
            );
            return 0;
        }
        let count = lv_count((*d).values, value);
        for i in 1..=count {
            let s = lv_cstr((*d).values, lv_at((*d).values, value, i));
            if cstr_eq_ci(s, b"bold") {
                face |= 1;
            } else if cstr_eq_ci(s, b"italic") {
                face |= 2;
            } else if cstr_eq_ci(s, b"underline") {
                face |= 4;
            } else if cstr_eq_ci(s, b"strikeout") {
                face |= 8;
            } else if !cstr_eq_ci(s, b"plain") {
                dg_error(d, c"unsupported text fontStyle".as_ptr(), s);
            }
        }
        face
    }
}

#[inline]
fn format_property(ln: u32) -> bool {
    matches!(
        ln,
        LN_FONT
            | LN_FONTSIZE
            | LN_FONTSTYLE
            | LN_ALIGNMENT
            | LN_COLOR
            | LN_FORECOLOR
            | LN_CHARSPACING
            | LN_FIXEDLINESPACE
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_apply(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    start: c_uint,
    end: c_uint,
    ln: c_uint,
    value: lv_t,
) -> bool {
    unsafe {
        let mut runs = vec![ZERO_FORMAT; 1026];
        let fi = dg_field(d, (*m).id);
        if fi < 0 {
            return false;
        }
        let fi = fi as usize;
        let mut count = format_collect(d, m, fi, &mut runs);
        if count == 0 {
            return false;
        }
        format_boundary(&mut runs, &mut count, start);
        format_boundary(&mut runs, &mut count, end);
        let mut font: *const dg_text_style_t = core::ptr::null();
        let mut face: u32 = 0;
        let n = if matches!(ln, LN_FONT | LN_FONTSTYLE | LN_ALIGNMENT) {
            0
        } else {
            lv_integer((*d).values, value)
        };
        if ln == LN_FONT {
            let name = lv_cstr((*d).values, value);
            let target_size = u32::from(runs[format_at(&runs, count, start)].size);
            font = format_font(d, name, 0, target_size);
            if font.is_null() && dg_p_d85(&(*d).profile) {
                font = format_font(d, c"Arial".as_ptr(), 0, target_size);
            }
            if font.is_null() {
                dg_error(d, c"text range font unavailable".as_ptr(), name);
                return false;
            }
            if start == 0 {
                write_c_buf(&mut (*d).field_fonts[fi], cstr_bytes(name));
            }
        }
        if ln == LN_FONTSTYLE {
            face = format_faces(d, value);
        }
        if (*(*d).values).failed {
            return false;
        }
        if (ln == LN_FONTSIZE && !(0..=255).contains(&n))
            || (ln == LN_FIXEDLINESPACE && !(0..=4096).contains(&n))
            || (ln == LN_CHARSPACING && (n < i32::from(i16::MIN) || n > i32::from(i16::MAX)))
        {
            dg_error(
                d,
                c"text formatting value out of range".as_ptr(),
                c"text range".as_ptr(),
            );
            return false;
        }
        for i in 0..count {
            if (*(*d).values).failed {
                break;
            }
            if runs[i].offset >= start
                && (runs[i].offset < end || (start == end && runs[i].offset == start))
            {
                let f = &mut runs[i];
                if ln == LN_FONT {
                    let base = if (*font).size != 0 {
                        i32::from((*font).size)
                    } else {
                        12
                    };
                    let effective = if f.size != 0 { i32::from(f.size) } else { 12 };
                    f.font = (*font).font_id;
                    f.ascent = ((i32::from((*font).ascent) * effective + base / 2) / base) as i16;
                    if (*d).field_line_space[fi] == 0 {
                        f.line_height =
                            ((i32::from((*font).line_height) * effective + base / 2) / base) as i16;
                    }
                } else if ln == LN_FONTSIZE {
                    let old = if f.size != 0 { i32::from(f.size) } else { 12 };
                    let effective = if n != 0 { n } else { 12 };
                    f.size = n as u8;
                    f.ascent = ((i32::from(f.ascent) * effective + old / 2) / old) as i16;
                    if (*d).field_line_space[fi] == 0 {
                        f.line_height =
                            ((i32::from(f.line_height) * effective + old / 2) / old) as i16;
                    }
                } else if ln == LN_FONTSTYLE {
                    f.face = face as u8;
                } else if ln == LN_ALIGNMENT {
                    let s = lv_cstr((*d).values, value);
                    f.align = if cstr_eq_ci(s, b"center") {
                        1
                    } else if cstr_eq_ci(s, b"right") {
                        2
                    } else if cstr_eq_ci(s, b"full") {
                        3
                    } else {
                        0
                    };
                } else if ln == LN_CHARSPACING {
                    f.char_spacing = n as i16;
                } else if ln == LN_FIXEDLINESPACE {
                    let effective = if f.size != 0 { u32::from(f.size) } else { 12 };
                    let s = format_font(d, core::ptr::null(), u32::from(f.font), effective);
                    let base = if !s.is_null() && (*s).size != 0 {
                        i32::from((*s).size)
                    } else {
                        12
                    };
                    let natural = if !s.is_null() {
                        i32::from((*s).ascent) + i32::from((*s).descent) + i32::from((*s).leading)
                    } else {
                        (effective as i32) * 6 / 5
                    };
                    f.line_height = if n != 0 {
                        n as i16
                    } else {
                        ((natural * (effective as i32) + base / 2) / base) as i16
                    };
                } else {
                    let palette = dg_stage_palette(d);
                    f.rgb = if lv_type(value) == LV_COLOR || n > 255 || n < 0 || palette.is_null() {
                        n as u32
                    } else {
                        *palette.add(n as usize)
                    };
                }
            }
        }
        let mut kept: usize = 0;
        for i in 0..count {
            if kept == 0 || !format_same(&runs[kept - 1], &runs[i]) {
                runs[kept] = runs[i];
                kept += 1;
            }
        }
        let mut old: c_uint = 0;
        let _ = format_pool(d, (*m).id, &mut old);
        if usize::from((*d).text_format_count) - (old as usize) + kept > 1024 {
            dg_error(
                d,
                c"mutable text formatting capacity".as_ptr(),
                c"over 1024 runs".as_ptr(),
            );
            return false;
        }
        format_clear(d, (*m).id);
        for item in runs.iter().take(kept) {
            let at = usize::from((*d).text_format_count);
            (*d).text_format_count += 1;
            (*d).text_format_members[at] = (*m).id;
            (*d).text_format_runs[at] = *item;
        }
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
        !(*(*d).values).failed
    }
}

unsafe fn format_proxy(
    d: *mut dg_runtime_t,
    owner: lv_t,
    member: *mut u32,
    start: *mut c_uint,
    end: *mut c_uint,
    depth: u32,
) -> bool {
    unsafe {
        if lv_type(owner) != LV_PROPLIST {
            return false;
        }
        let r = (*d).values;
        let mut target: lv_t = 0;
        let mut first: lv_t = lv_num(1.0);
        let mut last: lv_t = lv_num(1.0);
        let mut kind: *const c_char = c"char".as_ptr();
        // Ordinary property lists (including Flash object bags) can contain numeric
        // keys and arbitrary `kind` values. Recognize our private owner first.
        let count = lv_count(r, owner);
        for i in 1..=count {
            let key = lv_at(r, owner, i * 2 - 1);
            if matches!(lv_type(key), LV_STRING | LV_SYMBOL)
                && cstr_eq_ci(lv_cstr(r, key), b"_textRange")
            {
                target = lv_at(r, owner, i * 2);
            }
        }
        if lv_type(target) == LV_VOID {
            return false;
        }
        for i in 1..=count {
            let key_value = lv_at(r, owner, i * 2 - 1);
            if !matches!(lv_type(key_value), LV_STRING | LV_SYMBOL) {
                continue;
            }
            let key = lv_cstr(r, key_value);
            let value = lv_at(r, owner, i * 2);
            if cstr_eq_ci(key, b"_textRange") {
                target = value;
            } else if cstr_eq_ci(key, b"kind") {
                kind = lv_cstr(r, value);
            } else if cstr_eq_ci(key, b"first") {
                first = value;
            } else if cstr_eq_ci(key, b"last") {
                last = value;
            }
        }
        if depth >= 8 {
            dg_error(
                d,
                c"nested text formatting range capacity".as_ptr(),
                c"over 8 levels".as_ptr(),
            );
            return true;
        }
        let mut parent_start: c_uint = 0;
        let mut parent_end: c_uint = 0;
        if matches!(lv_type(target), LV_MEMBER | LV_FIELD) {
            *member = lv_id(target) as u32;
        } else if !format_proxy(
            d,
            target,
            member,
            &mut parent_start,
            &mut parent_end,
            depth + 1,
        ) {
            dg_error(
                d,
                c"invalid text formatting range target".as_ptr(),
                c"expected member".as_ptr(),
            );
            return true;
        }
        let m = dg_member(d, *member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            dg_error(
                d,
                c"invalid text formatting member".as_ptr(),
                c"expected text or field".as_ptr(),
            );
            return true;
        }
        let fi = dg_field(d, *member);
        if fi < 0 {
            return true;
        }
        let mut source = (*r).roots[DG_FIELD_TEXT_ROOT as usize + fi as usize];
        let mut text = lv_cstr(r, source);
        if lv_type(target) == LV_PROPLIST {
            let a = format_byte(text, parent_start);
            let b = format_byte(text, parent_end);
            let len = b.saturating_sub(a);
            let part = c_malloc(len + 1) as *mut c_char;
            if part.is_null() {
                dg_error(d, c"text range allocation".as_ptr(), c"failed".as_ptr());
                return true;
            }
            core::ptr::copy_nonoverlapping(text.add(a), part, len);
            *part.add(len) = 0;
            source = lv_text(r, part, false);
            c_free(part as *mut u8);
            text = lv_cstr(r, source);
        }
        let mut a: usize = 0;
        let mut b: usize = 0;
        if cstr_eq_ci(kind, b"char") {
            let mut lo = lv_integer(r, first);
            let mut hi = lv_integer(r, last);
            let text_len = cstr_bytes(text).len();
            let extent = format_units(text, text_len);
            if lo == -30000 {
                lo = extent as i32;
                hi = extent as i32;
            }
            if lo < 1 {
                a = 0;
                b = text_len;
            } else {
                if hi < 1 {
                    hi = lo;
                }
                a = format_byte(text, (lo as u32) - 1);
                b = format_byte(text, hi as u32);
                if b < a {
                    b = a;
                }
            }
        } else {
            let _ = lv_chunk_range(r, kind, source, first, last, &mut a, &mut b);
        }
        *start = parent_start + format_units(text, a);
        *end = parent_start + format_units(text, b);
        true
    }
}

unsafe fn format_palette_index(d: *mut dg_runtime_t, rgb: u32) -> u32 {
    unsafe {
        let palette = dg_stage_palette(d);
        let mut best: u32 = 255;
        let mut distance: u32 = u32::MAX;
        if !palette.is_null() {
            for i in 0..256u32 {
                let p = *palette.add(i as usize);
                let red = ((p >> 16) & 255) as i32 - ((rgb >> 16) & 255) as i32;
                let green = ((p >> 8) & 255) as i32 - ((rgb >> 8) & 255) as i32;
                let blue = (p & 255) as i32 - (rgb & 255) as i32;
                let delta = (red * red + green * green + blue * blue) as u32;
                if delta < distance {
                    best = i;
                    distance = delta;
                }
            }
        }
        best
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_hilite(d: *mut dg_runtime_t, owner: lv_t) -> bool {
    unsafe {
        let mut member: u32 = 0;
        let mut start: c_uint = 0;
        let mut end: c_uint = 0;
        if matches!(lv_type(owner), LV_MEMBER | LV_FIELD) {
            member = lv_id(owner) as u32;
            let m = dg_member(d, member);
            if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
                dg_error(
                    d,
                    c"hilite requires a text member".as_ptr(),
                    c"hilite".as_ptr(),
                );
                return true;
            }
            let fi = dg_field(d, member);
            if fi < 0 {
                return true;
            }
            let text = lv_cstr(
                (*d).values,
                (*(*d).values).roots[DG_FIELD_TEXT_ROOT as usize + fi as usize],
            );
            end = format_units(text, cstr_bytes(text).len());
        } else if !format_proxy(d, owner, &mut member, &mut start, &mut end, 0) {
            dg_error(
                d,
                c"hilite requires a retained member or chunk reference".as_ptr(),
                c"hilite".as_ptr(),
            );
            return true;
        }
        if (*(*d).values).failed {
            return true;
        }
        if (*d).hilite_member != member || (*d).hilite_start != start || (*d).hilite_end != end {
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
        }
        (*d).hilite_member = member;
        (*d).hilite_start = start;
        (*d).hilite_end = end;
        (*d).sel_start = start;
        (*d).sel_end = end;
        true
    }
}

unsafe fn format_face_value(r: *mut lv_runtime_t, classic: bool, face: u32) -> lv_t {
    unsafe {
        const NAMES: [&[u8]; 4] = [b"bold", b"italic", b"underline", b"strikeout"];
        const CNAMES: [*const c_char; 4] = [
            c"bold".as_ptr(),
            c"italic".as_ptr(),
            c"underline".as_ptr(),
            c"strikeout".as_ptr(),
        ];
        if classic {
            let mut text = [0 as c_char; 64];
            let mut n: usize = 0;
            for (i, name) in NAMES.iter().enumerate() {
                if (face & (1u32 << i)) != 0 {
                    if n != 0 && n + 1 < text.len() {
                        text[n] = b',' as c_char;
                        n += 1;
                    }
                    let copy = name.len().min(text.len() - 1 - n);
                    for j in 0..copy {
                        text[n + j] = name[j] as c_char;
                    }
                    n += copy;
                    text[n] = 0;
                }
            }
            return lv_text(
                r,
                if n != 0 {
                    text.as_ptr()
                } else {
                    c"plain".as_ptr()
                },
                false,
            );
        }
        let mut styles = [0 as lv_t; 4];
        let mut n: u32 = 0;
        for (i, &cname) in CNAMES.iter().enumerate() {
            if (face & (1u32 << i)) != 0 {
                styles[n as usize] = lv_symbol(r, cname);
                n += 1;
            }
        }
        if n == 0 {
            styles[0] = lv_symbol(r, c"plain".as_ptr());
            n = 1;
        }
        lv_list(r, n, styles.as_ptr(), false)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_format_property_get(
    r: *mut lv_runtime_t,
    owner: lv_t,
    name: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let ln = format_name_id(r, name);
        if !format_property(ln) {
            return false;
        }
        let mut member: u32 = 0;
        let mut start: c_uint = 0;
        let mut end: c_uint = 0;
        if !format_proxy(d, owner, &mut member, &mut start, &mut end, 0) {
            return false;
        }
        if (*r).failed {
            *out = 0;
            return true;
        }
        let m = dg_member(d, member);
        let mut runs = vec![ZERO_FORMAT; 1026];
        let fi = dg_field(d, member) as usize;
        let count = format_collect(d, m, fi, &mut runs);
        if count == 0 {
            *out = 0;
            return true;
        }
        let f = runs[format_at(&runs, count, start)];
        if ln == LN_FONT {
            let s = format_font(
                d,
                core::ptr::null(),
                u32::from(f.font),
                if f.size != 0 { u32::from(f.size) } else { 12 },
            );
            let font_name = if !s.is_null() && !(*s).font_name.is_null() {
                (*s).font_name
            } else {
                (*d).field_fonts[fi].as_ptr()
            };
            *out = lv_text(r, font_name, false);
        } else if ln == LN_FONTSTYLE {
            *out = format_face_value(r, (*m).text_box_present, u32::from(f.face));
        } else if ln == LN_ALIGNMENT {
            let value = match f.align {
                1 => c"center".as_ptr(),
                2 => c"right".as_ptr(),
                3 => c"full".as_ptr(),
                _ => c"left".as_ptr(),
            };
            *out = if (*m).text_box_present {
                lv_text(r, value, false)
            } else {
                lv_symbol(r, value)
            };
        } else if ln == LN_FORECOLOR {
            *out = lv_num(f64::from(format_palette_index(d, f.rgb)));
        } else if ln == LN_COLOR {
            *out = lv_make(LV_COLOR, f.rgb as i32);
        } else {
            let v = if ln == LN_FONTSIZE {
                f64::from(f.size)
            } else if ln == LN_CHARSPACING {
                f64::from(f.char_spacing)
            } else {
                f64::from(f.line_height)
            };
            *out = lv_num(v);
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_format_property_set(
    r: *mut lv_runtime_t,
    owner: lv_t,
    name: *const c_char,
    value: lv_t,
) -> bool {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let ln = format_name_id(r, name);
        if !format_property(ln) {
            return false;
        }
        let mut member: u32 = 0;
        let mut start: c_uint = 0;
        let mut end: c_uint = 0;
        if !format_proxy(d, owner, &mut member, &mut start, &mut end, 0) {
            return false;
        }
        if !(*r).failed {
            let _ = format_apply(d, dg_member(d, member), start, end, ln, value);
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_member_set(
    d: *mut dg_runtime_t,
    member: u32,
    ln: c_uint,
    value: lv_t,
) -> bool {
    unsafe {
        if !format_property(ln) {
            return false;
        }
        let m = dg_member(d, member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        let mut count: c_uint = 0;
        let _ = format_pool(d, member, &mut count);
        if count == 0
            && ln != LN_CHARSPACING
            && ln != LN_FIXEDLINESPACE
            && !(ln == LN_FONTSIZE && lv_integer((*d).values, value) == 0)
            && !(ln == LN_FONTSTYLE && (*m).text_box_present && lv_type(value) == LV_STRING)
            && !(ln == LN_ALIGNMENT && cstr_eq_ci(lv_cstr((*d).values, value), b"full"))
        {
            return false;
        }
        let fi = dg_field(d, member);
        if fi < 0 {
            return true;
        }
        let fi = fi as usize;
        let text = lv_cstr(
            (*d).values,
            (*(*d).values).roots[DG_FIELD_TEXT_ROOT as usize + fi],
        );
        let extent = format_units(text, cstr_bytes(text).len());
        if !format_apply(d, m, 0, extent, ln, value) {
            return true;
        }
        if ln == LN_FIXEDLINESPACE {
            (*d).field_line_space[fi] = lv_integer((*d).values, value) as i16;
        } else if ln == LN_CHARSPACING {
            (*d).field_char_spacing[fi] = lv_integer((*d).values, value) as i16;
            (*d).field_spacing_changed[fi] = true;
        } else if ln == LN_FONTSIZE {
            (*d).field_sizes[fi] = lv_integer((*d).values, value) as u8;
            (*d).field_size_changed[fi] = true;
        } else if ln == LN_ALIGNMENT {
            let s = lv_cstr((*d).values, value);
            (*d).field_align[fi] = if cstr_eq_ci(s, b"center") {
                2
            } else if cstr_eq_ci(s, b"right") {
                3
            } else if cstr_eq_ci(s, b"full") {
                4
            } else {
                1
            };
        } else if ln == LN_FONTSTYLE {
            (*d).field_faces[fi] = format_faces(d, value) as u8;
            (*d).field_face_changed[fi] = true;
        } else if ln == LN_FONT {
            let s = lv_cstr((*d).values, value);
            write_c_buf(&mut (*d).field_fonts[fi], cstr_bytes(s));
            (*d).field_font_changed[fi] = true;
        } else if ln == LN_COLOR || ln == LN_FORECOLOR {
            (*(*d).values).roots[DG_FIELD_COLOR_ROOT as usize + fi] = value;
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn format_member_get(
    d: *mut dg_runtime_t,
    member: u32,
    ln: c_uint,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if !format_property(ln) {
            return false;
        }
        let m = dg_member(d, member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        let mut count: c_uint = 0;
        let formats = dg_text_formats(d, member, &mut count);
        let r = (*d).values;
        let fi = dg_field(d, member);
        if fi < 0 {
            return true;
        }
        let fi = fi as usize;
        let f = if count != 0 {
            *formats
        } else {
            let mut initial = if !(*d).field_text_changed[fi] && (*m).text_format_count != 0 {
                *(*m).text_formats
            } else {
                format_base(d, m, fi)
            };
            if (*d).field_size_changed[fi] {
                initial.size = (*d).field_sizes[fi];
            }
            if (*d).field_align[fi] != 0 {
                initial.align = (*d).field_align[fi] - 1;
            }
            if (*d).field_face_changed[fi] {
                initial.face = (*d).field_faces[fi];
            }
            if (*d).field_spacing_changed[fi] {
                initial.char_spacing = (*d).field_char_spacing[fi];
            }
            let color = (*r).roots[DG_FIELD_COLOR_ROOT as usize + fi];
            if lv_type(color) != LV_VOID {
                let n = lv_integer(r, color) as u32;
                let palette = dg_stage_palette(d);
                initial.rgb = if lv_type(color) == LV_COLOR || n > 255 || palette.is_null() {
                    n
                } else {
                    *palette.add(n as usize)
                };
            }
            initial
        };
        if ln == LN_FONT {
            *out = lv_text(r, (*d).field_fonts[fi].as_ptr(), false);
            return true;
        }
        if ln == LN_FIXEDLINESPACE {
            *out = lv_num(f64::from((*d).field_line_space[fi]));
            return true;
        }
        if ln == LN_FONTSTYLE {
            *out = format_face_value(r, (*m).text_box_present, u32::from(f.face));
            return true;
        }
        if ln == LN_ALIGNMENT {
            let value = match f.align {
                1 => c"center".as_ptr(),
                2 => c"right".as_ptr(),
                3 => c"full".as_ptr(),
                _ => c"left".as_ptr(),
            };
            *out = if (*m).text_box_present {
                lv_text(r, value, false)
            } else {
                lv_symbol(r, value)
            };
        } else if ln == LN_FORECOLOR {
            *out = lv_num(f64::from(format_palette_index(d, f.rgb)));
        } else if ln == LN_COLOR {
            *out = lv_make(LV_COLOR, f.rgb as i32);
        } else {
            *out = lv_num(if ln == LN_FONTSIZE {
                f64::from(f.size)
            } else {
                f64::from(f.char_spacing)
            });
        }
        true
    }
}

// Carry character formatting through put-before/after/into and deletion.
// `newfulltext` is already constructed by the VM. It remains rooted by the
// field on success; the VM keeps the original member reference in its owner.
fn format_piece(
    source: &[dg_text_format_t],
    count: usize,
    begin: u32,
    end: u32,
    destination: u32,
    out: &mut [dg_text_format_t],
    used: &mut usize,
) {
    if begin >= end {
        return;
    }
    let mut first = source[format_at(source, count, begin)];
    first.offset = destination;
    out[*used] = first;
    *used += 1;
    for item in source.iter().take(count) {
        if item.offset > begin && item.offset < end {
            let mut copy = *item;
            copy.offset = destination + item.offset - begin;
            out[*used] = copy;
            *used += 1;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_format_splice(
    d: *mut dg_runtime_t,
    member: u32,
    kind: *const c_char,
    first: lv_t,
    last: lv_t,
    replacement: lv_t,
    newfulltext: lv_t,
) -> bool {
    unsafe {
        let m = dg_member(d, member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        let r = (*d).values;
        let fi = dg_field(d, member);
        if fi < 0 {
            return true;
        }
        let fi = fi as usize;
        let old_value = (*r).roots[DG_FIELD_TEXT_ROOT as usize + fi];
        let old = lv_cstr(r, old_value);
        let next = lv_cstr(r, newfulltext);
        let old_bytes = cstr_bytes(old).len();
        let new_bytes = cstr_bytes(next).len();
        let mut a: usize = 0;
        let mut b: usize = 0;
        let old_extent = format_units(old, old_bytes);
        let new_extent = format_units(next, new_bytes);
        if cstr_eq_ci(kind, b"char") {
            let mut lo = lv_integer(r, first);
            let mut hi = lv_integer(r, last);
            if lo == -30000 {
                lo = old_extent as i32;
                hi = old_extent as i32;
            }
            if lo < 1 {
                a = 0;
                b = old_bytes;
            } else {
                if hi < 1 {
                    hi = lo;
                }
                a = format_byte(old, (lo as u32) - 1);
                b = format_byte(old, hi as u32);
                if b < a {
                    b = a;
                }
            }
        } else {
            let _ = lv_chunk_range(r, kind, old_value, first, last, &mut a, &mut b);
        }
        let mut start = format_units(old, a);
        let mut end = format_units(old, b);
        if lv_type(replacement) == LV_VOID {
            // Deleting a word includes its following whitespace; item/line deletion
            // may include the preceding delimiter. Derive that extent from the VM's
            // actual result, anchored at the requested range.
            let mut prefix: usize = 0;
            while prefix < a && prefix < new_bytes && *old.add(prefix) == *next.add(prefix) {
                prefix += 1;
            }
            if prefix < a {
                a = prefix;
                start = format_units(old, a);
            }
            end = start + old_extent.saturating_sub(new_extent);
        }
        if end > old_extent
            || u64::from(new_extent) + u64::from(end) < u64::from(old_extent) + u64::from(start)
        {
            dg_error(
                d,
                c"invalid text formatting splice extent".as_ptr(),
                (*m).name,
            );
            return true;
        }
        let inserted = new_extent - (old_extent - (end - start));
        let mut source = vec![ZERO_FORMAT; 1026];
        let mut out = vec![ZERO_FORMAT; 1030];
        let count = format_collect(d, m, fi, &mut source);
        if count == 0 {
            return true;
        }
        // Retain unchanged characters inside replacement chunks too: a put-after
        // expression hands the old chunk plus its appended text to the VM.
        let old_start = format_byte(old, start);
        let old_end = format_byte(old, end);
        let new_start = format_byte(next, start);
        let new_end = format_byte(next, start + inserted);
        let old_span = old_end - old_start;
        let new_span = new_end - new_start;
        let mut prefix: usize = 0;
        while prefix < old_span
            && prefix < new_span
            && *old.add(old_start + prefix) == *next.add(new_start + prefix)
        {
            prefix += 1;
        }
        while prefix > 0
            && prefix < old_span
            && ((*old.add(old_start + prefix) as u8) & 0xc0) == 0x80
        {
            prefix -= 1;
        }
        let mut suffix: usize = 0;
        while suffix < old_span - prefix
            && suffix < new_span - prefix
            && *old.add(old_end - suffix - 1) == *next.add(new_end - suffix - 1)
        {
            suffix += 1;
        }
        while suffix > 0
            && (((*old.add(old_end - suffix) as u8) & 0xc0) == 0x80
                || ((*next.add(new_end - suffix) as u8) & 0xc0) == 0x80)
        {
            suffix -= 1;
        }
        let kept_prefix = format_units(old.add(old_start), prefix);
        let kept_suffix = format_units(old.add(old_end - suffix), suffix);
        let mut used: usize = 0;
        format_piece(&source, count, 0, start + kept_prefix, 0, &mut out, &mut used);
        let middle = start + kept_prefix;
        let middle_end = start + inserted - kept_suffix;
        if middle < middle_end {
            let mut inherit = start + kept_prefix;
            if kept_prefix != 0 {
                inherit -= 1;
            }
            let mut mid = source[format_at(&source, count, inherit)];
            mid.offset = middle;
            out[used] = mid;
            used += 1;
        }
        format_piece(
            &source,
            count,
            end - kept_suffix,
            old_extent,
            start + inserted - kept_suffix,
            &mut out,
            &mut used,
        );
        // The end record carries the member's insertion style independently from
        // the final visible character.
        let mut tail = source[format_at(&source, count, old_extent)];
        tail.offset = new_extent;
        out[used] = tail;
        used += 1;
        if used == 0 || out[0].offset != 0 {
            out.copy_within(0..used, 1);
            out[0] = format_base(d, m, fi);
            out[0].offset = 0;
            used += 1;
        }
        let mut kept: usize = 0;
        for i in 0..used {
            if kept != 0 && out[kept - 1].offset == out[i].offset {
                out[kept - 1] = out[i];
                continue;
            }
            if kept == 0 || !format_same(&out[kept - 1], &out[i]) {
                out[kept] = out[i];
                kept += 1;
            }
        }
        let mut previous: c_uint = 0;
        let _ = format_pool(d, member, &mut previous);
        if usize::from((*d).text_format_count) - (previous as usize) + kept > 1024 {
            dg_error(
                d,
                c"mutable text formatting capacity".as_ptr(),
                c"over 1024 runs".as_ptr(),
            );
            return true;
        }
        format_clear(d, member);
        for item in out.iter().take(kept) {
            let at = usize::from((*d).text_format_count);
            (*d).text_format_count += 1;
            (*d).text_format_members[at] = member;
            (*d).text_format_runs[at] = *item;
        }
        (*r).roots[DG_FIELD_TEXT_ROOT as usize + fi] = newfulltext;
        (*d).field_text_changed[fi] = true;
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
        true
    }
}
