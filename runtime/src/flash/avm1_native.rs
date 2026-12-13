//! ActionScript 1/2 standard objects and event services.
//!
//! Replaces `runtime/flash/avm1_native.c` and `runtime/flash/avm1_case.h`.
//! Contract reference: Macromedia Flash 8 ActionScript 2.0 Language Reference.
//! Display-object methods are forwarded to the owning Flash instance, never
//! emulated by content-specific handlers.

use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
use core::ptr;

use crate::c_abi::{
    LV_AVM_BOOLEAN, LV_AVM_NULL, LV_LIST, LV_NUMBER, LV_PROPLIST, LV_STRING, LV_SYMBOL,
    dg_avm1_boolean, dg_avm1_callable, dg_avm1_delete, dg_avm1_flags, dg_avm1_get, dg_avm1_globals,
    dg_avm1_host_t, dg_avm1_invoke, dg_avm1_keys, dg_avm1_library_t, dg_avm1_native, dg_avm1_null,
    dg_avm1_number, dg_avm1_object, dg_avm1_own_get, dg_avm1_own_set, dg_avm1_prototype,
    dg_avm1_set, dg_avm1_string, dg_avm1_t, dg_avm1_truth, dg_avm1_values, lv_at, lv_bytes,
    lv_count, lv_cstr, lv_fail, lv_list, lv_num, lv_root_span_t, lv_runtime_t, lv_set_at, lv_t,
    lv_text,
};
use crate::c_alloc::{c_calloc, c_free};
use crate::c_helpers::{cstr_bytes, dg_utf8_next, lv_id, lv_numeric, lv_type};

const AN_TIMERS: usize = 32;
const AN_WATCHES: usize = 64;
const AN_ROOTS: usize = 448;
const AN_TIMER_ROOT: usize = 32;
const AN_WATCH_ROOT: usize = AN_TIMER_ROOT + AN_TIMERS * 4;
const AN_BUDGET: u32 = 16384;

const AN_OBJECT: usize = 0;
const AN_ARRAY: usize = 1;
const AN_STRING: usize = 2;
const AN_NUMBER: usize = 3;
const AN_BOOLEAN: usize = 4;
const AN_MOVIECLIP: usize = 5;
const AN_TEXTFIELD: usize = 6;
const AN_TEXTFORMAT: usize = 7;
const AN_COLOR: usize = 8;
const AN_MATH: usize = 9;
const AN_KEY: usize = 10;
const AN_MOUSE: usize = 11;
const AN_SELECTION: usize = 12;
const AN_CLASSES: usize = 13;
const AN_FOCUS: usize = 14;

const AN_KIND: i32 = -16;
const AN_TARGET: i32 = -17;
const AN_PRIMITIVE: i32 = -18;
const AN_LISTENERS: i32 = -19;

const AN_ARRAY_KIND: u32 = 1;
const AN_COLOR_KIND: u32 = 2;
const AN_STRING_KIND: u32 = 3;
const AN_NUMBER_KIND: u32 = 4;
const AN_BOOLEAN_KIND: u32 = 5;

const AN_CONSTRUCTORS: [&CStr; 9] = [
    c"Object",
    c"Array",
    c"String",
    c"Number",
    c"Boolean",
    c"MovieClip",
    c"TextField",
    c"TextFormat",
    c"Color",
];

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct AnTimer {
    due: u64,
    id: u32,
    delay: u32,
    busy: bool,
}

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct AnWatch {
    busy: bool,
}

#[repr(C)]
struct Avm1Library {
    vm: *mut dg_avm1_t,
    selection_begin: u32,
    selection_end: u32,
    selection_caret: u32,
    downstream: dg_avm1_host_t,
    context: *mut c_void,
    span: lv_root_span_t,
    roots: [lv_t; AN_ROOTS],
    timers: [AnTimer; AN_TIMERS],
    watches: [AnWatch; AN_WATCHES],
    clock: u64,
    next_timer: u32,
    random: u32,
    key: u32,
    ascii: u32,
    buttons: u32,
    mouse_x: i32,
    mouse_y: i32,
    keys: [u8; 256],
}

// Generated from tools/generate_avm1_case.py; Unicode 3.2 data.
// Copyright Unicode, Inc. See licenses/unicode.txt.
// UnicodeData-3.2.0.txt: SHA256 5e444028b6e76d96f9dc509609c5e3222bf609056f35e5fcde7e6fb8a58cd446
#[derive(Copy, Clone)]
struct AnCaseRange {
    first: u32,
    last: u32,
    delta: i32,
    step: u8,
}

const fn cr(first: u32, last: u32, delta: i32, step: u8) -> AnCaseRange {
    AnCaseRange {
        first,
        last,
        delta,
        step,
    }
}

static AN_CASE_LOWER: [AnCaseRange; 103] = [
    cr(0x41, 0x5a, 32, 1),
    cr(0xc0, 0xd6, 32, 1),
    cr(0xd8, 0xde, 32, 1),
    cr(0x100, 0x12e, 1, 2),
    cr(0x130, 0x130, -199, 1),
    cr(0x132, 0x136, 1, 2),
    cr(0x139, 0x147, 1, 2),
    cr(0x14a, 0x176, 1, 2),
    cr(0x178, 0x178, -121, 1),
    cr(0x179, 0x17d, 1, 2),
    cr(0x181, 0x181, 210, 1),
    cr(0x182, 0x184, 1, 2),
    cr(0x186, 0x186, 206, 1),
    cr(0x187, 0x187, 1, 1),
    cr(0x189, 0x18a, 205, 1),
    cr(0x18b, 0x18b, 1, 1),
    cr(0x18e, 0x18e, 79, 1),
    cr(0x18f, 0x18f, 202, 1),
    cr(0x190, 0x190, 203, 1),
    cr(0x191, 0x191, 1, 1),
    cr(0x193, 0x193, 205, 1),
    cr(0x194, 0x194, 207, 1),
    cr(0x196, 0x196, 211, 1),
    cr(0x197, 0x197, 209, 1),
    cr(0x198, 0x198, 1, 1),
    cr(0x19c, 0x19c, 211, 1),
    cr(0x19d, 0x19d, 213, 1),
    cr(0x19f, 0x19f, 214, 1),
    cr(0x1a0, 0x1a4, 1, 2),
    cr(0x1a6, 0x1a6, 218, 1),
    cr(0x1a7, 0x1a7, 1, 1),
    cr(0x1a9, 0x1a9, 218, 1),
    cr(0x1ac, 0x1ac, 1, 1),
    cr(0x1ae, 0x1ae, 218, 1),
    cr(0x1af, 0x1af, 1, 1),
    cr(0x1b1, 0x1b2, 217, 1),
    cr(0x1b3, 0x1b5, 1, 2),
    cr(0x1b7, 0x1b7, 219, 1),
    cr(0x1b8, 0x1b8, 1, 1),
    cr(0x1bc, 0x1bc, 1, 1),
    cr(0x1c4, 0x1c4, 2, 1),
    cr(0x1c5, 0x1c5, 1, 1),
    cr(0x1c7, 0x1c7, 2, 1),
    cr(0x1c8, 0x1c8, 1, 1),
    cr(0x1ca, 0x1ca, 2, 1),
    cr(0x1cb, 0x1db, 1, 2),
    cr(0x1de, 0x1ee, 1, 2),
    cr(0x1f1, 0x1f1, 2, 1),
    cr(0x1f2, 0x1f4, 1, 2),
    cr(0x1f6, 0x1f6, -97, 1),
    cr(0x1f7, 0x1f7, -56, 1),
    cr(0x1f8, 0x21e, 1, 2),
    cr(0x220, 0x220, -130, 1),
    cr(0x222, 0x232, 1, 2),
    cr(0x386, 0x386, 38, 1),
    cr(0x388, 0x38a, 37, 1),
    cr(0x38c, 0x38c, 64, 1),
    cr(0x38e, 0x38f, 63, 1),
    cr(0x391, 0x3a1, 32, 1),
    cr(0x3a3, 0x3ab, 32, 1),
    cr(0x3d8, 0x3ee, 1, 2),
    cr(0x3f4, 0x3f4, -60, 1),
    cr(0x400, 0x40f, 80, 1),
    cr(0x410, 0x42f, 32, 1),
    cr(0x460, 0x480, 1, 2),
    cr(0x48a, 0x4be, 1, 2),
    cr(0x4c1, 0x4cd, 1, 2),
    cr(0x4d0, 0x4f4, 1, 2),
    cr(0x4f8, 0x4f8, 1, 1),
    cr(0x500, 0x50e, 1, 2),
    cr(0x531, 0x556, 48, 1),
    cr(0x1e00, 0x1e94, 1, 2),
    cr(0x1ea0, 0x1ef8, 1, 2),
    cr(0x1f08, 0x1f0f, -8, 1),
    cr(0x1f18, 0x1f1d, -8, 1),
    cr(0x1f28, 0x1f2f, -8, 1),
    cr(0x1f38, 0x1f3f, -8, 1),
    cr(0x1f48, 0x1f4d, -8, 1),
    cr(0x1f59, 0x1f5f, -8, 2),
    cr(0x1f68, 0x1f6f, -8, 1),
    cr(0x1f88, 0x1f8f, -8, 1),
    cr(0x1f98, 0x1f9f, -8, 1),
    cr(0x1fa8, 0x1faf, -8, 1),
    cr(0x1fb8, 0x1fb9, -8, 1),
    cr(0x1fba, 0x1fbb, -74, 1),
    cr(0x1fbc, 0x1fbc, -9, 1),
    cr(0x1fc8, 0x1fcb, -86, 1),
    cr(0x1fcc, 0x1fcc, -9, 1),
    cr(0x1fd8, 0x1fd9, -8, 1),
    cr(0x1fda, 0x1fdb, -100, 1),
    cr(0x1fe8, 0x1fe9, -8, 1),
    cr(0x1fea, 0x1feb, -112, 1),
    cr(0x1fec, 0x1fec, -7, 1),
    cr(0x1ff8, 0x1ff9, -128, 1),
    cr(0x1ffa, 0x1ffb, -126, 1),
    cr(0x1ffc, 0x1ffc, -9, 1),
    cr(0x2126, 0x2126, -7517, 1),
    cr(0x212a, 0x212a, -8383, 1),
    cr(0x212b, 0x212b, -8262, 1),
    cr(0x2160, 0x216f, 16, 1),
    cr(0x24b6, 0x24cf, 26, 1),
    cr(0xff21, 0xff3a, 32, 1),
    cr(0x10400, 0x10425, 40, 1),
];

static AN_CASE_UPPER: [AnCaseRange; 115] = [
    cr(0x61, 0x7a, -32, 1),
    cr(0xb5, 0xb5, 743, 1),
    cr(0xe0, 0xf6, -32, 1),
    cr(0xf8, 0xfe, -32, 1),
    cr(0xff, 0xff, 121, 1),
    cr(0x101, 0x12f, -1, 2),
    cr(0x131, 0x131, -232, 1),
    cr(0x133, 0x137, -1, 2),
    cr(0x13a, 0x148, -1, 2),
    cr(0x14b, 0x177, -1, 2),
    cr(0x17a, 0x17e, -1, 2),
    cr(0x17f, 0x17f, -300, 1),
    cr(0x183, 0x185, -1, 2),
    cr(0x188, 0x188, -1, 1),
    cr(0x18c, 0x18c, -1, 1),
    cr(0x192, 0x192, -1, 1),
    cr(0x195, 0x195, 97, 1),
    cr(0x199, 0x199, -1, 1),
    cr(0x19e, 0x19e, 130, 1),
    cr(0x1a1, 0x1a5, -1, 2),
    cr(0x1a8, 0x1a8, -1, 1),
    cr(0x1ad, 0x1ad, -1, 1),
    cr(0x1b0, 0x1b0, -1, 1),
    cr(0x1b4, 0x1b6, -1, 2),
    cr(0x1b9, 0x1b9, -1, 1),
    cr(0x1bd, 0x1bd, -1, 1),
    cr(0x1bf, 0x1bf, 56, 1),
    cr(0x1c5, 0x1c5, -1, 1),
    cr(0x1c6, 0x1c6, -2, 1),
    cr(0x1c8, 0x1c8, -1, 1),
    cr(0x1c9, 0x1c9, -2, 1),
    cr(0x1cb, 0x1cb, -1, 1),
    cr(0x1cc, 0x1cc, -2, 1),
    cr(0x1ce, 0x1dc, -1, 2),
    cr(0x1dd, 0x1dd, -79, 1),
    cr(0x1df, 0x1ef, -1, 2),
    cr(0x1f2, 0x1f2, -1, 1),
    cr(0x1f3, 0x1f3, -2, 1),
    cr(0x1f5, 0x1f5, -1, 1),
    cr(0x1f9, 0x21f, -1, 2),
    cr(0x223, 0x233, -1, 2),
    cr(0x253, 0x253, -210, 1),
    cr(0x254, 0x254, -206, 1),
    cr(0x256, 0x257, -205, 1),
    cr(0x259, 0x259, -202, 1),
    cr(0x25b, 0x25b, -203, 1),
    cr(0x260, 0x260, -205, 1),
    cr(0x263, 0x263, -207, 1),
    cr(0x268, 0x268, -209, 1),
    cr(0x269, 0x269, -211, 1),
    cr(0x26f, 0x26f, -211, 1),
    cr(0x272, 0x272, -213, 1),
    cr(0x275, 0x275, -214, 1),
    cr(0x280, 0x280, -218, 1),
    cr(0x283, 0x283, -218, 1),
    cr(0x288, 0x288, -218, 1),
    cr(0x28a, 0x28b, -217, 1),
    cr(0x292, 0x292, -219, 1),
    cr(0x345, 0x345, 84, 1),
    cr(0x3ac, 0x3ac, -38, 1),
    cr(0x3ad, 0x3af, -37, 1),
    cr(0x3b1, 0x3c1, -32, 1),
    cr(0x3c2, 0x3c2, -31, 1),
    cr(0x3c3, 0x3cb, -32, 1),
    cr(0x3cc, 0x3cc, -64, 1),
    cr(0x3cd, 0x3ce, -63, 1),
    cr(0x3d0, 0x3d0, -62, 1),
    cr(0x3d1, 0x3d1, -57, 1),
    cr(0x3d5, 0x3d5, -47, 1),
    cr(0x3d6, 0x3d6, -54, 1),
    cr(0x3d9, 0x3ef, -1, 2),
    cr(0x3f0, 0x3f0, -86, 1),
    cr(0x3f1, 0x3f1, -80, 1),
    cr(0x3f2, 0x3f2, -79, 1),
    cr(0x3f5, 0x3f5, -96, 1),
    cr(0x430, 0x44f, -32, 1),
    cr(0x450, 0x45f, -80, 1),
    cr(0x461, 0x481, -1, 2),
    cr(0x48b, 0x4bf, -1, 2),
    cr(0x4c2, 0x4ce, -1, 2),
    cr(0x4d1, 0x4f5, -1, 2),
    cr(0x4f9, 0x4f9, -1, 1),
    cr(0x501, 0x50f, -1, 2),
    cr(0x561, 0x586, -48, 1),
    cr(0x1e01, 0x1e95, -1, 2),
    cr(0x1e9b, 0x1e9b, -59, 1),
    cr(0x1ea1, 0x1ef9, -1, 2),
    cr(0x1f00, 0x1f07, 8, 1),
    cr(0x1f10, 0x1f15, 8, 1),
    cr(0x1f20, 0x1f27, 8, 1),
    cr(0x1f30, 0x1f37, 8, 1),
    cr(0x1f40, 0x1f45, 8, 1),
    cr(0x1f51, 0x1f57, 8, 2),
    cr(0x1f60, 0x1f67, 8, 1),
    cr(0x1f70, 0x1f71, 74, 1),
    cr(0x1f72, 0x1f75, 86, 1),
    cr(0x1f76, 0x1f77, 100, 1),
    cr(0x1f78, 0x1f79, 128, 1),
    cr(0x1f7a, 0x1f7b, 112, 1),
    cr(0x1f7c, 0x1f7d, 126, 1),
    cr(0x1f80, 0x1f87, 8, 1),
    cr(0x1f90, 0x1f97, 8, 1),
    cr(0x1fa0, 0x1fa7, 8, 1),
    cr(0x1fb0, 0x1fb1, 8, 1),
    cr(0x1fb3, 0x1fb3, 9, 1),
    cr(0x1fbe, 0x1fbe, -7205, 1),
    cr(0x1fc3, 0x1fc3, 9, 1),
    cr(0x1fd0, 0x1fd1, 8, 1),
    cr(0x1fe0, 0x1fe1, 8, 1),
    cr(0x1fe5, 0x1fe5, 7, 1),
    cr(0x1ff3, 0x1ff3, 9, 1),
    cr(0x2170, 0x217f, -16, 1),
    cr(0x24d0, 0x24e9, -26, 1),
    cr(0xff41, 0xff5a, -32, 1),
    cr(0x10428, 0x1044d, -40, 1),
];

fn format_u32_cstr(buf: &mut [c_char; 16], mut v: u32) -> *const c_char {
    let mut digits = [0u8; 16];
    let mut n = 0usize;
    if v == 0 {
        digits[0] = b'0';
        n = 1;
    } else {
        while v > 0 {
            digits[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
    }
    for i in 0..n {
        buf[i] = digits[n - 1 - i] as c_char;
    }
    buf[n] = 0;
    buf.as_ptr()
}

#[inline]
unsafe fn an_values(l: *mut Avm1Library) -> *mut lv_runtime_t {
    unsafe { dg_avm1_values((*l).vm) }
}

unsafe fn an_hidden(l: *mut Avm1Library, o: lv_t, key: i32) -> lv_t {
    unsafe {
        let r = an_values(l);
        if lv_type(o) != LV_PROPLIST {
            return 0;
        }
        let count = lv_count(r, o);
        for i in 1..=count {
            let k = lv_at(r, o, i * 2 - 1);
            if lv_type(k) == LV_NUMBER && lv_numeric(k) == f64::from(key) {
                return lv_at(r, o, i * 2);
            }
        }
        0
    }
}

unsafe fn an_hide(l: *mut Avm1Library, o: lv_t, key: i32, value: lv_t) {
    unsafe {
        let r = an_values(l);
        let count = lv_count(r, o);
        let mut at = count * 2 + 1;
        for i in 1..=count {
            let k = lv_at(r, o, i * 2 - 1);
            if lv_type(k) == LV_NUMBER && lv_numeric(k) == f64::from(key) {
                at = i * 2 - 1;
                break;
            }
        }
        lv_set_at(r, o, at, lv_num(f64::from(key)));
        lv_set_at(r, o, at + 1, value);
    }
}

unsafe fn an_kind(l: *mut Avm1Library, mut o: lv_t) -> u32 {
    unsafe {
        for _ in 0..256 {
            if o == 0 {
                break;
            }
            let k = an_hidden(l, o, AN_KIND);
            if lv_type(k) == LV_NUMBER {
                return lv_numeric(k) as u32;
            }
            o = dg_avm1_prototype((*l).vm, o);
        }
        0
    }
}

#[inline]
unsafe fn an_text(l: *mut Avm1Library, s: *const c_char) -> lv_t {
    unsafe { lv_text(an_values(l), s, false) }
}

#[inline]
unsafe fn an_string(l: *mut Avm1Library, o: lv_t) -> *const c_char {
    unsafe { lv_cstr(an_values(l), dg_avm1_string((*l).vm, o)) }
}

#[inline]
unsafe fn an_number(l: *mut Avm1Library, o: lv_t) -> f64 {
    unsafe { dg_avm1_number((*l).vm, o) }
}

unsafe fn an_int(l: *mut Avm1Library, o: lv_t) -> i32 {
    unsafe {
        let n = an_number(l, o);
        if !n.is_finite() || n == 0.0 {
            return 0;
        }
        let mut u = n.trunc() % 4294967296.0;
        if u < 0.0 {
            u += 4294967296.0;
        }
        if u < 2147483648.0 {
            u as i32
        } else {
            (u - 4294967296.0) as i32
        }
    }
}

unsafe fn an_get_index(l: *mut Avm1Library, o: lv_t, i: u32) -> lv_t {
    unsafe {
        let mut key = [0 as c_char; 16];
        dg_avm1_get((*l).vm, o, format_u32_cstr(&mut key, i))
    }
}

unsafe fn an_set_index(l: *mut Avm1Library, o: lv_t, i: u32, v: lv_t) {
    unsafe {
        let mut key = [0 as c_char; 16];
        dg_avm1_own_set((*l).vm, o, format_u32_cstr(&mut key, i), v);
    }
}

unsafe fn an_delete_index(l: *mut Avm1Library, o: lv_t, i: u32) {
    unsafe {
        let mut key = [0 as c_char; 16];
        dg_avm1_delete((*l).vm, o, format_u32_cstr(&mut key, i));
    }
}

unsafe fn an_length(l: *mut Avm1Library, o: lv_t) -> u32 {
    unsafe {
        let n = an_number(l, dg_avm1_get((*l).vm, o, c"length".as_ptr()));
        if !n.is_finite() || n < 0.0 || n > 65536.0 {
            lv_fail(an_values(l), c"AVM1 array exceeds 65536 elements".as_ptr());
            return 0;
        }
        n as u32
    }
}

unsafe fn an_array(l: *mut Avm1Library, n: u32, values: *const lv_t) -> lv_t {
    unsafe {
        let o = dg_avm1_object((*l).vm, (*l).roots[AN_ARRAY]);
        an_hide(l, o, AN_KIND, lv_num(f64::from(AN_ARRAY_KIND)));
        dg_avm1_own_set((*l).vm, o, c"length".as_ptr(), lv_num(f64::from(n)));
        dg_avm1_flags((*l).vm, o, c"length".as_ptr(), 1, 0);
        if !values.is_null() {
            for i in 0..n {
                an_set_index(l, o, i, *values.add(i as usize));
            }
        }
        o
    }
}

fn an_index(key: &[u8]) -> Option<u32> {
    if key.is_empty() || (key[0] == b'0' && key.len() > 1) {
        return None;
    }
    let mut n: u64 = 0;
    for &b in key {
        if !b.is_ascii_digit() {
            return None;
        }
        n = n * 10 + u64::from(b - b'0');
        if n > 65535 {
            return None;
        }
    }
    Some(n as u32)
}

// AVM strings count UTF-16 code units, while shared Lingo storage is UTF-8.
// Preserve lone surrogates as WTF-8 so charAt/substring can split a pair and
// charCodeAt can still observe the exact 16-bit value on a later operation.
unsafe fn an_units(l: *mut Avm1Library, value: lv_t) -> Option<Vec<u16>> {
    unsafe {
        let r = an_values(l);
        let text = dg_avm1_string((*l).vm, value);
        let p = lv_cstr(r, text);
        let bytes = if lv_type(text) == LV_STRING {
            (*r).objects[lv_id(text) as usize].count - 1
        } else {
            cstr_bytes(p).len() as u32
        };
        if bytes > 1024 * 1024 {
            lv_fail(r, c"AVM1 string exceeds 1 MiB".as_ptr());
            return None;
        }
        let mut units = Vec::new();
        if units.try_reserve_exact(bytes as usize).is_err() {
            lv_fail(r, c"AVM1 string allocation failed".as_ptr());
            return None;
        }
        let slice = if bytes == 0 {
            &[]
        } else {
            core::slice::from_raw_parts(p as *const u8, bytes as usize)
        };
        let mut pos = 0usize;
        while pos < slice.len() {
            let cp = dg_utf8_next(slice, &mut pos);
            if cp > 0xffff && cp <= 0x10ffff {
                units.push((0xd800 + ((cp - 0x10000) >> 10)) as u16);
                units.push((0xdc00 + ((cp - 0x10000) & 1023)) as u16);
            } else {
                units.push(cp as u16);
            }
        }
        Some(units)
    }
}

unsafe fn an_units_text(l: *mut Avm1Library, units: &[u16]) -> lv_t {
    unsafe {
        let mut text = Vec::new();
        if text.try_reserve_exact(units.len() * 3).is_err() {
            lv_fail(an_values(l), c"AVM1 string allocation failed".as_ptr());
            return 0;
        }
        let mut i = 0usize;
        while i < units.len() {
            let mut cp = u32::from(units[i]);
            if (0xd800..=0xdbff).contains(&cp)
                && i + 1 < units.len()
                && (0xdc00..=0xdfff).contains(&units[i + 1])
            {
                i += 1;
                cp = 0x10000 + ((cp - 0xd800) << 10) + u32::from(units[i] - 0xdc00);
            }
            if cp < 128 {
                text.push(cp as u8);
            } else if cp < 2048 {
                text.push((0xc0 | (cp >> 6)) as u8);
                text.push((0x80 | (cp & 63)) as u8);
            } else if cp < 65536 {
                text.push((0xe0 | (cp >> 12)) as u8);
                text.push((0x80 | ((cp >> 6) & 63)) as u8);
                text.push((0x80 | (cp & 63)) as u8);
            } else {
                text.push((0xf0 | (cp >> 18)) as u8);
                text.push((0x80 | ((cp >> 12) & 63)) as u8);
                text.push((0x80 | ((cp >> 6) & 63)) as u8);
                text.push((0x80 | (cp & 63)) as u8);
            }
            i += 1;
        }
        lv_bytes(
            an_values(l),
            text.as_ptr() as *const c_void,
            text.len() as u32,
        )
    }
}

// Original Flash Player 32.0.0.465, SWF6/7: simple Unicode mappings.
// In particular sharp-s/ligatures do not expand, and sigma is context-free.
fn an_case_map(cp: u32, lower: bool) -> u32 {
    let ranges: &[AnCaseRange] = if lower {
        &AN_CASE_LOWER
    } else {
        &AN_CASE_UPPER
    };
    for r in ranges {
        if r.first > cp {
            break;
        }
        if cp <= r.last && (cp - r.first) % u32::from(r.step) == 0 {
            return (i64::from(cp) + i64::from(r.delta)) as u32;
        }
    }
    cp
}

unsafe fn an_units_case(l: *mut Avm1Library, units: &[u16], lower: bool) -> lv_t {
    unsafe {
        let mut result = Vec::new();
        if result.try_reserve_exact(units.len() * 2).is_err() {
            lv_fail(an_values(l), c"AVM1 string allocation failed".as_ptr());
            return 0;
        }
        let mut i = 0usize;
        while i < units.len() {
            let mut cp = u32::from(units[i]);
            if (0xd800..=0xdbff).contains(&cp)
                && i + 1 < units.len()
                && (0xdc00..=0xdfff).contains(&units[i + 1])
            {
                i += 1;
                cp = 0x10000 + ((cp - 0xd800) << 10) + u32::from(units[i] - 0xdc00);
            }
            cp = an_case_map(cp, lower);
            if cp > 65535 {
                result.push((0xd800 + ((cp - 0x10000) >> 10)) as u16);
                result.push((0xdc00 + ((cp - 0x10000) & 1023)) as u16);
            } else {
                result.push(cp as u16);
            }
            i += 1;
        }
        an_units_text(l, &result)
    }
}

unsafe extern "C" fn an_get(
    context: *mut c_void,
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let l = context as *mut Avm1Library;
        if let Some(f) = (*l).downstream.get {
            if f((*l).context, v, object, key, out) {
                return true;
            }
        }
        let ty = lv_type(object);
        if ty == LV_STRING || ty == LV_SYMBOL || an_kind(l, object) == AN_STRING_KIND {
            if cstr_bytes(key) == b"length" {
                let primitive = an_hidden(l, object, AN_PRIMITIVE);
                let count = an_units(l, if primitive != 0 { primitive } else { object })
                    .map_or(0, |u| u.len() as u32);
                *out = lv_num(f64::from(count));
                return true;
            }
            return dg_avm1_own_get(v, (*l).roots[AN_STRING], key, out);
        }
        if ty == LV_NUMBER {
            return dg_avm1_own_get(v, (*l).roots[AN_NUMBER], key, out);
        }
        if ty == LV_AVM_BOOLEAN {
            return dg_avm1_own_get(v, (*l).roots[AN_BOOLEAN], key, out);
        }
        false
    }
}

unsafe extern "C" fn an_set(
    context: *mut c_void,
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
    mut value: lv_t,
) -> bool {
    unsafe {
        let l = context as *mut Avm1Library;
        if cstr_bytes(key) == b"__proto__" {
            return false;
        }
        let r = an_values(l);
        for i in 0..AN_WATCHES {
            let base = AN_WATCH_ROOT + i * 4;
            let w0 = (*l).roots[base];
            let w1 = (*l).roots[base + 1];
            if w0 != object
                || w1 == 0
                || (*l).watches[i].busy
                || cstr_bytes(lv_cstr(r, w1)) != cstr_bytes(key)
            {
                continue;
            }
            let w2 = (*l).roots[base + 2];
            let w3 = (*l).roots[base + 3];
            let args = [w1, dg_avm1_get(v, object, key), value, w3];
            let mut replacement: lv_t = 0;
            (*l).watches[i].busy = true;
            let ok = dg_avm1_invoke(v, w2, object, 4, args.as_ptr(), AN_BUDGET, &mut replacement);
            (*l).watches[i].busy = false;
            if !ok {
                return true;
            }
            value = replacement;
        }
        if let Some(f) = (*l).downstream.set {
            if f((*l).context, v, object, key, value) {
                return true;
            }
        }
        if an_kind(l, object) == AN_ARRAY_KIND {
            let length = an_length(l, object);
            let key_bytes = cstr_bytes(key);
            if key_bytes == b"length" {
                let n = an_number(l, value);
                if !n.is_finite() || n < 0.0 || n > 65536.0 || n != n.trunc() {
                    lv_fail(r, c"AVM1 invalid array length".as_ptr());
                    return true;
                }
                for i in (n as u32)..length {
                    an_delete_index(l, object, i);
                }
                dg_avm1_own_set(v, object, key, lv_num(n));
                return true;
            }
            if let Some(index) = an_index(key_bytes) {
                if index >= length {
                    dg_avm1_own_set(v, object, c"length".as_ptr(), lv_num(f64::from(index + 1)));
                }
            }
        }
        dg_avm1_own_set(v, object, key, value);
        true
    }
}

unsafe extern "C" fn an_target(
    context: *mut c_void,
    v: *mut dg_avm1_t,
    o: lv_t,
    path: *const c_char,
) -> lv_t {
    unsafe {
        let l = context as *mut Avm1Library;
        match (*l).downstream.target {
            Some(f) => f((*l).context, v, o, path),
            None => 0,
        }
    }
}

unsafe extern "C" fn an_trace(context: *mut c_void, text: *const c_char) {
    unsafe {
        let l = context as *mut Avm1Library;
        if let Some(f) = (*l).downstream.trace {
            f((*l).context, text);
        }
    }
}

unsafe fn an_listener_list(l: *mut Avm1Library, o: lv_t) -> lv_t {
    unsafe {
        let mut list = an_hidden(l, o, AN_LISTENERS);
        if list == 0 {
            list = lv_list(an_values(l), 0, ptr::null(), false);
            an_hide(l, o, AN_LISTENERS, list);
        }
        list
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_event(
    l: *mut dg_avm1_library_t,
    object: lv_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> bool {
    unsafe {
        let l = l as *mut Avm1Library;
        let fn_val = dg_avm1_get((*l).vm, object, name);
        let mut out: lv_t = 0;
        if !dg_avm1_callable((*l).vm, fn_val) {
            return true;
        }
        dg_avm1_invoke((*l).vm, fn_val, object, argc, args, AN_BUDGET, &mut out)
    }
}

unsafe fn an_broadcast(
    l: *mut Avm1Library,
    object: lv_t,
    event: *const c_char,
    argc: u32,
    args: *const lv_t,
) {
    unsafe {
        let r = an_values(l);
        let list = an_hidden(l, object, AN_LISTENERS);
        // Retain the event's original listener set even if callbacks remove peers.
        let mut copy = [0 as lv_t; 64];
        let mut n = if lv_type(list) == LV_LIST {
            lv_count(r, list)
        } else {
            0
        };
        if n > 64 {
            n = 64;
        }
        for i in 0..n as usize {
            copy[i] = lv_at(r, list, (i + 1) as u32);
        }
        let mut span = lv_root_span_t {
            next: (*r).external_roots,
            values: copy.as_ptr(),
            count: n,
        };
        (*r).external_roots = &mut span;
        for i in 0..n as usize {
            if (*r).failed {
                break;
            }
            dg_avm1_library_event(l as *mut dg_avm1_library_t, copy[i], event, argc, args);
        }
        (*r).external_roots = span.next;
    }
}

unsafe fn an_math(
    l: *mut Avm1Library,
    name: &[u8],
    n: u32,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let x = if n > 0 { an_number(l, *a) } else { f64::NAN };
        let y = if n > 1 {
            an_number(l, *a.add(1))
        } else {
            f64::NAN
        };
        let result = match name {
            b"abs" => x.abs(),
            b"floor" => x.floor(),
            b"ceil" => x.ceil(),
            b"round" => {
                if x < 0.0 && x >= -0.5 {
                    -0.0
                } else {
                    (x + 0.5).floor()
                }
            }
            b"sqrt" => x.sqrt(),
            b"sin" => x.sin(),
            b"cos" => x.cos(),
            b"tan" => x.tan(),
            b"asin" => x.asin(),
            b"acos" => x.acos(),
            b"atan" => x.atan(),
            b"atan2" => x.atan2(y),
            b"pow" => x.powf(y),
            b"exp" => x.exp(),
            b"log" => x.ln(),
            b"min" | b"max" => {
                let is_min = name == b"min";
                let mut acc = if is_min {
                    f64::INFINITY
                } else {
                    f64::NEG_INFINITY
                };
                for i in 0..n {
                    let z = an_number(l, *a.add(i as usize));
                    if z.is_nan() {
                        acc = f64::NAN;
                        break;
                    }
                    if if is_min { z < acc } else { z > acc } {
                        acc = z;
                    }
                }
                acc
            }
            b"random" => {
                (*l).random = (*l).random.wrapping_mul(1664525).wrapping_add(1013904223);
                f64::from((*l).random) / 4294967296.0
            }
            _ => return false,
        };
        *out = lv_num(result);
        true
    }
}

unsafe fn an_array_call(
    l: *mut Avm1Library,
    name: &[u8],
    object: lv_t,
    n: u32,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let v = (*l).vm;
        let length = an_length(l, object);
        if name == b"push" || name == b"unshift" {
            if n > 65536 - length {
                lv_fail(an_values(l), c"AVM1 array exceeds 65536 elements".as_ptr());
                return true;
            }
            let is_push = name == b"push";
            if !is_push {
                for i in (1..=length).rev() {
                    let val = an_get_index(l, object, i - 1);
                    an_set_index(l, object, i + n - 1, val);
                }
            }
            for i in 0..n {
                an_set_index(
                    l,
                    object,
                    if is_push { length + i } else { i },
                    *a.add(i as usize),
                );
            }
            dg_avm1_own_set(v, object, c"length".as_ptr(), lv_num(f64::from(length + n)));
            *out = lv_num(f64::from(length + n));
            return true;
        }
        if name == b"pop" || name == b"shift" {
            if length == 0 {
                *out = 0;
                return true;
            }
            let is_shift = name == b"shift";
            *out = an_get_index(l, object, if is_shift { 0 } else { length - 1 });
            if is_shift {
                for i in 1..length {
                    let val = an_get_index(l, object, i);
                    an_set_index(l, object, i - 1, val);
                }
            }
            an_delete_index(l, object, length - 1);
            dg_avm1_own_set(v, object, c"length".as_ptr(), lv_num(f64::from(length - 1)));
            return true;
        }
        if name == b"reverse" {
            for i in 0..(length / 2) {
                let x = an_get_index(l, object, i);
                let y = an_get_index(l, object, length - 1 - i);
                an_set_index(l, object, i, y);
                an_set_index(l, object, length - 1 - i, x);
            }
            *out = object;
            return true;
        }
        if name == b"slice" || name == b"splice" {
            let mut start: i64 = if n > 0 { i64::from(an_int(l, *a)) } else { 0 };
            if start < 0 {
                start += i64::from(length);
            }
            start = start.clamp(0, i64::from(length));
            let mut end: i64 = if n > 1 {
                i64::from(an_int(l, *a.add(1)))
            } else {
                i64::from(length)
            };
            let is_splice = name == b"splice";
            if is_splice {
                if end < 0 {
                    end = 0;
                }
                end += start;
            } else if end < 0 {
                end += i64::from(length);
            }
            if end < start {
                end = start;
            }
            if end > i64::from(length) {
                end = i64::from(length);
            }
            let start_u = start as u32;
            let end_u = end as u32;
            let removed = end_u - start_u;
            *out = an_array(l, removed, ptr::null());
            for i in 0..removed {
                let val = an_get_index(l, object, start_u + i);
                an_set_index(l, *out, i, val);
            }
            if is_splice {
                let added = n.saturating_sub(2);
                let new_length_u64 = u64::from(length - removed) + u64::from(added);
                if new_length_u64 > 65536 {
                    lv_fail(an_values(l), c"AVM1 array exceeds 65536 elements".as_ptr());
                    return true;
                }
                let new_length = new_length_u64 as u32;
                if added > removed {
                    for i in (end_u + 1..=length).rev() {
                        let val = an_get_index(l, object, i - 1);
                        an_set_index(l, object, i - 1 + added - removed, val);
                    }
                } else {
                    for i in end_u..length {
                        let val = an_get_index(l, object, i);
                        an_set_index(l, object, i - removed + added, val);
                    }
                }
                for i in 0..added {
                    an_set_index(l, object, start_u + i, *a.add((i + 2) as usize));
                }
                for i in new_length..length {
                    an_delete_index(l, object, i);
                }
                dg_avm1_own_set(v, object, c"length".as_ptr(), lv_num(f64::from(new_length)));
            }
            return true;
        }
        if name == b"join" || name == b"toString" {
            let sep: Vec<u8> = if n > 0 {
                cstr_bytes(an_string(l, *a)).to_vec()
            } else {
                b",".to_vec()
            };
            let mut buf: Vec<u8> = Vec::new();
            if buf.try_reserve(64).is_err() {
                lv_fail(an_values(l), c"AVM1 string allocation failed".as_ptr());
                return true;
            }
            for i in 0..length {
                let item = an_get_index(l, object, i);
                let s = if item == 0 || lv_type(item) == LV_AVM_NULL {
                    &[][..]
                } else {
                    cstr_bytes(an_string(l, item))
                };
                let need = buf.len() + if i > 0 { sep.len() } else { 0 } + s.len() + 1;
                if need > 1024 * 1024 {
                    lv_fail(an_values(l), c"AVM1 string exceeds 1 MiB".as_ptr());
                    return true;
                }
                if need > buf.capacity() && buf.try_reserve(need - buf.len()).is_err() {
                    lv_fail(an_values(l), c"AVM1 string allocation failed".as_ptr());
                    return true;
                }
                if i > 0 {
                    buf.extend_from_slice(&sep);
                }
                buf.extend_from_slice(s);
            }
            buf.push(0);
            *out = an_text(l, buf.as_ptr() as *const c_char);
            return true;
        }
        if name == b"concat" {
            *out = an_array(l, 0, ptr::null());
            let mut at: u32 = 0;
            for k in 0..=n {
                let item = if k > 0 {
                    *a.add((k - 1) as usize)
                } else {
                    object
                };
                let is_array = an_kind(l, item) == AN_ARRAY_KIND;
                let count = if is_array { an_length(l, item) } else { 1 };
                if count > 65536 - at {
                    lv_fail(an_values(l), c"AVM1 array exceeds 65536 elements".as_ptr());
                    return true;
                }
                for j in 0..count {
                    let val = if is_array {
                        an_get_index(l, item, j)
                    } else {
                        item
                    };
                    an_set_index(l, *out, at, val);
                    at += 1;
                }
            }
            dg_avm1_own_set(v, *out, c"length".as_ptr(), lv_num(f64::from(at)));
            return true;
        }
        false
    }
}

// String positions use ToInteger, without the 32-bit wrap of bitwise APIs.
unsafe fn an_string_index(l: *mut Avm1Library, value: lv_t) -> i32 {
    unsafe {
        let n = an_number(l, value);
        if n.is_nan() {
            return 0;
        }
        if n >= f64::from(i32::MAX) {
            return i32::MAX;
        }
        if n <= f64::from(i32::MIN) {
            return i32::MIN;
        }
        n.trunc() as i32
    }
}

unsafe fn an_string_call(
    l: *mut Avm1Library,
    name: &[u8],
    object: lv_t,
    n: u32,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let primitive = an_hidden(l, object, AN_PRIMITIVE);
        if name == b"valueOf" || name == b"toString" {
            *out = dg_avm1_string((*l).vm, if primitive != 0 { primitive } else { object });
            return true;
        }
        let Some(source) = an_units(l, if primitive != 0 { primitive } else { object }) else {
            return true;
        };
        let size = source.len() as u32;
        let start = if n > 0 { an_string_index(l, *a) } else { 0 };
        let mut handled = true;
        if name == b"charAt" || name == b"charCodeAt" {
            if start < 0 || (start as u32) >= size {
                *out = if name == b"charAt" {
                    an_text(l, c"".as_ptr())
                } else {
                    lv_num(f64::NAN)
                };
            } else {
                let idx = start as usize;
                *out = if name == b"charAt" {
                    an_units_text(l, &source[idx..idx + 1])
                } else {
                    lv_num(f64::from(source[idx]))
                };
            }
        } else if name == b"indexOf" || name == b"lastIndexOf" {
            let needle = an_units(l, if n > 0 { *a } else { 0 });
            let reverse = name == b"lastIndexOf";
            let mut from = if n > 1 {
                an_string_index(l, *a.add(1))
            } else if reverse {
                size as i32
            } else {
                0
            };
            let mut found: i32 = -1;
            if from < 0 {
                from = 0;
            }
            if (from as u32) > size {
                from = size as i32;
            }
            if let Some(ref needle) = needle {
                let nlen = needle.len();
                let mut i = from;
                while i >= 0 && (i as u32) <= size {
                    let iu = i as usize;
                    if nlen <= source.len() - iu && source[iu..iu + nlen] == needle[..] {
                        found = i;
                        break;
                    }
                    i += if reverse { -1 } else { 1 };
                }
            }
            *out = lv_num(f64::from(found));
        } else if name == b"substring"
            || name == b"subString"
            || name == b"substr"
            || name == b"slice"
        {
            let is_substr = name == b"substr";
            let is_slice = name == b"slice";
            let size64 = i64::from(size);
            let mut first = i64::from(start);
            let mut last = if n > 1 {
                i64::from(an_string_index(l, *a.add(1)))
            } else {
                size64
            };
            if (is_substr || is_slice) && first < 0 {
                first += size64;
            }
            first = first.clamp(0, size64);
            if is_substr {
                if last < 0 {
                    last = 0;
                }
                last += first;
            } else if is_slice && last < 0 {
                last += size64;
            }
            last = last.clamp(0, size64);
            if last < first {
                if is_slice {
                    last = first;
                } else {
                    core::mem::swap(&mut first, &mut last);
                }
            }
            *out = an_units_text(l, &source[first as usize..last as usize]);
        } else if name == b"toLowerCase" || name == b"toUpperCase" {
            *out = an_units_case(l, &source, name == b"toLowerCase");
        } else {
            handled = false;
        }
        handled
    }
}

unsafe fn an_replace_text(
    l: *mut Avm1Library,
    object: lv_t,
    selection: bool,
    argc: u32,
    args: *const lv_t,
) -> bool {
    unsafe {
        if argc < if selection { 1 } else { 3 } || (selection && (*l).roots[AN_FOCUS] != object) {
            return true;
        }
        let old = an_units(l, dg_avm1_get((*l).vm, object, c"text".as_ptr()));
        let insert = an_units(l, *args.add(if selection { 0 } else { 2 }));
        let (Some(old), Some(insert)) = (old, insert) else {
            return true;
        };
        let size = old.len() as i64;
        let mut begin = if selection {
            i64::from((*l).selection_begin)
        } else {
            i64::from(an_int(l, *args))
        };
        let mut end = if selection {
            i64::from((*l).selection_end)
        } else {
            i64::from(an_int(l, *args.add(1)))
        };
        begin = begin.clamp(0, size);
        end = end.clamp(0, size);
        if end < begin {
            end = begin;
        }
        let begin_u = begin as usize;
        let end_u = end as usize;
        let length = old.len() - (end_u - begin_u) + insert.len();
        if length > 1024 * 1024 {
            lv_fail(an_values(l), c"AVM1 text replacement exceeds 1 MiB".as_ptr());
            return true;
        }
        let mut result = Vec::new();
        if result.try_reserve_exact(length).is_err() {
            lv_fail(
                an_values(l),
                c"AVM1 text replacement allocation failed".as_ptr(),
            );
        } else {
            result.extend_from_slice(&old[..begin_u]);
            result.extend_from_slice(&insert);
            result.extend_from_slice(&old[end_u..]);
            let text = an_units_text(l, &result);
            dg_avm1_set((*l).vm, object, c"text".as_ptr(), text);
            if selection {
                let pos = (begin_u + insert.len()) as u32;
                (*l).selection_begin = pos;
                (*l).selection_end = pos;
                (*l).selection_caret = pos;
            }
        }
        true
    }
}

fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn digit_value(b: u8) -> Option<u32> {
    match b {
        b'0'..=b'9' => Some(u32::from(b - b'0')),
        b'a'..=b'z' => Some(u32::from(b - b'a') + 10),
        b'A'..=b'Z' => Some(u32::from(b - b'A') + 10),
        _ => None,
    }
}

// Portable C-locale strtoll equivalent matching `parseInt` semantics.
fn an_strtoll(bytes: &[u8], radix: i32) -> Option<i64> {
    let mut pos = 0usize;
    while pos < bytes.len() && is_c_space(bytes[pos]) {
        pos += 1;
    }
    if pos >= bytes.len() {
        return None;
    }
    let mut neg = false;
    if bytes[pos] == b'-' {
        neg = true;
        pos += 1;
    } else if bytes[pos] == b'+' {
        pos += 1;
    }
    let base: u32 = if radix == 0 {
        if pos + 2 < bytes.len()
            && bytes[pos] == b'0'
            && (bytes[pos + 1] == b'x' || bytes[pos + 1] == b'X')
            && bytes[pos + 2].is_ascii_hexdigit()
        {
            pos += 2;
            16
        } else if pos < bytes.len() && bytes[pos] == b'0' {
            8
        } else {
            10
        }
    } else if radix == 16 {
        if pos + 2 < bytes.len()
            && bytes[pos] == b'0'
            && (bytes[pos + 1] == b'x' || bytes[pos + 1] == b'X')
            && bytes[pos + 2].is_ascii_hexdigit()
        {
            pos += 2;
        }
        16
    } else {
        radix as u32
    };
    let limit: u64 = if neg {
        (i64::MAX as u64) + 1
    } else {
        i64::MAX as u64
    };
    let mut acc: u64 = 0;
    let mut any = false;
    let mut overflow = false;
    while pos < bytes.len() {
        let Some(d) = digit_value(bytes[pos]) else {
            break;
        };
        if d >= base {
            break;
        }
        any = true;
        if !overflow {
            match acc
                .checked_mul(u64::from(base))
                .and_then(|v| v.checked_add(u64::from(d)))
            {
                Some(v) if v <= limit => acc = v,
                _ => overflow = true,
            }
        }
        pos += 1;
    }
    if !any {
        return None;
    }
    if overflow {
        Some(if neg { i64::MIN } else { i64::MAX })
    } else if neg {
        Some(0u64.wrapping_sub(acc) as i64)
    } else {
        Some(acc as i64)
    }
}

// Portable C-locale strtod equivalent matching `parseFloat` semantics.
fn an_strtod(bytes: &[u8]) -> Option<f64> {
    let mut pos = 0usize;
    while pos < bytes.len() && is_c_space(bytes[pos]) {
        pos += 1;
    }
    if pos >= bytes.len() {
        return None;
    }
    let start = pos;
    let mut neg = false;
    if bytes[pos] == b'-' {
        neg = true;
        pos += 1;
    } else if bytes[pos] == b'+' {
        pos += 1;
    }
    let rest = &bytes[pos..];
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"inf") {
        return Some(if neg {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    if rest.len() >= 3 && rest[..3].eq_ignore_ascii_case(b"nan") {
        return Some(f64::NAN);
    }
    let mut has_digits = false;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        has_digits = true;
        pos += 1;
    }
    if pos < bytes.len() && bytes[pos] == b'.' {
        pos += 1;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            has_digits = true;
            pos += 1;
        }
    }
    if !has_digits {
        return None;
    }
    let mut end = pos;
    if pos < bytes.len() && (bytes[pos] == b'e' || bytes[pos] == b'E') {
        let mut exp_pos = pos + 1;
        if exp_pos < bytes.len() && (bytes[exp_pos] == b'+' || bytes[exp_pos] == b'-') {
            exp_pos += 1;
        }
        let digit_start = exp_pos;
        while exp_pos < bytes.len() && bytes[exp_pos].is_ascii_digit() {
            exp_pos += 1;
        }
        if exp_pos > digit_start {
            end = exp_pos;
        }
    }
    let s = core::str::from_utf8(&bytes[start..end]).ok()?;
    s.parse::<f64>().ok()
}

unsafe extern "C" fn an_call(
    context: *mut c_void,
    v: *mut dg_avm1_t,
    name_ptr: *const c_char,
    object: lv_t,
    n: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let l = context as *mut Avm1Library;
        let r = an_values(l);
        *out = 0;
        let name = cstr_bytes(name_ptr);
        if name == b"TextField.replaceText" || name == b"TextField.replaceSel" {
            return an_replace_text(l, object, name == b"TextField.replaceSel", n, a);
        }
        if let Some(sub) = name.strip_prefix(b"Math.") {
            return an_math(l, sub, n, a, out);
        }
        if let Some(sub) = name.strip_prefix(b"Array.") {
            return an_array_call(l, sub, object, n, a, out);
        }
        if let Some(sub) = name.strip_prefix(b"String.") {
            return an_string_call(l, sub, object, n, a, out);
        }
        if name == b"Object" {
            *out = if n > 0 && lv_type(*a) == LV_PROPLIST {
                *a
            } else {
                dg_avm1_object(v, (*l).roots[AN_OBJECT])
            };
            return true;
        }
        if name == b"MovieClip" || name == b"TextField" {
            // AS1 prototype inheritance constructs a display-class prototype before
            // any display-list instance exists (for example new MovieClip()).
            let proto = (*l).roots[if name == b"MovieClip" {
                AN_MOVIECLIP
            } else {
                AN_TEXTFIELD
            }];
            *out = dg_avm1_object(v, proto);
            return true;
        }
        if name == b"Array" {
            if n == 1 && lv_type(*a) == LV_NUMBER {
                let len = an_number(l, *a);
                if len < 0.0 || len > 65536.0 || !len.is_finite() || len != len.trunc() {
                    lv_fail(r, c"AVM1 invalid array length".as_ptr());
                    return true;
                }
                *out = an_array(l, len as u32, ptr::null());
            } else {
                *out = an_array(l, n, a);
            }
            return true;
        }
        if name == b"String" {
            *out = if n > 0 {
                dg_avm1_string(v, *a)
            } else {
                an_text(l, c"".as_ptr())
            };
            if an_kind(l, object) == AN_STRING_KIND {
                an_hide(l, object, AN_PRIMITIVE, *out);
                *out = object;
            }
            return true;
        }
        if name == b"Number" {
            *out = lv_num(if n > 0 { an_number(l, *a) } else { 0.0 });
            if an_kind(l, object) == AN_NUMBER_KIND {
                an_hide(l, object, AN_PRIMITIVE, *out);
                *out = object;
            }
            return true;
        }
        if name == b"Boolean" {
            *out = dg_avm1_boolean(n > 0 && dg_avm1_truth(v, *a));
            if an_kind(l, object) == AN_BOOLEAN_KIND {
                an_hide(l, object, AN_PRIMITIVE, *out);
                *out = object;
            }
            return true;
        }
        if name == b"TextFormat" {
            const KEYS: [&CStr; 13] = [
                c"font",
                c"size",
                c"color",
                c"bold",
                c"italic",
                c"underline",
                c"url",
                c"target",
                c"align",
                c"leftMargin",
                c"rightMargin",
                c"indent",
                c"leading",
            ];
            *out = dg_avm1_object(v, (*l).roots[AN_TEXTFORMAT]);
            let limit = (n as usize).min(KEYS.len());
            for i in 0..limit {
                dg_avm1_set(v, *out, KEYS[i].as_ptr(), *a.add(i));
            }
            return true;
        }
        if name == b"Color" {
            *out = dg_avm1_object(v, (*l).roots[AN_COLOR]);
            let mut target = if n > 0 { *a } else { 0 };
            if lv_type(target) == LV_STRING {
                target = an_target(l as *mut c_void, v, object, lv_cstr(r, target));
            }
            an_hide(l, *out, AN_KIND, lv_num(f64::from(AN_COLOR_KIND)));
            an_hide(l, *out, AN_TARGET, target);
            return true;
        }
        if name.starts_with(b"Color.") {
            let target = an_hidden(l, object, AN_TARGET);
            return match (*l).downstream.call {
                Some(f) => f((*l).context, v, name_ptr, target, n, a, out),
                None => false,
            };
        }
        if name == b"Object.valueOf" {
            let x = an_hidden(l, object, AN_PRIMITIVE);
            *out = if x != 0 { x } else { object };
            return true;
        }
        if name == b"Object.toString" {
            *out = an_text(l, c"[object Object]".as_ptr());
            return true;
        }
        if name == b"Number.valueOf" || name == b"Boolean.valueOf" {
            let x = an_hidden(l, object, AN_PRIMITIVE);
            *out = if x != 0 { x } else { object };
            return true;
        }
        if name == b"Number.toString" || name == b"Boolean.toString" {
            let x = an_hidden(l, object, AN_PRIMITIVE);
            *out = dg_avm1_string(v, if x != 0 { x } else { object });
            return true;
        }
        if name == b"Object.hasOwnProperty" || name == b"Object.isPropertyEnumerable" {
            let mut value: lv_t = 0;
            let mut found = n > 0 && dg_avm1_own_get(v, object, an_string(l, *a), &mut value);
            if found && name == b"Object.isPropertyEnumerable" {
                let keys = dg_avm1_keys(v, object, false);
                found = false;
                let count = lv_count(r, keys);
                for i in 1..=count {
                    let key_bytes = cstr_bytes(lv_cstr(r, lv_at(r, keys, i))).to_vec();
                    if key_bytes == cstr_bytes(an_string(l, *a)) {
                        found = true;
                        break;
                    }
                }
            }
            *out = dg_avm1_boolean(found);
            return true;
        }
        if name == b"Object.isPrototypeOf" {
            let mut p = if n > 0 { dg_avm1_prototype(v, *a) } else { 0 };
            let mut depth = 0u32;
            while p != 0 && p != object && depth < 256 {
                depth += 1;
                p = dg_avm1_prototype(v, p);
            }
            *out = dg_avm1_boolean(p == object);
            return true;
        }
        if name == b"Object.registerClass" {
            if n >= 2 {
                let key = an_string(l, *a);
                let cls = *a.add(1);
                if lv_type(cls) == LV_AVM_NULL || cls == 0 {
                    dg_avm1_delete(v, (*l).roots[AN_CLASSES], key);
                } else {
                    dg_avm1_own_set(v, (*l).roots[AN_CLASSES], key, cls);
                }
            }
            *out = dg_avm1_boolean(n >= 2);
            return true;
        }
        if name == b"ASSetPropFlags" {
            if n < 3 || lv_type(*a) != LV_PROPLIST {
                return true;
            }
            let set = an_int(l, *a.add(2)) as u32;
            let clear = if n > 3 {
                an_int(l, *a.add(3)) as u32
            } else {
                0
            };
            let target_prop = *a.add(1);
            if target_prop == 0 || lv_type(target_prop) == LV_AVM_NULL {
                dg_avm1_flags(v, *a, ptr::null(), set, clear);
            } else if an_kind(l, target_prop) == AN_ARRAY_KIND {
                let count = an_length(l, target_prop);
                for i in 0..count {
                    let elem = an_get_index(l, target_prop, i);
                    dg_avm1_flags(v, *a, an_string(l, elem), set, clear);
                }
            } else {
                let text = cstr_bytes(an_string(l, target_prop)).to_vec();
                let mut key = [0 as c_char; 256];
                let mut pos = 0usize;
                loop {
                    let end = text[pos..].iter().position(|&b| b == b',').map(|i| pos + i);
                    let len = match end {
                        Some(e) => e - pos,
                        None => text.len() - pos,
                    };
                    if len >= key.len() {
                        lv_fail(r, c"AVM1 property name exceeds 255 bytes".as_ptr());
                        return true;
                    }
                    for i in 0..len {
                        key[i] = text[pos + i] as c_char;
                    }
                    key[len] = 0;
                    dg_avm1_flags(v, *a, key.as_ptr(), set, clear);
                    match end {
                        Some(e) => {
                            pos = e + 1;
                            if pos >= text.len() {
                                break;
                            }
                        }
                        None => break,
                    }
                }
            }
            return true;
        }
        if name == b"Object.watch" || name == b"Object.unwatch" {
            if n == 0 {
                *out = dg_avm1_boolean(false);
                return true;
            }
            let mut key_buf = cstr_bytes(an_string(l, *a)).to_vec();
            let key_len = key_buf.len();
            key_buf.push(0);
            let key_slice = &key_buf[..key_len];
            let mut free_slot = AN_WATCHES;
            let mut found = AN_WATCHES;
            for i in 0..AN_WATCHES {
                let base = AN_WATCH_ROOT + i * 4;
                let w0 = (*l).roots[base];
                if w0 == 0 {
                    if free_slot == AN_WATCHES {
                        free_slot = i;
                    }
                } else if w0 == object && cstr_bytes(lv_cstr(r, (*l).roots[base + 1])) == key_slice
                {
                    found = i;
                    break;
                }
            }
            if name == b"Object.unwatch" {
                if found < AN_WATCHES {
                    let base = AN_WATCH_ROOT + found * 4;
                    for k in 0..4 {
                        (*l).roots[base + k] = 0;
                    }
                }
                *out = dg_avm1_boolean(found < AN_WATCHES);
                return true;
            }
            if n < 2 || !dg_avm1_callable(v, *a.add(1)) {
                *out = dg_avm1_boolean(false);
                return true;
            }
            let slot = if found < AN_WATCHES { found } else { free_slot };
            if slot == AN_WATCHES {
                lv_fail(r, c"AVM1 watch limit (64) exceeded".as_ptr());
                return true;
            }
            let key_val = an_text(l, key_buf.as_ptr() as *const c_char);
            let base = AN_WATCH_ROOT + slot * 4;
            (*l).roots[base] = object;
            (*l).roots[base + 1] = key_val;
            (*l).roots[base + 2] = *a.add(1);
            (*l).roots[base + 3] = if n > 2 { *a.add(2) } else { 0 };
            *out = dg_avm1_boolean(true);
            return true;
        }
        if name == b"addListener" || name == b"removeListener" {
            let list = an_listener_list(l, object);
            let length = if lv_type(list) == LV_LIST {
                lv_count(r, list)
            } else {
                0
            };
            if n == 0 {
                *out = dg_avm1_boolean(false);
                return true;
            }
            let mut found = length;
            for i in 0..length {
                if lv_at(r, list, i + 1) == *a {
                    found = i;
                    break;
                }
            }
            if name == b"addListener" {
                if found == length {
                    if length == 64 {
                        lv_fail(r, c"AVM1 listener limit (64) exceeded".as_ptr());
                        return true;
                    }
                    lv_set_at(r, list, length + 1, *a);
                }
                *out = dg_avm1_boolean(true);
            } else {
                if found < length {
                    let mut copy = [0 as lv_t; 64];
                    let mut j = 0usize;
                    for i in 0..length {
                        if i != found {
                            copy[j] = lv_at(r, list, i + 1);
                            j += 1;
                        }
                    }
                    let next = lv_list(r, length - 1, copy.as_ptr(), false);
                    an_hide(l, object, AN_LISTENERS, next);
                }
                *out = dg_avm1_boolean(found < length);
            }
            return true;
        }
        if name == b"setInterval" {
            let method = n > 1 && !dg_avm1_callable(v, *a);
            let begin: u32 = if method { 3 } else { 2 };
            if n < begin
                || (method && lv_type(*a.add(1)) != LV_STRING)
                || (!method && !dg_avm1_callable(v, *a))
            {
                lv_fail(r, c"AVM1 invalid setInterval arguments".as_ptr());
                return true;
            }
            let mut ms = an_number(l, *a.add((begin - 1) as usize));
            if !ms.is_finite() || ms < 1.0 {
                ms = 1.0;
            }
            if ms > f64::from(u32::MAX) {
                ms = f64::from(u32::MAX);
            }
            let mut i = 0usize;
            while i < AN_TIMERS && (*l).timers[i].id != 0 {
                i += 1;
            }
            if i == AN_TIMERS {
                lv_fail(r, c"AVM1 interval limit (32) exceeded".as_ptr());
                return true;
            }
            let base = AN_TIMER_ROOT + i * 4;
            (*l).roots[base] = if method { *a } else { dg_avm1_globals(v) };
            (*l).roots[base + 1] = if method { *a.add(1) } else { *a };
            (*l).roots[base + 2] = lv_list(r, n - begin, a.add(begin as usize), false);
            (*l).roots[base + 3] = dg_avm1_boolean(method);
            (*l).next_timer = (*l).next_timer.wrapping_add(1);
            if (*l).next_timer == 0 {
                (*l).next_timer = (*l).next_timer.wrapping_add(1);
            }
            let id = (*l).next_timer;
            let delay = ms as u32;
            (*l).timers[i] = AnTimer {
                due: (*l).clock.wrapping_add(u64::from(delay)),
                id,
                delay,
                busy: false,
            };
            *out = lv_num(f64::from(id));
            return true;
        }
        if name == b"clearInterval" {
            let id = if n > 0 { an_int(l, *a) as u32 } else { 0 };
            if id != 0 {
                for i in 0..AN_TIMERS {
                    if (*l).timers[i].id == id {
                        (*l).timers[i] = AnTimer::default();
                        let base = AN_TIMER_ROOT + i * 4;
                        for k in 0..4 {
                            (*l).roots[base + k] = 0;
                        }
                    }
                }
            }
            return true;
        }
        if name == b"getTimer" {
            *out = lv_num(f64::from((*l).clock as u32));
            return true;
        }
        if name == b"Key.getCode" {
            *out = lv_num(f64::from((*l).key));
            return true;
        }
        if name == b"Key.getAscii" {
            *out = lv_num(f64::from((*l).ascii));
            return true;
        }
        if name == b"Key.isDown" {
            let code = if n > 0 { an_int(l, *a) } else { -1 };
            *out = dg_avm1_boolean((0..256).contains(&code) && (*l).keys[code as usize] != 0);
            return true;
        }
        if name == b"Selection.setSelection" {
            if (*l).roots[AN_FOCUS] != 0 && n >= 2 {
                let focus_text = dg_avm1_get(v, (*l).roots[AN_FOCUS], c"text".as_ptr());
                let size = an_units(l, focus_text).map_or(0, |u| u.len() as u32);
                let mut begin = an_int(l, *a);
                let mut end = an_int(l, *a.add(1));
                if begin < 0 {
                    begin = 0;
                }
                if end < 0 {
                    end = 0;
                }
                if (begin as u32) > size {
                    begin = size as i32;
                }
                if (end as u32) > size {
                    end = size as i32;
                }
                (*l).selection_caret = end as u32;
                (*l).selection_begin = begin.min(end) as u32;
                (*l).selection_end = begin.max(end) as u32;
            }
            return true;
        }
        if name == b"Selection.getBeginIndex"
            || name == b"Selection.getEndIndex"
            || name == b"Selection.getCaretIndex"
        {
            let val: i32 = if (*l).roots[AN_FOCUS] == 0 {
                -1
            } else if name == b"Selection.getBeginIndex" {
                (*l).selection_begin as i32
            } else if name == b"Selection.getEndIndex" {
                (*l).selection_end as i32
            } else {
                (*l).selection_caret as i32
            };
            *out = lv_num(f64::from(val));
            return true;
        }
        if name == b"Selection.getFocus" {
            *out = if (*l).roots[AN_FOCUS] != 0 {
                dg_avm1_get(v, (*l).roots[AN_FOCUS], c"_target".as_ptr())
            } else {
                dg_avm1_null()
            };
            return true;
        }
        if name == b"Selection.setFocus" {
            let mut next = if n > 0 { *a } else { 0 };
            if lv_type(next) == LV_STRING {
                next = an_target(l as *mut c_void, v, object, lv_cstr(r, next));
            }
            if lv_type(next) == LV_AVM_NULL {
                next = 0;
            }
            if next != 0 && lv_type(next) != LV_PROPLIST {
                *out = dg_avm1_boolean(false);
                return true;
            }
            let old = (*l).roots[AN_FOCUS];
            (*l).roots[AN_FOCUS] = next;
            if old != next {
                (*l).selection_begin = 0;
                (*l).selection_end = 0;
                (*l).selection_caret = 0;
                let a1 = [next];
                dg_avm1_library_event(
                    l as *mut dg_avm1_library_t,
                    old,
                    c"onKillFocus".as_ptr(),
                    1,
                    a1.as_ptr(),
                );
                let a2 = [old];
                dg_avm1_library_event(
                    l as *mut dg_avm1_library_t,
                    next,
                    c"onSetFocus".as_ptr(),
                    1,
                    a2.as_ptr(),
                );
                let args = [old, next];
                an_broadcast(
                    l,
                    (*l).roots[AN_SELECTION],
                    c"onSetFocus".as_ptr(),
                    2,
                    args.as_ptr(),
                );
            }
            *out = dg_avm1_boolean(true);
            return true;
        }
        if name == b"isNaN" {
            *out = dg_avm1_boolean(n == 0 || an_number(l, *a).is_nan());
            return true;
        }
        if name == b"isFinite" {
            *out = dg_avm1_boolean(n > 0 && an_number(l, *a).is_finite());
            return true;
        }
        if name == b"parseInt" || name == b"parseFloat" {
            let s = if n > 0 {
                cstr_bytes(an_string(l, *a)).to_vec()
            } else {
                Vec::new()
            };
            let result = if name == b"parseInt" {
                let radix = if n > 1 { an_int(l, *a.add(1)) } else { 0 };
                if radix != 0 && !(2..=36).contains(&radix) {
                    *out = lv_num(f64::NAN);
                    return true;
                }
                an_strtoll(&s, radix).map_or(f64::NAN, |v| v as f64)
            } else {
                an_strtod(&s).unwrap_or(f64::NAN)
            };
            *out = lv_num(result);
            return true;
        }
        if name == b"updateAfterEvent" {
            return true; // Host renders after service.
        }
        if name == b"trace" {
            an_trace(
                l as *mut c_void,
                if n > 0 {
                    an_string(l, *a)
                } else {
                    c"undefined".as_ptr()
                },
            );
            return true;
        }
        match (*l).downstream.call {
            Some(f) => f((*l).context, v, name_ptr, object, n, a, out),
            None => false,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_host() -> dg_avm1_host_t {
    dg_avm1_host_t {
        get: Some(an_get),
        set: Some(an_set),
        call: Some(an_call),
        target: Some(an_target),
        trace: Some(an_trace),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_create(
    downstream: dg_avm1_host_t,
    context: *mut c_void,
) -> *mut dg_avm1_library_t {
    unsafe {
        let l = c_calloc(1, core::mem::size_of::<Avm1Library>()) as *mut Avm1Library;
        if l.is_null() {
            return ptr::null_mut();
        }
        (*l).downstream = downstream;
        (*l).context = context;
        (*l).random = 0x6d2b79f5;
        l as *mut dg_avm1_library_t
    }
}

unsafe fn an_method(
    l: *mut Avm1Library,
    target: lv_t,
    property: *const c_char,
    native: *const c_char,
) {
    unsafe {
        let func = dg_avm1_native((*l).vm, native);
        dg_avm1_own_set((*l).vm, target, property, func);
    }
}

unsafe fn an_methods(l: *mut Avm1Library, target: lv_t, prefix: &[u8], names: &[&CStr]) {
    unsafe {
        let mut buf = [0 as c_char; 96];
        for &name in names {
            let nb = name.to_bytes();
            let mut pos = 0usize;
            for &b in prefix {
                if pos + 1 < buf.len() {
                    buf[pos] = b as c_char;
                    pos += 1;
                }
            }
            if !prefix.is_empty() && pos + 1 < buf.len() {
                buf[pos] = b'.' as c_char;
                pos += 1;
            }
            for &b in nb {
                if pos + 1 < buf.len() {
                    buf[pos] = b as c_char;
                    pos += 1;
                }
            }
            buf[pos] = 0;
            an_method(l, target, name.as_ptr(), buf.as_ptr());
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_bind(
    l: *mut dg_avm1_library_t,
    v: *mut dg_avm1_t,
) -> bool {
    unsafe {
        let l = l as *mut Avm1Library;
        if l.is_null() || !(*l).vm.is_null() || v.is_null() {
            return false;
        }
        (*l).vm = v;
        let r = an_values(l);
        (*l).span = lv_root_span_t {
            next: (*r).external_roots,
            values: (*l).roots.as_ptr(),
            count: AN_ROOTS as u32,
        };
        (*r).external_roots = &mut (*l).span;
        (*l).roots[AN_OBJECT] = dg_avm1_object(v, 0);
        for i in AN_ARRAY..=AN_CLASSES {
            (*l).roots[i] = dg_avm1_object(v, (*l).roots[AN_OBJECT]);
        }
        an_hide(
            l,
            (*l).roots[AN_ARRAY],
            AN_KIND,
            lv_num(f64::from(AN_ARRAY_KIND)),
        );
        dg_avm1_own_set(v, (*l).roots[AN_ARRAY], c"length".as_ptr(), lv_num(0.0));
        an_hide(
            l,
            (*l).roots[AN_STRING],
            AN_KIND,
            lv_num(f64::from(AN_STRING_KIND)),
        );
        an_hide(
            l,
            (*l).roots[AN_NUMBER],
            AN_KIND,
            lv_num(f64::from(AN_NUMBER_KIND)),
        );
        an_hide(
            l,
            (*l).roots[AN_BOOLEAN],
            AN_KIND,
            lv_num(f64::from(AN_BOOLEAN_KIND)),
        );
        let empty = an_text(l, c"".as_ptr());
        an_hide(l, (*l).roots[AN_STRING], AN_PRIMITIVE, empty);
        an_hide(l, (*l).roots[AN_NUMBER], AN_PRIMITIVE, lv_num(0.0));
        an_hide(
            l,
            (*l).roots[AN_BOOLEAN],
            AN_PRIMITIVE,
            dg_avm1_boolean(false),
        );
        let global = dg_avm1_globals(v);
        for (i, &ctor_name) in AN_CONSTRUCTORS.iter().enumerate() {
            let constructor = dg_avm1_native(v, ctor_name.as_ptr());
            dg_avm1_own_set(v, constructor, c"prototype".as_ptr(), (*l).roots[i]);
            dg_avm1_own_set(v, (*l).roots[i], c"constructor".as_ptr(), constructor);
            dg_avm1_own_set(v, global, ctor_name.as_ptr(), constructor);
        }
        an_methods(
            l,
            (*l).roots[AN_OBJECT],
            b"Object",
            &[
                c"toString",
                c"valueOf",
                c"hasOwnProperty",
                c"isPropertyEnumerable",
                c"isPrototypeOf",
                c"watch",
                c"unwatch",
            ],
        );
        an_method(
            l,
            dg_avm1_get(v, global, c"Object".as_ptr()),
            c"registerClass".as_ptr(),
            c"Object.registerClass".as_ptr(),
        );
        an_methods(
            l,
            (*l).roots[AN_ARRAY],
            b"Array",
            &[
                c"push",
                c"pop",
                c"shift",
                c"unshift",
                c"slice",
                c"splice",
                c"join",
                c"concat",
                c"reverse",
                c"toString",
            ],
        );
        an_methods(
            l,
            (*l).roots[AN_STRING],
            b"String",
            &[
                c"toString",
                c"valueOf",
                c"substring",
                c"subString",
                c"substr",
                c"slice",
                c"charAt",
                c"charCodeAt",
                c"indexOf",
                c"lastIndexOf",
                c"toLowerCase",
                c"toUpperCase",
            ],
        );
        an_methods(l, (*l).roots[AN_NUMBER], b"Number", &[c"toString", c"valueOf"]);
        an_methods(
            l,
            (*l).roots[AN_BOOLEAN],
            b"Boolean",
            &[c"toString", c"valueOf"],
        );
        an_methods(
            l,
            (*l).roots[AN_MOVIECLIP],
            b"MovieClip",
            &[
                c"play",
                c"stop",
                c"gotoAndPlay",
                c"gotoAndStop",
                c"nextFrame",
                c"prevFrame",
                c"attachMovie",
                c"createEmptyMovieClip",
                c"createTextField",
                c"duplicateMovieClip",
                c"removeMovieClip",
                c"getNextHighestDepth",
                c"getDepth",
                c"getInstanceAtDepth",
                c"swapDepths",
                c"getBounds",
                c"hitTest",
                c"localToGlobal",
                c"globalToLocal",
                c"startDrag",
                c"stopDrag",
                c"lineStyle",
                c"moveTo",
                c"lineTo",
                c"beginFill",
                c"endFill",
                c"clear",
            ],
        );
        an_methods(
            l,
            (*l).roots[AN_TEXTFIELD],
            b"TextField",
            &[
                c"setTextFormat",
                c"getTextFormat",
                c"setNewTextFormat",
                c"getNewTextFormat",
                c"removeTextField",
                c"replaceSel",
                c"replaceText",
                c"getDepth",
            ],
        );
        an_methods(
            l,
            (*l).roots[AN_COLOR],
            b"Color",
            &[c"setRGB", c"getRGB", c"setTransform", c"getTransform"],
        );
        an_methods(
            l,
            (*l).roots[AN_MATH],
            b"Math",
            &[
                c"abs",
                c"floor",
                c"ceil",
                c"round",
                c"sqrt",
                c"sin",
                c"cos",
                c"tan",
                c"asin",
                c"acos",
                c"atan",
                c"atan2",
                c"pow",
                c"exp",
                c"log",
                c"min",
                c"max",
                c"random",
            ],
        );
        const MATH_CONSTANTS: [(&CStr, f64); 8] = [
            (c"E", 2.718281828459045),
            (c"LN2", 0.6931471805599453),
            (c"LN10", 2.302585092994046),
            (c"LOG2E", 1.4426950408889634),
            (c"LOG10E", 0.4342944819032518),
            (c"PI", 3.141592653589793),
            (c"SQRT1_2", 0.7071067811865476),
            (c"SQRT2", 1.4142135623730951),
        ];
        for &(cname, val) in &MATH_CONSTANTS {
            dg_avm1_own_set(v, (*l).roots[AN_MATH], cname.as_ptr(), lv_num(val));
        }
        const SINGLETONS: [&CStr; 4] = [c"Math", c"Key", c"Mouse", c"Selection"];
        for (i, &sname) in SINGLETONS.iter().enumerate() {
            dg_avm1_own_set(v, global, sname.as_ptr(), (*l).roots[AN_MATH + i]);
        }
        for i in AN_KEY..=AN_SELECTION {
            an_method(
                l,
                (*l).roots[i],
                c"addListener".as_ptr(),
                c"addListener".as_ptr(),
            );
            an_method(
                l,
                (*l).roots[i],
                c"removeListener".as_ptr(),
                c"removeListener".as_ptr(),
            );
        }
        an_methods(
            l,
            (*l).roots[AN_KEY],
            b"Key",
            &[c"getCode", c"getAscii", c"isDown"],
        );
        const KEY_CODES: [(&CStr, u32); 18] = [
            (c"BACKSPACE", 8),
            (c"TAB", 9),
            (c"ENTER", 13),
            (c"SHIFT", 16),
            (c"CONTROL", 17),
            (c"CAPSLOCK", 20),
            (c"ESCAPE", 27),
            (c"SPACE", 32),
            (c"PGUP", 33),
            (c"PGDN", 34),
            (c"END", 35),
            (c"HOME", 36),
            (c"LEFT", 37),
            (c"UP", 38),
            (c"RIGHT", 39),
            (c"DOWN", 40),
            (c"INSERT", 45),
            (c"DELETE", 46),
        ];
        for &(kname, code) in &KEY_CODES {
            dg_avm1_own_set(v, (*l).roots[AN_KEY], kname.as_ptr(), lv_num(f64::from(code)));
        }
        an_methods(
            l,
            (*l).roots[AN_SELECTION],
            b"Selection",
            &[
                c"getFocus",
                c"setFocus",
                c"setSelection",
                c"getBeginIndex",
                c"getEndIndex",
                c"getCaretIndex",
            ],
        );
        an_methods(
            l,
            global,
            b"",
            &[
                c"setInterval",
                c"clearInterval",
                c"getTimer",
                c"parseInt",
                c"parseFloat",
                c"isNaN",
                c"isFinite",
                c"updateAfterEvent",
                c"trace",
                c"getURL",
                c"ASSetPropFlags",
            ],
        );
        dg_avm1_own_set(v, global, c"NaN".as_ptr(), lv_num(f64::NAN));
        dg_avm1_own_set(v, global, c"Infinity".as_ptr(), lv_num(f64::INFINITY));
        dg_avm1_own_set(v, global, c"undefined".as_ptr(), 0);
        for i in AN_OBJECT..=AN_SELECTION {
            dg_avm1_flags(v, (*l).roots[i], ptr::null(), 1, 0);
        }
        for &ctor_name in &AN_CONSTRUCTORS {
            let ctor = dg_avm1_get(v, global, ctor_name.as_ptr());
            dg_avm1_flags(v, ctor, ptr::null(), 1, 0);
        }
        dg_avm1_flags(v, global, ptr::null(), 1, 0);
        !(*r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_prototype(
    l: *mut dg_avm1_library_t,
    name: *const c_char,
) -> lv_t {
    unsafe {
        let l = l as *mut Avm1Library;
        let target = cstr_bytes(name);
        for (i, &cname) in AN_CONSTRUCTORS.iter().enumerate() {
            if target == cname.to_bytes() {
                return (*l).roots[i];
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_class(
    l: *mut dg_avm1_library_t,
    name: *const c_char,
) -> lv_t {
    unsafe {
        let l = l as *mut Avm1Library;
        dg_avm1_get((*l).vm, (*l).roots[AN_CLASSES], name)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_service(l: *mut dg_avm1_library_t, clock: u64) {
    unsafe {
        let l = l as *mut Avm1Library;
        if l.is_null() || (*l).vm.is_null() {
            return;
        }
        if clock < (*l).clock {
            lv_fail(an_values(l), c"AVM1 service clock moved backwards".as_ptr());
            return;
        }
        (*l).clock = clock;
        for i in 0..AN_TIMERS {
            if (*an_values(l)).failed {
                break;
            }
            let id = (*l).timers[i].id;
            if id == 0 || (*l).timers[i].busy || (*l).timers[i].due > clock {
                continue;
            }
            let base = AN_TIMER_ROOT + i * 4;
            let t0 = (*l).roots[base];
            let t1 = (*l).roots[base + 1];
            let t2 = (*l).roots[base + 2];
            let t3 = (*l).roots[base + 3];
            let fn_val = if dg_avm1_truth((*l).vm, t3) {
                dg_avm1_get((*l).vm, t0, lv_cstr(an_values(l), t1))
            } else {
                t1
            };
            let mut args = [0 as lv_t; 64];
            let mut out: lv_t = 0;
            let n = lv_count(an_values(l), t2);
            if n > 64 {
                lv_fail(an_values(l), c"AVM1 timer argument limit exceeded".as_ptr());
                return;
            }
            for j in 0..n as usize {
                args[j] = lv_at(an_values(l), t2, (j + 1) as u32);
            }
            (*l).timers[i].busy = true;
            (*l).timers[i].due = clock.wrapping_add(u64::from((*l).timers[i].delay));
            if dg_avm1_callable((*l).vm, fn_val) {
                dg_avm1_invoke((*l).vm, fn_val, t0, n, args.as_ptr(), AN_BUDGET, &mut out);
            }
            if (*l).timers[i].id == id {
                (*l).timers[i].busy = false;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_key(
    l: *mut dg_avm1_library_t,
    code: c_uint,
    ascii: c_uint,
    down: bool,
) {
    unsafe {
        let l = l as *mut Avm1Library;
        if l.is_null() || (*l).vm.is_null() {
            return;
        }
        (*l).key = code;
        (*l).ascii = ascii;
        if code < 256 {
            (*l).keys[code as usize] = u8::from(down);
        }
        an_broadcast(
            l,
            (*l).roots[AN_KEY],
            if down {
                c"onKeyDown".as_ptr()
            } else {
                c"onKeyUp".as_ptr()
            },
            0,
            ptr::null(),
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_pointer(
    l: *mut dg_avm1_library_t,
    x: c_int,
    y: c_int,
    buttons: c_uint,
) {
    unsafe {
        let l = l as *mut Avm1Library;
        if l.is_null() || (*l).vm.is_null() {
            return;
        }
        let moved = x != (*l).mouse_x || y != (*l).mouse_y;
        let changed = (*l).buttons ^ buttons;
        (*l).mouse_x = x;
        (*l).mouse_y = y;
        (*l).buttons = buttons;
        if moved {
            an_broadcast(
                l,
                (*l).roots[AN_MOUSE],
                c"onMouseMove".as_ptr(),
                0,
                ptr::null(),
            );
        }
        if (changed & 1) != 0 {
            an_broadcast(
                l,
                (*l).roots[AN_MOUSE],
                if (buttons & 1) != 0 {
                    c"onMouseDown".as_ptr()
                } else {
                    c"onMouseUp".as_ptr()
                },
                0,
                ptr::null(),
            );
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_library_dispose(l: *mut dg_avm1_library_t) {
    unsafe {
        let l = l as *mut Avm1Library;
        if l.is_null() {
            return;
        }
        if !(*l).vm.is_null() {
            let target = &mut (*l).span as *mut lv_root_span_t;
            let mut p: *mut *mut lv_root_span_t = &mut (*an_values(l)).external_roots;
            while !(*p).is_null() && *p != target {
                p = &mut (**p).next;
            }
            if !(*p).is_null() {
                *p = (*l).span.next;
            }
        }
        c_free(l as *mut u8);
    }
}
