//! Director 6 extensions: mutable text/bitmap/vector casts, fields, and save archives.
//!
//! Replaces `runtime/director/d6.c`.

use core::ffi::c_char;

use crate::c_abi::{
    DG_FIELD_COLOR_ROOT, DG_FIELD_TEXT_ROOT, DG_FIELDS, DG_SPRITES, LN_CERTIFICATE_PRINT_NOTICE,
    LN_CHARPOSTOLOC, LN_COMMANDDOWN, LN_CONTROLDOWN, LN_DONTPASSEVENT, LN_EDITABLE,
    LN_EDITABLETEXT, LN_ERASE, LN_FONTLIST, LN_GO, LN_KEY, LN_KEYBOARDFOCUSSPRITE, LN_KEYCODE,
    LN_LINECOUNT, LN_MEDIA, LN_MOUSEH, LN_MOUSEV, LN_NAME, LN_NEW, LN_NUMBEROFMEMBERS,
    LN_OPEN_WINDOW_TRAP, LN_OPTIONDOWN, LN_PASS, LN_PUPPETTRANSITION, LN_QUIT,
    LN_RIGHTMOUSEDOWN, LN_RIGHTMOUSEUP, LN_RUNMODE, LN_SAVE, LN_SELEND, LN_SELSTART, LN_SHIFTDOWN,
    LN_TELL_WINDOW, LN_UNLOADMEMBER, LN_UPDATESTAGE, LV_CASTLIB, LV_FIELD, LV_MEMBER, LV_SPRITE,
    LV_SYMBOL, LV_VOID, button_forget, d10_cast_store, d10_castlib, dg_button_kind,
    dg_cast_images_count, dg_cast_images_erase, dg_cast_images_restore, dg_cast_images_write,
    dg_cast_t, dg_error, dg_field, dg_imaging_changed, dg_imaging_copy, dg_imaging_member,
    dg_imaging_read, dg_loaded, dg_member, dg_member_t, dg_runtime_t, dg_script_error,
    dg_sound_host, dg_style_advance, dg_text_style_t, dg_vector_shape_t, format_clear, lv_cstr,
    lv_integer, lv_list, lv_num, lv_point, lv_t, lv_text, lv_truth, puppet_transition,
};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, dg_id, dg_id_cast, dg_id_file, dg_p_cap_keyboard, dg_p_d10,
    dg_p_d10_family, dg_p_modern, dg_utf8_next, lv_id, lv_make, lv_name_id, lv_type, write_c_buf,
};

#[inline]
fn d6_u16(p: &[u8]) -> u32 {
    (u32::from(p[0]) << 8) | u32::from(p[1])
}

#[inline]
fn d6_put16(p: &mut [u8], n: u32) {
    p[0] = (n >> 8) as u8;
    p[1] = n as u8;
}

struct SyncVectorShape(dg_vector_shape_t);
unsafe impl Sync for SyncVectorShape {}

static D6_DEFAULT_VECTOR_SHAPE: SyncVectorShape = SyncVectorShape(dg_vector_shape_t {
    vertex_count: 0,
    vertices: core::ptr::null(),
    handles: core::ptr::null(),
    handle_flags: core::ptr::null(),
    stroke_width: 1.0,
    stroke: 0,
    fill: 0,
    filled: true,
    closed: true,
    fixed_reg_point: false,
});

// A zero id frees a slot. A nonzero id with type zero hides an immutable
// packaged bitmap until that member number is reused or the cast is reloaded.
pub(super) unsafe fn member_slot(d: *mut dg_runtime_t, id: u32) -> Option<usize> {
    unsafe {
        let n = (*d).dynamic_count as usize;
        let slots = &(*d).dynamic_members;
        if let Some(i) = (0..n).find(|&i| slots[i].member.id == id) {
            return Some(i);
        }
        if let Some(i) = (0..n).find(|&i| slots[i].member.id == 0) {
            return Some(i);
        }
        if n == slots.len() {
            return None;
        }
        (*d).dynamic_count += 1;
        Some(n)
    }
}

pub(super) unsafe fn erase_member(d: *mut dg_runtime_t, id: u32) -> bool {
    unsafe {
        if id == 0 {
            return dg_p_d10(&(*d).profile);
        }
        let base = super::core::packaged_member(d, id);
        let bitmap = dg_p_d10(&(*d).profile) && !base.is_null() && (*base).type_ == 1;
        let slot = if bitmap {
            member_slot(d, id)
        } else {
            (0..(*d).dynamic_count as usize).find(|&i| (*d).dynamic_members[i].member.id == id)
        };
        let Some(slot) = slot else {
            return dg_p_d10(&(*d).profile) && dg_member(d, id).is_null();
        };
        if dg_p_d10(&(*d).profile) {
            dg_cast_images_erase(d, id);
        }
        d6_erase_field(d, id);
        let entry = &mut (*d).dynamic_members[slot];
        entry.member = core::mem::zeroed();
        entry.name[0] = 0;
        if bitmap {
            entry.member.id = id;
        }
        super::imaging::invalidate_bitmap(d, id);
        true
    }
}

unsafe fn font_list(d: *mut dg_runtime_t) -> lv_t {
    unsafe {
        // Match the font sources used by text_fields::format_font. A family
        // may appear at several sizes and as both text and insertion style.
        let r = (*d).values;
        let mut families = Vec::new();
        for i in 0..(*d).loaded_count as usize {
            let movie = (*d).loaded[i];
            if movie.is_null() {
                continue;
            }
            for j in 0..(*movie).member_count as usize {
                let m = &*(*movie).members.add(j);
                for style in [m.text_style, m.text_insert_style] {
                    if style.is_null() || (*style).font_id == 0 {
                        continue;
                    }
                    let name = (*style).font_name;
                    if !name.is_null() && *name != 0
                        && !families.iter().any(|&s| cstr_bytes(s).eq_ignore_ascii_case(cstr_bytes(name)))
                    {
                        families.push(name);
                    }
                }
            }
        }
        let fonts: Vec<_> = families.into_iter().map(|name| lv_text(r, name, false)).collect();
        lv_list(r, fonts.len() as u32, fonts.as_ptr(), false)
    }
}

unsafe fn d6_new_member(
    d: *mut dg_runtime_t,
    file: u32,
    cast: u32,
    mut number: u32,
    ty: u32,
) -> *mut dg_member_t {
    unsafe {
        let movie = dg_loaded(d, file);
        let d10_types = dg_p_d10(&(*d).profile) && matches!(ty, 1 | 6 | 8 | 15);
        if movie.is_null() || (ty != 3 && ty != 7 && !d10_types) {
            dg_error(
                d,
                c"dynamic text cast capacity/type".as_ptr(),
                c"unsupported".as_ptr(),
            );
            return core::ptr::null_mut();
        }
        if number == 0 {
            let mv = &*movie;
            for i in 0..mv.member_count as usize {
                let m = &*mv.members.add(i);
                if u32::from(m.cast) == cast && number < u32::from(m.number) && !dg_member(d, m.id).is_null() {
                    number = u32::from(m.number);
                }
            }
            for i in 0..(*d).dynamic_count as usize {
                let m = &(*d).dynamic_members[i].member;
                if m.type_ != 0
                    && dg_id_file(m.id) == file
                    && u32::from(m.cast) == cast
                    && number < u32::from(m.number)
                {
                    number = u32::from(m.number);
                }
            }
            number += 1;
        }
        if number > 65535 {
            dg_error(d, c"dynamic member number".as_ptr(), c"invalid".as_ptr());
            return core::ptr::null_mut();
        }
        let target_id = dg_id(file, cast, number);
        if !dg_member(d, target_id).is_null()
            && !(0..(*d).dynamic_count as usize).any(|i| (*d).dynamic_members[i].member.id == target_id)
        {
            dg_error(d, c"dynamic member number".as_ptr(), c"invalid".as_ptr());
            return core::ptr::null_mut();
        }
        let Some(slot) = member_slot(d, target_id) else {
            dg_error(d, c"dynamic member capacity".as_ptr(), c"exceeded".as_ptr());
            return core::ptr::null_mut();
        };
        if (*d).dynamic_members[slot].member.id != 0 {
            if dg_p_d10(&(*d).profile) {
                dg_cast_images_erase(d, target_id);
            }
            d6_erase_field(d, target_id);
        }
        (*d).dynamic_members[slot].name[0] = 0;
        let name_ptr = (*d).dynamic_members[slot].name.as_ptr();
        let m = &mut (*d).dynamic_members[slot].member as *mut dg_member_t;
        core::ptr::write_bytes(m, 0, 1);
        (*m).id = target_id;
        (*m).number = number as u16;
        (*m).cast = cast as u16;
        (*m).type_ = ty as u16;
        (*m).name = name_ptr;
        (*m).text = c"".as_ptr();
        (*m).asset = c"".as_ptr();
        if ty == 15 {
            (*m).source_xtra = 2;
            (*m).vector_shape = &D6_DEFAULT_VECTOR_SHAPE.0;
        }
        m
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_erase_field(d: *mut dg_runtime_t, id: u32) {
    unsafe {
        if dg_p_modern(&(*d).profile) {
            button_forget(d, id);
        }
        format_clear(d, id);
        let dr = &mut *d;
        for i in 0..dr.field_count as usize {
            if dr.field_members[i] == id {
                dr.field_count -= 1;
                let last = dr.field_count as usize;
                dr.field_members[i] = dr.field_members[last];
                let r = &mut *dr.values;
                r.roots[DG_FIELD_TEXT_ROOT as usize + i] =
                    r.roots[DG_FIELD_TEXT_ROOT as usize + last];
                r.roots[DG_FIELD_COLOR_ROOT as usize + i] =
                    r.roots[DG_FIELD_COLOR_ROOT as usize + last];
                dr.field_fonts[i] = dr.field_fonts[last];
                dr.field_text_changed[i] = dr.field_text_changed[last];
                dr.field_scroll[i] = dr.field_scroll[last];
                dr.field_font_changed[i] = dr.field_font_changed[last];
                dr.field_sizes[i] = dr.field_sizes[last];
                dr.field_align[i] = dr.field_align[last];
                dr.field_faces[i] = dr.field_faces[last];
                dr.field_face_changed[i] = dr.field_face_changed[last];
                dr.field_size_changed[i] = dr.field_size_changed[last];
                dr.field_line_space[i] = dr.field_line_space[last];
                dr.field_char_spacing[i] = dr.field_char_spacing[last];
                dr.field_spacing_changed[i] = dr.field_spacing_changed[last];
                dr.field_box_live[i] = dr.field_box_live[last];
                dr.field_box_types[i] = dr.field_box_types[last];
                dr.field_margins[i] = dr.field_margins[last];
                dr.field_borders[i] = dr.field_borders[last];
                dr.field_box_shadows[i] = dr.field_box_shadows[last];
                dr.field_word_wrap[i] = dr.field_word_wrap[last];
                dr.field_box_bg[i] = dr.field_box_bg[last];
                dr.field_box_paint[i] = dr.field_box_paint[last];
                dr.field_widths[i] = dr.field_widths[last];
                dr.field_heights[i] = dr.field_heights[last];
                dr.field_content_heights[i] = dr.field_content_heights[last];
                dr.field_measure_revision[i] = dr.field_measure_revision[last];
                dr.field_editable[i] = dr.field_editable[last];
                dr.field_members[last] = 0;
                r.roots[DG_FIELD_TEXT_ROOT as usize + last] = 0;
                r.roots[DG_FIELD_COLOR_ROOT as usize + last] = 0;
                dr.field_fonts[last] = [0; 64];
                dr.field_text_changed[last] = false;
                dr.field_editable[last] = false;
                dr.field_scroll[last] = 0;
                dr.field_font_changed[last] = false;
                dr.field_sizes[last] = 0;
                dr.field_align[last] = 0;
                return;
            }
        }
    }
}

unsafe fn d6_member_editable(d: *mut dg_runtime_t, m: *const dg_member_t) -> bool {
    unsafe {
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        let dr = &*d;
        for i in 0..dr.field_count as usize {
            if dr.field_members[i] == (*m).id {
                return dr.field_editable[i];
            }
        }
        (*m).editable
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_text_editable(d: *mut dg_runtime_t, sprite: u32) -> bool {
    unsafe {
        if sprite == 0 || sprite >= DG_SPRITES {
            return false;
        }
        let s = &(*d).sprites[sprite as usize];
        let m = dg_member(d, s.value.member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return false;
        }
        if dg_button_kind(m) != 0 {
            return false;
        }
        let ov = (*d).sprite_editable[sprite as usize];
        if ov != 0 {
            ov > 0
        } else {
            (s.value.flags & 64) != 0 || d6_member_editable(d, m)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_text(d: *mut dg_runtime_t, m: *const dg_member_t) -> *const c_char {
    unsafe {
        if m.is_null() {
            return c"".as_ptr();
        }
        let dr = &*d;
        for i in 0..dr.field_count as usize {
            if dr.field_members[i] == (*m).id {
                let val = (*dr.values).roots[DG_FIELD_TEXT_ROOT as usize + i];
                return lv_cstr(dr.values, val);
            }
        }
        if !(*m).text.is_null() {
            (*m).text
        } else {
            c"".as_ptr()
        }
    }
}

unsafe fn d6_kerning(style: *const dg_text_style_t, first: u32, second: u32) -> f32 {
    unsafe {
        let st = &*style;
        for i in 0..st.kerning_count as usize {
            let pair = st.kerning.add(i * 3);
            if (*pair as i32 as u32) == first && (*pair.add(1) as i32 as u32) == second {
                return (*pair.add(2) as f32) * (f32::from(st.size)) / 127.0;
            }
        }
        0.0
    }
}

unsafe fn d6_char_position(d: *mut dg_runtime_t, m: *const dg_member_t, position: i32) -> lv_t {
    unsafe {
        if !m.is_null() {
            if let Some(tp) = (*d).platform.text_position {
                let mut x = 0i32;
                let mut y = 0i32;
                if tp((*d).context, (*m).id, position, &mut x, &mut y) {
                    return lv_point((*d).values, f64::from(x), f64::from(y));
                }
                if (*(*d).values).failed {
                    return 0;
                }
            }
        }
        if dg_p_d10_family(&(*d).profile)
            && !m.is_null()
            && !(*m).text_style.is_null()
            && (*(*m).text_style).advances.is_null()
        {
            let style = &*(*m).text_style;
            let text = cstr_bytes(d6_text(d, m));
            let mut line: u32 = 0;
            let mut column: u32 = 0;
            let limit = (position - 1).max(0) as usize;
            for &b in text.iter().take(limit) {
                if b == b'\r' || b == b'\n' {
                    column = 0;
                    line += 1;
                    continue;
                }
                column += 1;
            }
            if let Some(trace) = (*d).platform.trace {
                let mut note = [0 as c_char; 96];
                let s = format!("TEXT_METRICS_PENDING member={}", (*m).id);
                write_c_buf(&mut note, s.as_bytes());
                trace((*d).context, note.as_ptr());
            }
            return lv_point(
                (*d).values,
                f64::from((column * u32::from(style.size) / 2) as i32),
                f64::from((line as i32) * i32::from(style.line_height)),
            );
        }
        if m.is_null() || (*m).text_style.is_null() || (*(*m).text_style).advances.is_null() {
            dg_error(
                d,
                c"text character metrics".as_ptr(),
                c"unavailable".as_ptr(),
            );
            return 0;
        }
        let style = (*m).text_style;
        if dg_p_d10_family(&(*d).profile) {
            let text = cstr_bytes(d6_text(d, m));
            let mut pos = 0usize;
            let mut x = 0.0f32;
            let mut line: u32 = 0;
            let mut last: u32 = 0;
            let mut i = 0i32;
            while pos < text.len() && i < position - 1 {
                let cp = dg_utf8_next(text, &mut pos);
                if cp == u32::from(b'\r') || cp == u32::from(b'\n') {
                    x = 0.0;
                    if cp == u32::from(b'\r') || i == 0 || last != u32::from(b'\r') {
                        line += 1;
                    }
                    last = cp;
                    i += 1;
                    continue;
                }
                last = cp;
                x += dg_style_advance(style, cp) as f32;
                if (32..=126).contains(&cp) {
                    let mut peek = pos;
                    let next_cp = if peek < text.len() {
                        dg_utf8_next(text, &mut peek)
                    } else {
                        0
                    };
                    if (32..=126).contains(&next_cp) {
                        x += d6_kerning(style, cp, next_cp);
                    }
                }
                i += 1;
            }
            return lv_point(
                (*d).values,
                f64::from(x as i32),
                f64::from((line as i32) * i32::from((*style).line_height)),
            );
        }
        let text = cstr_bytes(d6_text(d, m));
        let mut x = 0.0f32;
        let mut line: u32 = 0;
        let limit = (position - 1).max(0) as usize;
        for (i, &b) in text.iter().take(limit).enumerate() {
            if b == b'\r' || b == b'\n' {
                x = 0.0;
                if b == b'\r' || i == 0 || text[i - 1] != b'\r' {
                    line += 1;
                }
                continue;
            }
            if !(32..=126).contains(&b) {
                dg_error(
                    d,
                    c"controller text metrics".as_ptr(),
                    c"non-ASCII character".as_ptr(),
                );
                break;
            }
            let next_b = text.get(i + 1).copied().unwrap_or(0);
            x += f32::from(*(*style).advances.add((b - 32) as usize))
                + d6_kerning(style, u32::from(b), u32::from(next_b));
        }
        lv_point(
            (*d).values,
            f64::from(x as i32),
            f64::from((line as i32) * i32::from((*style).line_height)),
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_get(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let otype = lv_type(owner);
        if otype == LV_VOID {
            if ln == LN_RIGHTMOUSEDOWN || ln == LN_RIGHTMOUSEUP {
                let v = if ln == LN_RIGHTMOUSEDOWN {
                    (*d).right_mouse_down
                } else {
                    !(*d).right_mouse_down
                };
                *out = lv_num(if v { 1.0 } else { 0.0 });
                return true;
            }
            if ln == LN_RUNMODE {
                *out = lv_text(r, c"Projector".as_ptr(), false);
                return true;
            }
            if matches!(
                ln,
                LN_OPTIONDOWN | LN_CONTROLDOWN | LN_COMMANDDOWN | LN_SHIFTDOWN
            ) {
                if dg_p_cap_keyboard(&(*d).profile) {
                    let kb = if dg_p_d10(&(*d).profile) {
                        dg_sound_host(d)
                    } else {
                        d
                    };
                    let (key, right): (usize, usize) = match ln {
                        LN_OPTIONDOWN => (58, 61),
                        LN_SHIFTDOWN => (56, 60),
                        _ => (59, 62),
                    };
                    let mut held = (((*kb).keys_down[key >> 5] & (1u32 << (key & 31))) != 0)
                        || (((*kb).keys_down[right >> 5] & (1u32 << (right & 31))) != 0);
                    if ln == LN_COMMANDDOWN {
                        held |= (((*kb).keys_down[55 >> 5] & (1u32 << (55 & 31))) != 0)
                            || (((*kb).keys_down[54 >> 5] & (1u32 << (54 & 31))) != 0);
                    }
                    *out = lv_num(if held { 1.0 } else { 0.0 });
                    return true;
                }
                *out = lv_num(0.0);
                return true;
            }
            if dg_p_d10_family(&(*d).profile) && ln == LN_KEYBOARDFOCUSSPRITE {
                *out = lv_num(if (*d).keyboard_focus != 0 {
                    f64::from((*d).keyboard_focus)
                } else {
                    -1.0
                });
                return true;
            }
            if ln == LN_SELSTART || ln == LN_SELEND {
                *out = lv_num(f64::from(if ln == LN_SELSTART {
                    (*d).sel_start
                } else {
                    (*d).sel_end
                }));
                return true;
            }
            if dg_p_cap_keyboard(&(*d).profile)
                && dg_p_d10(&(*d).profile)
                && (ln == LN_KEY || ln == LN_KEYCODE)
                && (*d).text_key == 0
            {
                return false;
            }
            if ln == LN_KEY {
                let key = [(*d).text_key as c_char, 0];
                *out = lv_text(r, key.as_ptr(), false);
                return true;
            }
            if ln == LN_KEYCODE {
                *out = lv_num(f64::from((*d).text_key_code));
                return true;
            }
        }
        if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_LINECOUNT {
            let text = cstr_bytes(d6_text(d, dg_member(d, lv_id(owner) as u32)));
            let mut lines: u32 = 1;
            let mut prev: u8 = 0;
            for &b in text {
                if b == b'\r' || (b == b'\n' && prev != b'\r') {
                    lines += 1;
                }
                prev = b;
            }
            *out = lv_num(f64::from(lines));
            return true;
        }
        if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_EDITABLE {
            let ed = d6_member_editable(d, dg_member(d, lv_id(owner) as u32));
            *out = lv_num(if ed { 1.0 } else { 0.0 });
            return true;
        }
        if otype == LV_SPRITE && ln == LN_EDITABLETEXT {
            let ed = dg_text_editable(d, lv_id(owner) as u32);
            *out = lv_num(if ed { 1.0 } else { 0.0 });
            return true;
        }
        if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_MEDIA {
            *out = owner;
            return true;
        }
        if otype == LV_CASTLIB && ln == LN_NUMBEROFMEMBERS {
            let id = lv_id(owner);
            let mv = &*(*d).movie;
            if id < 1 || (id as u32) > u32::from(mv.cast_count) {
                return false;
            }
            let cast = &*mv.casts.add((id - 1) as usize);
            let mut count: u32 = 0;
            let loaded = dg_loaded(d, u32::from(cast.file));
            if !loaded.is_null() {
                let lm = &*loaded;
                for i in 0..lm.member_count as usize {
                    let m = &*lm.members.add(i);
                    if m.cast == cast.cast && u32::from(m.number) > count && !dg_member(d, m.id).is_null() {
                        count = u32::from(m.number);
                    }
                }
            }
            for i in 0..(*d).dynamic_count as usize {
                let m = &(*d).dynamic_members[i].member;
                if dg_id_file(m.id) == u32::from(cast.file)
                    && m.cast == cast.cast
                    && u32::from(m.number) > count
                {
                    count = u32::from(m.number);
                }
            }
            *out = lv_num(f64::from(count));
            return true;
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_set(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let otype = lv_type(owner);
        if dg_p_d10_family(&(*d).profile) && otype == LV_VOID && ln == LN_KEYBOARDFOCUSSPRITE {
            let n = lv_integer(r, value);
            (*d).keyboard_focus = if n > 0 && (n as u32) < DG_SPRITES {
                n as u32
            } else {
                0
            };
            return true;
        }
        if otype == LV_VOID && (ln == LN_SELSTART || ln == LN_SELEND) {
            let n = lv_integer(r, value).max(0) as u32;
            if ln == LN_SELSTART {
                (*d).sel_start = n;
            } else {
                (*d).sel_end = n;
            }
            return true;
        }
        if otype == LV_SPRITE && ln == LN_EDITABLETEXT {
            let id = lv_id(owner);
            if id < 1 || (id as u32) >= DG_SPRITES {
                dg_error(d, c"editable sprite".as_ptr(), c"range".as_ptr());
            } else {
                (*d).sprite_editable[id as usize] = if lv_truth(r, value) { 1 } else { -1 };
            }
            return true;
        }
        if otype != LV_MEMBER && otype != LV_FIELD {
            return false;
        }
        if ln == LN_EDITABLE {
            let m = dg_member(d, lv_id(owner) as u32);
            if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
                dg_error(d, c"editable member".as_ptr(), c"not text".as_ptr());
            } else {
                let slot = dg_field(d, (*m).id);
                if slot >= 0 {
                    (*d).field_editable[slot as usize] = lv_truth(r, value);
                }
            }
            return true;
        }
        if ln == LN_NAME {
            let oid = lv_id(owner) as u32;
            let m = dg_member(d, oid);
            if m.is_null() {
                return false;
            }
            let original = core::ptr::eq(m, super::core::packaged_member(d, oid));
            if original && !(dg_p_d10(&(*d).profile) && (*m).type_ == 1) {
                return false;
            }
            let name = cstr_bytes(lv_cstr(r, value));
            if name == cstr_bytes((*m).name) {
                return true;
            }
            if name.is_empty() || name.len() >= (*d).dynamic_members[0].name.len() {
                dg_script_error(d, c"dynamic member name".as_ptr(), c"invalid length".as_ptr());
                return true;
            }
            // Materialize an authored bitmap only on the first rename. The
            // image save record carries its new name as well as the pixels.
            let image = if original {
                let image = dg_imaging_read(d, oid);
                if image.is_null() {
                    return true;
                }
                Some(image)
            } else {
                None
            };
            let Some(slot) = member_slot(d, oid) else {
                dg_error(d, c"dynamic member capacity".as_ptr(), c"exceeded".as_ptr());
                return true;
            };
            let entry = &mut (*d).dynamic_members[slot];
            if original {
                entry.member = *m;
                entry.member.name = entry.name.as_ptr();
            }
            write_c_buf(&mut entry.name, name);
            if let Some(image) = image {
                dg_imaging_changed(d, image);
            }
            return true;
        }
        if ln == LN_MEDIA {
            let source = dg_member(d, lv_id(value) as u32);
            let target = dg_member(d, lv_id(owner) as u32);
            if !source.is_null()
                && !target.is_null()
                && (*source).type_ == 1
                && ((*target).type_ == 1 || (*target).type_ == 0)
            {
                let src_im = dg_imaging_read(d, (*source).id);
                if !src_im.is_null() {
                    let copy = dg_imaging_copy(
                        d,
                        src_im,
                        0,
                        0,
                        (*src_im).image.width as i32,
                        (*src_im).image.height as i32,
                    );
                    if !copy.is_null() {
                        (*copy).image.reg_x = (*src_im).image.reg_x;
                        (*copy).image.reg_y = (*src_im).image.reg_y;
                        let old = dg_imaging_member(d, (*target).id);
                        if !old.is_null() {
                            (*old).member = 0;
                        }
                        (*copy).member = (*target).id;
                        dg_imaging_changed(d, copy);
                    }
                }
                return true;
            }
            if source.is_null()
                || target.is_null()
                || ((*source).type_ != 3 && (*source).type_ != 7)
                || ((*target).type_ != 3 && (*target).type_ != 7)
            {
                dg_error(
                    d,
                    c"copy member media".as_ptr(),
                    c"only text and bitmap casts supported".as_ptr(),
                );
                return true;
            }
            let mut text = lv_text(r, (*source).text, false);
            for i in 0..(*d).field_count as usize {
                if (*d).field_members[i] == (*source).id {
                    text = (*r).roots[DG_FIELD_TEXT_ROOT as usize + i];
                }
            }
            let slot = dg_field(d, (*target).id);
            if slot >= 0 {
                (*r).roots[DG_FIELD_TEXT_ROOT as usize + slot as usize] = text;
            }
            return true;
        }
        false
    }
}

fn d6_cast_capacity(d: &dg_runtime_t) -> usize {
    if d.profile.save_slot_bytes > 65536 {
        (d.profile.save_slot_bytes - 512) as usize
    } else {
        65000
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_save_cast(d: *mut dg_runtime_t, cast: *const dg_cast_t) -> bool {
    unsafe {
        let movie = dg_loaded(d, u32::from((*cast).file));
        let Some(write_file) = (*d).platform.write_file else {
            return false;
        };
        if movie.is_null() {
            return false;
        }
        let capacity = d6_cast_capacity(&*d);
        let mut data = vec![0u8; capacity];
        data[..6].copy_from_slice(b"D6TF\x01\x00");
        if dg_p_d10(&(*d).profile) && dg_cast_images_count(d, cast) != 0 {
            data[4] = 2;
        }
        let mut at: usize = 8;
        let mut count: u32 = 0;
        for i in 0..(*d).field_count as usize {
            let m = dg_member(d, (*d).field_members[i]);
            if m.is_null()
                || dg_id_file((*m).id) != u32::from((*cast).file)
                || (*m).cast != (*cast).cast
                || (*m).type_ == 0
            {
                continue;
            }
            let text_val = (*(*d).values).roots[DG_FIELD_TEXT_ROOT as usize + i];
            let tb = cstr_bytes(lv_cstr((*d).values, text_val));
            let nb = cstr_bytes((*m).name);
            if nb.len() > 63
                || tb.len() > 16383
                || at + 8 + nb.len() + tb.len() > capacity
            {
                return false;
            }
            d6_put16(&mut data[at..at + 2], u32::from((*m).number));
            d6_put16(&mut data[at + 2..at + 4], u32::from((*m).type_));
            d6_put16(&mut data[at + 4..at + 6], nb.len() as u32);
            d6_put16(&mut data[at + 6..at + 8], tb.len() as u32);
            at += 8;
            data[at..at + nb.len()].copy_from_slice(nb);
            at += nb.len();
            data[at..at + tb.len()].copy_from_slice(tb);
            at += tb.len();
            count += 1;
        }
        d6_put16(&mut data[6..8], count);
        let mut at_u32 = at as u32;
        if dg_p_d10(&(*d).profile)
            && !dg_cast_images_write(d, cast, data.as_mut_ptr(), capacity as u32, &mut at_u32)
        {
            return false;
        }
        let mut store_name = (*(*movie).code).name;
        if dg_p_d10(&(*d).profile) {
            let store = d10_cast_store(d, u32::from((*cast).file));
            if !store.is_null() {
                store_name = store;
            }
        }
        write_file((*d).context, store_name, data.as_ptr() as *const c_char, at_u32)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_restore_cast_file(
    d: *mut dg_runtime_t,
    cast: *const dg_cast_t,
    filename: *const c_char,
) {
    unsafe {
        let Some(read_file) = (*d).platform.read_file else {
            return;
        };
        let capacity = d6_cast_capacity(&*d);
        let mut data = vec![0u8; capacity + 1];
        let mut length: u32 = 0;
        if !read_file(
            (*d).context,
            filename,
            data.as_mut_ptr() as *mut c_char,
            (capacity + 1) as u32,
            &mut length,
        ) {
            return;
        }
        let len = length as usize;
        let count = if len >= 8 { d6_u16(&data[6..8]) as usize } else { 0 };
        let images = dg_p_d10(&(*d).profile) && len >= 8 && &data[..6] == b"D6TF\x02\x00";
        let mut valid = len >= 8
            && len <= capacity
            && (images || &data[..6] == b"D6TF\x01\x00")
            && count <= DG_FIELDS as usize;
        let mut numbers = [0u32; DG_FIELDS as usize];
        let mut names = [0usize; DG_FIELDS as usize];
        let mut name_sizes = [0usize; DG_FIELDS as usize];
        let mut new_members: u32 = 0;
        let mut new_fields: u32 = 0;

        for pass in 0..2 {
            if !valid {
                break;
            }
            let mut at: usize = 8;
            for i in 0..count {
                if !valid {
                    break;
                }
                if at + 8 > len {
                    valid = false;
                    break;
                }
                let number = d6_u16(&data[at..at + 2]);
                let ty = d6_u16(&data[at + 2..at + 4]);
                let n = d6_u16(&data[at + 4..at + 6]) as usize;
                let size = d6_u16(&data[at + 6..at + 8]) as usize;
                at += 8;
                if number == 0
                    || (ty != 3 && ty != 7)
                    || n > 63
                    || size > 16383
                    || at + n + size > len
                    || data[at..at + n + size].contains(&0)
                {
                    valid = false;
                    break;
                }
                let id = dg_id(u32::from((*cast).file), u32::from((*cast).cast), number);
                let mut m = dg_member(d, id);
                if pass == 0 {
                    for j in 0..i {
                        if numbers[j] == number
                            || (n != 0 && name_sizes[j] == n
                                && data[names[j]..names[j] + n] == data[at..at + n])
                        {
                            valid = false;
                        }
                    }
                    numbers[i] = number;
                    names[i] = at;
                    name_sizes[i] = n;
                    if !m.is_null() {
                        let mb = cstr_bytes((*m).name);
                        if mb != &data[at..at + n] || u32::from((*m).type_) != ty {
                            valid = false;
                        }
                    } else {
                        new_members += 1;
                    }
                    let mut cached = false;
                    for j in 0..(*d).field_count as usize {
                        if (*d).field_members[j] == id {
                            cached = true;
                        }
                    }
                    if !cached {
                        new_fields += 1;
                    }
                } else {
                    if m.is_null() {
                        let created = d6_new_member(
                            d,
                            u32::from((*cast).file),
                            u32::from((*cast).cast),
                            number,
                            ty,
                        );
                        if created.is_null() {
                            valid = false;
                            break;
                        }
                        let name_ptr = (*created).name as *mut u8;
                        core::ptr::copy_nonoverlapping(data.as_ptr().add(at), name_ptr, n);
                        *name_ptr.add(n) = 0;
                        m = created;
                    }
                    let mb = cstr_bytes((*m).name);
                    if mb != &data[at..at + n] || u32::from((*m).type_) != ty {
                        valid = false;
                        break;
                    }
                    let slot = dg_field(d, id);
                    if slot < 0 {
                        valid = false;
                        break;
                    }
                    let mut text_buf = vec![0u8; size + 1];
                    text_buf[..size].copy_from_slice(&data[at + n..at + n + size]);
                    let val = lv_text((*d).values, text_buf.as_ptr() as *const c_char, false);
                    (*(*d).values).roots[DG_FIELD_TEXT_ROOT as usize + slot as usize] = val;
                }
                at += n + size;
            }
            if !valid {
                break;
            }
            if images {
                valid = dg_cast_images_restore(
                    d,
                    cast,
                    data.as_ptr(),
                    length,
                    at as u32,
                    new_members,
                    pass != 0,
                );
            } else {
                valid &= at == len;
            }
            if pass == 0 {
                valid &= new_members + (*d).dynamic_count <= 32
                    && new_fields + (*d).field_count <= DG_FIELDS;
            }
        }
        if !valid {
            dg_error(d, c"native cast save".as_ptr(), c"invalid records".as_ptr());
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_restore_casts(d: *mut dg_runtime_t) {
    unsafe {
        let mut c = 0u32;
        while c < u32::from((*(*d).movie).cast_count) && !(*(*d).values).failed {
            let cast = (*(*d).movie).casts.add(c as usize);
            let file = usize::from((*cast).file);
            if file < 64 && !(*d).restored_casts[file] {
                (*d).restored_casts[file] = true;
                let movie = dg_loaded(d, file as u32);
                if !movie.is_null() {
                    let store = if dg_p_d10(&(*d).profile) {
                        d10_cast_store(d, file as u32)
                    } else {
                        core::ptr::null()
                    };
                    let target = if !store.is_null() {
                        store
                    } else {
                        (*(*movie).code).name
                    };
                    d6_restore_cast_file(d, cast, target);
                }
            }
            c += 1;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d6_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if ln == LN_CERTIFICATE_PRINT_NOTICE && argc == 0 {
            write_c_buf(
                &mut (*d).notice,
                b"Drucken ist hier nicht verfuegbar.\nDeine Urkunde bleibt hier sichtbar.",
            );
            (*d).notice_armed = false;
            if let Some(trace) = (*d).platform.trace {
                trace((*d).context, c"CERTIFICATE_PRINT_NOTICE".as_ptr());
            }
            return true;
        }
        if ln == LN_PUPPETTRANSITION {
            return puppet_transition(d, argc, a);
        }
        if ln == LN_UNLOADMEMBER {
            if argc > 2 {
                dg_error(d, c"unloadMember arguments".as_ptr(), c"range".as_ptr());
            }
            return true;
        }
        if ln == LN_CHARPOSTOLOC && argc == 2 {
            let m = dg_member(d, lv_id(args[0]) as u32);
            *out = d6_char_position(d, m, lv_integer(r, args[1]));
            return true;
        }
        if (ln == LN_GO || ln == LN_UPDATESTAGE)
            && ((*d).ending_sprites || (*d).beginning_sprites)
        {
            return true;
        }
        if ln == LN_QUIT && argc == 0 {
            (*d).quit_requested = true;
            return true;
        }
        if ln == LN_PASS && argc == 0 {
            (*d).pass_event = true;
            return true;
        }
        if ln == LN_DONTPASSEVENT && argc == 0 {
            (*d).pass_event = false;
            if (*d).mouse_down_dispatch {
                (*d).mouse_down_dispatch = false;
            }
            if (*d).mouse_up_dispatch {
                (*d).mouse_up_dispatch = false;
            }
            return true;
        }
        if (ln == LN_MOUSEH || ln == LN_MOUSEV) && argc == 0 {
            *out = lv_num(f64::from(if ln == LN_MOUSEH {
                (*d).mouse_x
            } else {
                (*d).mouse_y
            }));
            return true;
        }
        if ln == LN_NEW
            && ((argc == 1 && lv_type(args[0]) == LV_SYMBOL)
                || (argc == 2
                    && (lv_type(args[1]) == LV_CASTLIB || lv_type(args[1]) == LV_MEMBER)))
        {
            let kind = lv_cstr(r, args[0]);
            let mut ty: u32 = if cstr_eq_ci(kind, b"field") {
                7
            } else if cstr_eq_ci(kind, b"text") {
                3
            } else {
                0
            };
            if dg_p_d10(&(*d).profile) {
                if cstr_eq_ci(kind, b"font") {
                    ty = 3;
                }
                if cstr_eq_ci(kind, b"bitmap") {
                    ty = 1;
                }
                if cstr_eq_ci(kind, b"sound") {
                    ty = 6;
                }
                if cstr_eq_ci(kind, b"shape") {
                    ty = 8;
                }
                if cstr_eq_ci(kind, b"vectorshape") {
                    ty = 15;
                }
            }
            let file: u32;
            let cast_num: u32;
            let mut req_number: u32 = 0;
            if argc == 2 && lv_type(args[1]) == LV_MEMBER {
                let mid = lv_id(args[1]) as u32;
                file = dg_id_file(mid);
                cast_num = dg_id_cast(mid);
                req_number = mid & 65535;
                if dg_loaded(d, file).is_null() {
                    dg_error(d, c"new cast library".as_ptr(), c"invalid".as_ptr());
                    return true;
                }
                let existing = dg_member(d, mid);
                if !existing.is_null() {
                    let mut is_dyn = false;
                    for i in 0..(*d).dynamic_count as usize {
                        let dm = &(*d).dynamic_members[i].member;
                        if dm.type_ != 0 && dm.id == mid {
                            is_dyn = true;
                        }
                    }
                    if !is_dyn {
                        if u32::from((*existing).type_) == ty {
                            *out = args[1];
                            return true;
                        }
                        req_number = 0;
                    }
                }
            } else {
                let lib_id = if argc == 2 { lv_id(args[1]) } else { 1 };
                let cast = if dg_p_d10_family(&(*d).profile) {
                    d10_castlib(d, lib_id)
                } else if lib_id >= 1 && (lib_id as u32) <= u32::from((*(*d).movie).cast_count) {
                    (*(*d).movie).casts.add((lib_id - 1) as usize)
                } else {
                    core::ptr::null()
                };
                if cast.is_null() {
                    dg_error(d, c"new cast library".as_ptr(), c"invalid".as_ptr());
                    return true;
                }
                file = u32::from((*cast).file);
                cast_num = u32::from((*cast).cast);
            }
            let m = d6_new_member(d, file, cast_num, req_number, ty);
            if !m.is_null() {
                *out = lv_make(LV_MEMBER, (*m).id as i32);
            }
            return true;
        }
        if ln == LN_SAVE && argc == 1 && lv_type(args[0]) == LV_CASTLIB {
            let lib_id = lv_id(args[0]);
            let save_lib = if dg_p_d10_family(&(*d).profile) {
                d10_castlib(d, lib_id)
            } else if lib_id >= 1 && (lib_id as u32) <= u32::from((*(*d).movie).cast_count) {
                (*(*d).movie).casts.add((lib_id - 1) as usize)
            } else {
                core::ptr::null()
            };
            let ok = !save_lib.is_null() && d6_save_cast(d, save_lib);
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            if !ok {
                dg_error(d, c"cast save".as_ptr(), c"failed".as_ptr());
            }
            return true;
        }
        if dg_p_d10(&(*d).profile)
            && ln == LN_FONTLIST
            && argc == 1
            && lv_type(args[0]) == LV_MEMBER
        {
            *out = font_list(d);
            return true;
        }
        if ln == LN_ERASE && argc == 1 && lv_type(args[0]) == LV_MEMBER {
            let oid = lv_id(args[0]) as u32;
            if erase_member(d, oid) {
                *out = lv_num(1.0);
            } else {
                dg_error(d, c"erase cast member".as_ptr(), c"unsupported member or cast capacity exceeded".as_ptr());
            }
            return true;
        }
        if ln == LN_TELL_WINDOW {
            dg_error(
                d,
                c"external file chooser window".as_ptr(),
                c"unsupported".as_ptr(),
            );
            return true;
        }
        if ln == LN_OPEN_WINDOW_TRAP {
            dg_script_error(
                d,
                c"external file chooser window".as_ptr(),
                c"unsupported".as_ptr(),
            );
            return true;
        }
        false
    }
}
