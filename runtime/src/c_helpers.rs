//! Portable inline helpers mirroring `lingo_runtime.h` and `family.h`.

use core::ffi::{CStr, c_char};

use crate::c_abi::{
    LV_COLOR, LV_NUMBER, dg_profile_t, lb_name_id, lv_runtime_t, lv_t,
};

pub const LV_FLOAT_OFFSET: u64 = 1u64 << 49;

#[inline]
pub const fn lv_type(v: lv_t) -> u32 {
    if (v >> 48) != 0 {
        LV_NUMBER
    } else {
        ((v >> 32) & 0xFFFF) as u32
    }
}

#[inline]
pub const fn lv_id(v: lv_t) -> i32 {
    if v >> 32 == LV_COLOR as u64 {
        (v & 0x00ff_ffff) as i32
    } else {
        (v as u32) as i32
    }
}

// A color still exposes its RGB payload to normal color consumers. The fourth
// byte carries the source palette index plus one, with zero reserved for RGB.
pub(crate) const fn lv_indexed_color(rgb: u32, index: u8) -> lv_t {
    debug_assert!(index < 16);
    lv_make(LV_COLOR, (((index as u32 + 1) << 24) | rgb) as i32)
}

pub(crate) const fn lv_color_index(color: lv_t) -> Option<u8> {
    ((color >> 24) as u8).checked_sub(1)
}

#[inline]
pub const fn lv_is_float(v: lv_t) -> bool {
    (v >> 48) != 0
}

#[inline]
pub const fn lv_make(ty: u32, id: i32) -> lv_t {
    ((ty as u64) << 32) | ((id as u32) as u64)
}

#[inline]
pub fn lv_float(d: f64) -> lv_t {
    let d = if d.is_nan() { f64::NAN } else { d };
    d.to_bits().wrapping_add(LV_FLOAT_OFFSET)
}

#[inline]
pub fn lv_double(v: lv_t) -> f64 {
    f64::from_bits(v.wrapping_sub(LV_FLOAT_OFFSET))
}

#[inline]
pub fn lv_numeric(v: lv_t) -> f64 {
    if lv_is_float(v) {
        lv_double(v)
    } else {
        f64::from(lv_id(v))
    }
}

#[inline]
pub unsafe fn lv_name_id(r: *const lv_runtime_t, name: *const c_char) -> u32 {
    unsafe {
        if (*r).name_id_for == name {
            u32::from((*r).name_id)
        } else {
            lb_name_id(name)
        }
    }
}

#[inline]
pub unsafe fn cstr_bytes<'a>(p: *const c_char) -> &'a [u8] {
    if p.is_null() {
        &[]
    } else {
        unsafe { CStr::from_ptr(p).to_bytes() }
    }
}

#[inline]
pub unsafe fn cstr_eq(a: *const c_char, b: &[u8]) -> bool {
    unsafe { cstr_bytes(a) == b }
}

#[inline]
pub unsafe fn cstr_eq_ptr(a: *const c_char, b: *const c_char) -> bool {
    unsafe { cstr_bytes(a) == cstr_bytes(b) }
}

#[inline]
pub unsafe fn cstr_eq_ci(a: *const c_char, b: &[u8]) -> bool {
    unsafe { cstr_bytes(a).eq_ignore_ascii_case(b) }
}

#[inline]
pub unsafe fn cstr_eq_ci_ptr(a: *const c_char, b: *const c_char) -> bool {
    unsafe { cstr_bytes(a).eq_ignore_ascii_case(cstr_bytes(b)) }
}

/// Write `src` into a NUL-terminated fixed C `char` buffer, truncating safely.
pub fn write_c_buf(dst: &mut [c_char], src: &[u8]) {
    if dst.is_empty() {
        return;
    }
    let n = src.len().min(dst.len() - 1);
    for i in 0..n {
        dst[i] = src[i] as c_char;
    }
    dst[n] = 0;
}

#[inline]
pub const fn dg_id(file: u32, cast: u32, number: u32) -> u32 {
    (file << 21) | (cast << 16) | number
}
#[inline]
pub const fn dg_id_file(id: u32) -> u32 {
    id >> 21
}
#[inline]
pub const fn dg_id_cast(id: u32) -> u32 {
    (id >> 16) & 31
}

/// Decode one UTF-8 codepoint, passing ill-formed bytes through as codepoints.
pub fn dg_utf8_next(bytes: &[u8], pos: &mut usize) -> u32 {
    let b0 = bytes[*pos];
    let (mut cp, extra) = if b0 >= 0xf0 {
        (u32::from(b0 & 7), 3usize)
    } else if b0 >= 0xe0 {
        (u32::from(b0 & 15), 2usize)
    } else if b0 >= 0xc0 {
        (u32::from(b0 & 31), 1usize)
    } else {
        *pos += 1;
        return u32::from(b0);
    };
    if *pos + extra >= bytes.len() {
        *pos += 1;
        return u32::from(b0);
    }
    for i in 1..=extra {
        let bi = bytes[*pos + i];
        if (bi & 0xc0) != 0x80 {
            *pos += 1;
            return u32::from(b0);
        }
        cp = (cp << 6) | u32::from(bi & 0x3f);
    }
    *pos += 1 + extra;
    cp
}

// Profile predicates mirroring `runtime/lingo/family.h`.
#[inline]
pub fn dg_p_d5(p: &dg_profile_t) -> bool {
    p.version == 500
}
#[inline]
pub fn dg_p_d6_plain(p: &dg_profile_t) -> bool {
    p.version == 600 && !p.extended_d6
}
#[inline]
pub fn dg_p_d7(p: &dg_profile_t) -> bool {
    p.version == 700
}
#[inline]
pub fn dg_p_d8(p: &dg_profile_t) -> bool {
    p.version == 800
}
#[inline]
pub fn dg_p_d85(p: &dg_profile_t) -> bool {
    p.d85 || p.version == 850
}
#[inline]
pub fn dg_p_d10_family(p: &dg_profile_t) -> bool {
    p.version >= 850
}
#[inline]
pub fn dg_p_d10(p: &dg_profile_t) -> bool {
    p.version >= 850 || p.full_engine
}
#[inline]
pub fn dg_p_extended(p: &dg_profile_t) -> bool {
    p.extended_d6
}
#[inline]
pub fn dg_p_modern(p: &dg_profile_t) -> bool {
    !dg_p_d6_plain(p)
}
#[inline]
pub fn dg_p_cap_keyboard(p: &dg_profile_t) -> bool {
    p.version >= 700 || p.full_engine
}
#[inline]
pub fn dg_p_cap_text_box(p: &dg_profile_t) -> bool {
    p.extended_d6 || p.version >= 700
}
#[inline]
pub fn dg_p_cap_wide(p: &dg_profile_t) -> bool {
    p.version >= 700 || p.full_engine
}
#[inline]
pub fn dg_p_sprite_limit(p: &dg_profile_t) -> u32 {
    if dg_p_d5(p) {
        49
    } else if dg_p_d10(p) {
        1001
    } else if dg_p_cap_wide(p) {
        801
    } else {
        121
    }
}
#[inline]
pub fn dg_p_sound_channels(p: &dg_profile_t) -> u32 {
    if dg_p_d10(p) || dg_p_cap_wide(p) {
        8
    } else if dg_p_d5(p) || dg_p_extended(p) {
        4
    } else {
        2
    }
}
