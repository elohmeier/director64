//! AVM1 execution from Adobe's SWF19 action-record specification.
//! Values use the Lingo heap, while object lookup and coercion follow ActionScript rules.
//!
//! Replaces `runtime/flash/avm1.c`.

use core::cell::RefCell;
use core::ffi::{c_char, c_uint, c_void};
use core::mem::{MaybeUninit, size_of};
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::c_abi::{
    DG_AVM1_BUSY, DG_AVM1_ERROR, DG_AVM1_IDLE, LV_AVM_BOOLEAN, LV_AVM_NULL, LV_LIST, LV_NUMBER,
    LV_PROPLIST, LV_STRING, LV_SYMBOL, LV_VOID, dg_avm1_host_t, dg_avm1_status_t, dg_avm1_t,
    lv_at, lv_collect, lv_count, lv_cstr, lv_fail, lv_list, lv_num, lv_root_span_t, lv_runtime_t,
    lv_set_at, lv_t, lv_text,
};
use crate::c_alloc::{c_calloc, c_free, c_malloc};
use crate::c_helpers::{cstr_bytes, lv_float, lv_id, lv_make, lv_numeric, lv_type, write_c_buf};

const AVM_FRAMES: usize = 32;
const AVM_STACK: usize = 512;
const AVM_ROOTS: usize = 4096;
const AVM_FUNCTIONS: usize = 512;
const AVM_POOLS: usize = 64;
const AVM_ARGUMENTS: usize = 64;

#[inline]
unsafe fn copy_c_uninit(dst: &mut [MaybeUninit<c_char>], bytes: &[u8]) -> *const c_char {
    unsafe {
        let p = dst.as_mut_ptr() as *mut u8;
        ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        *p.add(bytes.len()) = 0;
        p as *const c_char
    }
}

#[inline]
fn format_u32_c<'a>(buf: &'a mut [MaybeUninit<c_char>; 16], mut n: u32) -> *const c_char {
    let mut tmp = [0u8; 10];
    let mut len = 0usize;
    loop {
        tmp[len] = b'0' + (n % 10) as u8;
        len += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    let p = buf.as_mut_ptr() as *mut u8;
    unsafe {
        for i in 0..len {
            *p.add(i) = tmp[len - 1 - i];
        }
        *p.add(len) = 0;
        p as *const c_char
    }
}
const AVM_FRAME_ROOT: usize = 514;
const AVM_REGISTER_ROOT: usize = AVM_FRAME_ROOT + AVM_FRAMES * 4;

const AVM_GLOBAL: usize = 0;
const AVM_RESULT: usize = 1;

const AVM_SCOPE: usize = 0;
const AVM_THIS: usize = 1;
const AVM_FUNCTION: usize = 2;
const AVM_TARGET: usize = 3;

const AVM_PROTO: i32 = -1;
const AVM_CODE: i32 = -2;
const AVM_CLOSURE: i32 = -3;
const AVM_DEF_TARGET: i32 = -4;
const AVM_FLAGS: i32 = -5;
const AVM_OWNER: i32 = -6;
const AVM_SUPER_RECEIVER: i32 = -7;
const AVM_CONSTRUCTOR: i32 = -8;
const AVM_SUPER_CONSTRUCTOR: i32 = -9;

static SERIAL: AtomicU32 = AtomicU32::new(0);

#[repr(C)]
#[derive(Copy, Clone)]
struct AvmFunction {
    code: *const u8,
    parameters: *const u8,
    length: u32,
    argument_count: u32,
    parameter_length: u32,
    registers: u32,
    flags: u32,
    pool: u32,
    version2: bool,
    native: *mut c_char,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct AvmPool {
    source: *const u8,
    strings: *mut *const c_char,
    count: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct AvmFrame {
    code: *const u8,
    length: u32,
    pc: u32,
    stack_base: u32,
    register_base: u32,
    register_count: u32,
    pool: u32,
    result: bool,
    construct: bool,
}

#[repr(C)]
struct Avm1 {
    r: *mut lv_runtime_t,
    host: dg_avm1_host_t,
    context: *mut c_void,
    identity: u32,
    version: u32,
    depth: u32,
    stack_top: u32,
    register_top: u32,
    function_count: u32,
    pool_count: u32,
    native_depth: u32,
    span: lv_root_span_t,
    roots: [lv_t; AVM_ROOTS],
    frames: [AvmFrame; AVM_FRAMES],
    functions: [AvmFunction; AVM_FUNCTIONS],
    pools: [AvmPool; AVM_POOLS],
    instruction_roots: *mut lv_root_span_t,
}

#[inline]
fn as_avm(v: *mut dg_avm1_t) -> *mut Avm1 {
    v as *mut Avm1
}

#[inline]
fn as_opaque(v: *mut Avm1) -> *mut dg_avm1_t {
    v as *mut dg_avm1_t
}

#[inline]
fn is_c_space(b: u8) -> bool {
    b == b' ' || (0x09..=0x0d).contains(&b)
}

/// Parse a C `strtod`-compatible numeric string (handles whitespace, signs,
/// decimal floats, hex floats/ints `0x...`, `inf`/`infinity`, `nan`).
/// Returns `0.0` for empty/whitespace-only strings, `f64::NAN` on syntax errors.
fn parse_avm_number(bytes: &[u8]) -> f64 {
    let mut start = 0usize;
    while start < bytes.len() && is_c_space(bytes[start]) {
        start += 1;
    }
    if start == bytes.len() {
        return 0.0;
    }
    let mut end = bytes.len();
    while end > start && is_c_space(bytes[end - 1]) {
        end -= 1;
    }
    let trimmed = &bytes[start..end];
    if !trimmed.is_ascii() {
        return f64::NAN;
    }

    let (neg, body) = match trimmed[0] {
        b'-' => (true, &trimmed[1..]),
        b'+' => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if body.is_empty() {
        return f64::NAN;
    }

    if body.eq_ignore_ascii_case(b"inf") || body.eq_ignore_ascii_case(b"infinity") {
        return if neg { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    if body.eq_ignore_ascii_case(b"nan")
        || (body.len() >= 5
            && body[..4].eq_ignore_ascii_case(b"nan(")
            && body[body.len() - 1] == b')'
            && body[4..body.len() - 1]
                .iter()
                .all(|&c| c.is_ascii_alphanumeric() || c == b'_'))
    {
        return f64::NAN;
    }

    if body.len() >= 2 && body[0] == b'0' && (body[1] == b'x' || body[1] == b'X') {
        return parse_hex_float(&body[2..], neg);
    }

    // Validate strict C decimal float grammar before calling f64::from_str.
    let mut i = 0usize;
    let mut has_digit = false;
    while i < body.len() && body[i].is_ascii_digit() {
        has_digit = true;
        i += 1;
    }
    if i < body.len() && body[i] == b'.' {
        i += 1;
        while i < body.len() && body[i].is_ascii_digit() {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        return f64::NAN;
    }
    if i < body.len() && (body[i] == b'e' || body[i] == b'E') {
        i += 1;
        if i < body.len() && (body[i] == b'+' || body[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < body.len() && body[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return f64::NAN;
        }
    }
    if i != body.len() {
        return f64::NAN;
    }

    // SAFETY: `trimmed` is verified pure ASCII above.
    let s = unsafe { core::str::from_utf8_unchecked(trimmed) };
    s.parse::<f64>().unwrap_or(f64::NAN)
}

fn parse_hex_float(s: &[u8], neg: bool) -> f64 {
    let mut i = 0usize;
    let mut has_digit = false;
    let mut seen_dot = false;
    let mut mantissa: u64 = 0;
    let mut sig_bits: u32 = 0;
    let mut sticky = false;
    let mut exp2: i64 = 0;

    while i < s.len() {
        let b = s[i];
        if b == b'.' && !seen_dot {
            seen_dot = true;
            i += 1;
            continue;
        }
        let digit = match b {
            b'0'..=b'9' => (b - b'0') as u64,
            b'a'..=b'f' => (b - b'a' + 10) as u64,
            b'A'..=b'F' => (b - b'A' + 10) as u64,
            _ => break,
        };
        has_digit = true;
        i += 1;
        if mantissa == 0 && digit == 0 {
            if seen_dot {
                exp2 = exp2.saturating_sub(4);
            }
            continue;
        }
        if sig_bits < 60 {
            mantissa = (mantissa << 4) | digit;
            sig_bits += 4;
            if seen_dot {
                exp2 = exp2.saturating_sub(4);
            }
        } else {
            if digit != 0 {
                sticky = true;
            }
            if !seen_dot {
                exp2 = exp2.saturating_add(4);
            }
        }
    }
    if !has_digit {
        return f64::NAN;
    }

    if i < s.len() && (s[i] == b'p' || s[i] == b'P') {
        i += 1;
        let exp_neg = if i < s.len() && s[i] == b'-' {
            i += 1;
            true
        } else {
            if i < s.len() && s[i] == b'+' {
                i += 1;
            }
            false
        };
        let exp_start = i;
        let mut pexp: i64 = 0;
        while i < s.len() && s[i].is_ascii_digit() {
            pexp = pexp.saturating_mul(10).saturating_add((s[i] - b'0') as i64);
            i += 1;
        }
        if i == exp_start {
            return f64::NAN;
        }
        if exp_neg {
            exp2 = exp2.saturating_sub(pexp);
        } else {
            exp2 = exp2.saturating_add(pexp);
        }
    }
    if i != s.len() {
        return f64::NAN;
    }

    if mantissa == 0 {
        return if neg { -0.0 } else { 0.0 };
    }

    // Normalize mantissa so MSB is at bit 63, adjusting exp2 to represent
    // value = (mantissa / 2^63) * 2^unbiased_exp.
    let lz = mantissa.leading_zeros();
    mantissa <<= lz;
    let mut unbiased_exp = exp2.saturating_add(63 - i64::from(lz));

    // IEEE 754 f64 has 53 bits of significand (bit 63..=11).
    let bits = if unbiased_exp > 1023 {
        0x7ff0_0000_0000_0000u64
    } else if unbiased_exp >= -1022 {
        let mut sig = mantissa >> 11;
        let rem = mantissa & 0x7ff;
        let half = 0x400u64;
        if rem > half || (rem == half && (sticky || (sig & 1) != 0)) {
            sig += 1;
            if sig == (1u64 << 53) {
                sig >>= 1;
                unbiased_exp += 1;
            }
        }
        if unbiased_exp > 1023 {
            0x7ff0_0000_0000_0000u64
        } else {
            (((unbiased_exp + 1023) as u64) << 52) | (sig & 0x000f_ffff_ffff_ffff)
        }
    } else {
        // Subnormal or underflow
        let shift = (-1022 - unbiased_exp) + 11;
        if shift >= 64 {
            0u64
        } else {
            let mut sig = mantissa >> shift;
            let mask = (1u64 << shift) - 1;
            let rem = mantissa & mask;
            let half = 1u64 << (shift - 1);
            if rem > half || (rem == half && (sticky || (sig & 1) != 0)) {
                sig += 1;
            }
            sig
        }
    };
    let sign_bit = if neg { 1u64 << 63 } else { 0 };
    f64::from_bits(sign_bit | bits)
}

/// Format a finite, non-zero `f64` identically to C `snprintf(buf, n, "%.15g", x)`.
fn format_g15(n: f64) -> String {
    let neg = n < 0.0;
    let abs = n.abs();
    let sci = format!("{abs:.14e}");
    let (mant, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);

    let mut digits = [0u8; 15];
    let mut dlen = 0usize;
    for b in mant.bytes() {
        if b != b'.' && dlen < 15 {
            digits[dlen] = b;
            dlen += 1;
        }
    }

    let mut out = String::with_capacity(32);
    if neg {
        out.push('-');
    }

    if !(-4..15).contains(&exp) {
        // Scientific notation: strip trailing zeros after decimal point.
        let mut last = dlen;
        while last > 1 && digits[last - 1] == b'0' {
            last -= 1;
        }
        out.push(digits[0] as char);
        if last > 1 {
            out.push('.');
            for &d in &digits[1..last] {
                out.push(d as char);
            }
        }
        out.push('e');
        if exp >= 0 {
            out.push('+');
            let e = exp as u32;
            if e < 10 {
                out.push('0');
            }
            out.push_str(&e.to_string());
        } else {
            out.push('-');
            let e = (-exp) as u32;
            if e < 10 {
                out.push('0');
            }
            out.push_str(&e.to_string());
        }
    } else if exp >= 0 {
        let int_digits = (exp as usize) + 1;
        for &d in &digits[..int_digits.min(dlen)] {
            out.push(d as char);
        }
        let mut last = dlen;
        while last > int_digits && digits[last - 1] == b'0' {
            last -= 1;
        }
        if last > int_digits {
            out.push('.');
            for &d in &digits[int_digits..last] {
                out.push(d as char);
            }
        }
    } else {
        // -4 <= exp <= -1
        out.push_str("0.");
        for _ in 0..((-exp - 1) as usize) {
            out.push('0');
        }
        let mut last = dlen;
        while last > 1 && digits[last - 1] == b'0' {
            last -= 1;
        }
        for &d in &digits[..last] {
            out.push(d as char);
        }
    }
    out
}

unsafe fn avm_source_text(v: *mut Avm1, s: *const c_char) -> lv_t {
    unsafe {
        // Supported projectors run on Windows. SWF6 introduced UTF-8; older
        // action strings use the projector's Windows-1252 code page.
        if (*v).version >= 6 {
            return lv_text((*v).r, s, false);
        }
        const CONTROL: [u16; 32] = [
            0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160,
            0x2039, 0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022,
            0x2013, 0x2014, 0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
        ];
        let src = cstr_bytes(s);
        let n = src.len();
        if n > 65536 {
            lv_fail((*v).r, c"AVM1 source string exceeds capacity".as_ptr());
            return 0;
        }
        let text = c_malloc(n * 3 + 1);
        if text.is_null() {
            lv_fail((*v).r, c"AVM1 source string allocation".as_ptr());
            return 0;
        }
        let mut at = 0usize;
        for &byte in src {
            let mut c = u32::from(byte);
            if (128..160).contains(&c) {
                c = u32::from(CONTROL[(c - 128) as usize]);
            }
            if c < 128 {
                *text.add(at) = c as u8;
                at += 1;
            } else if c < 2048 {
                *text.add(at) = (0xc0 | (c >> 6)) as u8;
                *text.add(at + 1) = (0x80 | (c & 63)) as u8;
                at += 2;
            } else {
                *text.add(at) = (0xe0 | (c >> 12)) as u8;
                *text.add(at + 1) = (0x80 | ((c >> 6) & 63)) as u8;
                *text.add(at + 2) = (0x80 | (c & 63)) as u8;
                at += 3;
            }
        }
        *text.add(at) = 0;
        let result = lv_text((*v).r, text as *const c_char, false);
        c_free(text);
        result
    }
}

unsafe fn avm_internal(v: *mut Avm1, object: lv_t, key: i32) -> lv_t {
    unsafe {
        if lv_type(object) != LV_PROPLIST {
            return 0;
        }
        let count = lv_count((*v).r, object);
        for i in 1..=count {
            let k = lv_at((*v).r, object, i * 2 - 1);
            if lv_type(k) == LV_NUMBER && lv_numeric(k) == f64::from(key) {
                return lv_at((*v).r, object, i * 2);
            }
        }
        0
    }
}

unsafe fn avm_internal_set(v: *mut Avm1, object: lv_t, key: i32, value: lv_t) {
    unsafe {
        let count = lv_count((*v).r, object);
        let mut at = count * 2 + 1;
        for i in 1..=count {
            let k = lv_at((*v).r, object, i * 2 - 1);
            if lv_type(k) == LV_NUMBER && lv_numeric(k) == f64::from(key) {
                at = i * 2 - 1;
                break;
            }
        }
        lv_set_at((*v).r, object, at, lv_num(f64::from(key)));
        lv_set_at((*v).r, object, at + 1, value);
    }
}

#[inline]
unsafe fn avm_frame_root(v: *mut Avm1, frame: u32, slot: usize) -> *mut lv_t {
    unsafe { (*v).roots.as_mut_ptr().add(AVM_FRAME_ROOT + (frame as usize) * 4 + slot) }
}

unsafe fn avm_fail_str(v: *mut Avm1, message: &str) {
    unsafe {
        let mut text = [0 as c_char; 160];
        let pc = if (*v).depth != 0 {
            (*v).frames[((*v).depth - 1) as usize].pc
        } else {
            0
        };
        let s = format!("AVM1 at {pc}: {message}");
        write_c_buf(&mut text, s.as_bytes());
        lv_fail((*v).r, text.as_ptr());
    }
}

unsafe fn avm_fail_bytes(v: *mut Avm1, prefix: &[u8], detail: &[u8]) {
    unsafe {
        let mut msg = [0u8; 128];
        let plen = prefix.len().min(msg.len());
        msg[..plen].copy_from_slice(&prefix[..plen]);
        let dlen = detail.len().min(80).min(msg.len() - plen);
        msg[plen..plen + dlen].copy_from_slice(&detail[..dlen]);
        let mut text = [0 as c_char; 160];
        let pc = if (*v).depth != 0 {
            (*v).frames[((*v).depth - 1) as usize].pc
        } else {
            0
        };
        let hdr = format!("AVM1 at {pc}: ");
        let mut out = [0u8; 159];
        let hlen = hdr.len().min(out.len());
        out[..hlen].copy_from_slice(&hdr.as_bytes()[..hlen]);
        let mlen = (plen + dlen).min(out.len() - hlen);
        out[hlen..hlen + mlen].copy_from_slice(&msg[..mlen]);
        write_c_buf(&mut text, &out[..hlen + mlen]);
        lv_fail((*v).r, text.as_ptr());
    }
}

unsafe fn avm_unroot(r: *mut lv_runtime_t, span: *mut lv_root_span_t) {
    unsafe {
        let mut p = &raw mut (*r).external_roots;
        while !(*p).is_null() && *p != span {
            p = &raw mut (**p).next;
        }
        if !(*p).is_null() {
            *p = (*span).next;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_values(v: *mut dg_avm1_t) -> *mut lv_runtime_t {
    unsafe { (*as_avm(v)).r }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_globals(v: *mut dg_avm1_t) -> lv_t {
    unsafe { (*as_avm(v)).roots[AVM_GLOBAL] }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_result(v: *mut dg_avm1_t) -> lv_t {
    unsafe { (*as_avm(v)).roots[AVM_RESULT] }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_boolean(value: bool) -> lv_t {
    lv_make(LV_AVM_BOOLEAN, i32::from(value))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_null() -> lv_t {
    lv_make(LV_AVM_NULL, 0)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_prototype(v: *mut dg_avm1_t, object: lv_t) -> lv_t {
    unsafe { avm_internal(as_avm(v), object, AVM_PROTO) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_set_prototype(
    v: *mut dg_avm1_t,
    object: lv_t,
    prototype: lv_t,
) {
    unsafe {
        let vm = as_avm(v);
        if lv_type(object) != LV_PROPLIST || (prototype != 0 && lv_type(prototype) != LV_PROPLIST) {
            avm_fail_str(vm, "invalid object prototype");
            return;
        }
        avm_internal_set(vm, object, AVM_PROTO, prototype);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_object(v: *mut dg_avm1_t, prototype: lv_t) -> lv_t {
    unsafe {
        let vm = as_avm(v);
        let object = lv_list((*vm).r, 0, ptr::null(), true);
        avm_internal_set(vm, object, AVM_OWNER, lv_num(f64::from((*vm).identity)));
        if prototype != 0 {
            dg_avm1_set_prototype(v, object, prototype);
        }
        object
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_owns(v: *mut dg_avm1_t, object: lv_t) -> bool {
    unsafe {
        let vm = as_avm(v);
        let owner = avm_internal(vm, object, AVM_OWNER);
        lv_type(owner) == LV_NUMBER && lv_numeric(owner) == f64::from((*vm).identity)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_external_key(
    v: *mut dg_avm1_t,
    mut object: lv_t,
    name: *const c_char,
    out: *mut c_char,
    capacity: c_uint,
) -> bool {
    unsafe {
        let vm = as_avm(v);
        let target = cstr_bytes(name);
        let mut found = name;
        let mut depth = 0u32;
        'search: while lv_type(object) == LV_PROPLIST {
            if depth == 256 {
                avm_fail_str(vm, "external property chain exceeds capacity");
                return false;
            }
            let count = lv_count((*vm).r, object);
            for i in 1..=count {
                let k = lv_at((*vm).r, object, i * 2 - 1);
                if lv_type(k) != LV_STRING && lv_type(k) != LV_SYMBOL {
                    continue;
                }
                let s = lv_cstr((*vm).r, k);
                if cstr_bytes(s).eq_ignore_ascii_case(target) {
                    found = s;
                    break 'search;
                }
            }
            depth += 1;
            object = dg_avm1_prototype(v, object);
        }
        let flen = cstr_bytes(found).len();
        if flen >= capacity as usize {
            avm_fail_str(vm, "external property name exceeds capacity");
            return false;
        }
        ptr::copy(found, out, flen + 1);
        true
    }
}

unsafe fn avm_key(v: *mut Avm1, key: lv_t, name: *const c_char) -> bool {
    unsafe {
        if lv_type(key) != LV_STRING && lv_type(key) != LV_SYMBOL {
            return false;
        }
        let text = cstr_bytes(lv_cstr((*v).r, key));
        let target = cstr_bytes(name);
        if (*v).version >= 7 {
            text == target
        } else {
            text.eq_ignore_ascii_case(target)
        }
    }
}

unsafe fn avm_own(v: *mut Avm1, object: lv_t, key: *const c_char) -> u32 {
    unsafe {
        if lv_type(object) != LV_PROPLIST {
            return 0;
        }
        let count = lv_count((*v).r, object);
        for i in 1..=count {
            if avm_key(v, lv_at((*v).r, object, i * 2 - 1), key) {
                return i * 2;
            }
        }
        0
    }
}

unsafe fn avm_own_set(v: *mut Avm1, object: lv_t, key: *const c_char, value: lv_t) {
    unsafe {
        if lv_type(object) != LV_PROPLIST {
            avm_fail_str(v, "property write on non-object");
            return;
        }
        let mut at = avm_own(v, object, key);
        if at == 0 {
            let count = lv_count((*v).r, object);
            at = count * 2 + 2;
            for i in 1..=count {
                if lv_type(lv_at((*v).r, object, i * 2 - 1)) == LV_VOID {
                    at = i * 2;
                    break;
                }
            }
            let k = lv_text((*v).r, key, false);
            lv_set_at((*v).r, object, at - 1, k);
        }
        lv_set_at((*v).r, object, at, value);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_own_get(
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let vm = as_avm(v);
        let at = avm_own(vm, object, key);
        *out = if at != 0 {
            lv_at((*vm).r, object, at)
        } else {
            0
        };
        at != 0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_own_set(
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
    value: lv_t,
) {
    unsafe { avm_own_set(as_avm(v), object, key, value) }
}

unsafe fn avm_attributes(v: *mut Avm1, object: lv_t, key: *const c_char) -> u32 {
    unsafe {
        let flags = avm_internal(v, object, AVM_FLAGS);
        let at = avm_own(v, flags, key);
        if at != 0 {
            lv_numeric(lv_at((*v).r, flags, at)) as u32
        } else {
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_flags(
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
    set: c_uint,
    clear: c_uint,
) {
    unsafe {
        let vm = as_avm(v);
        if lv_type(object) != LV_PROPLIST {
            return;
        }
        let mut flags = avm_internal(vm, object, AVM_FLAGS);
        if flags == 0 {
            flags = dg_avm1_object(v, 0);
            avm_internal_set(vm, object, AVM_FLAGS, flags);
        }
        let count = lv_count((*vm).r, object);
        for i in 1..=count {
            let name = lv_at((*vm).r, object, i * 2 - 1);
            if lv_type(name) != LV_STRING && lv_type(name) != LV_SYMBOL {
                continue;
            }
            if !key.is_null() && !avm_key(vm, name, key) {
                continue;
            }
            let nb = cstr_bytes(lv_cstr((*vm).r, name));
            let mut stable = [MaybeUninit::<c_char>::uninit(); 1024];
            if nb.len() >= stable.len() {
                avm_fail_str(vm, "property name exceeds capacity");
                return;
            }
            let stable_ptr = copy_c_uninit(&mut stable, nb);
            let attrs = ((avm_attributes(vm, object, stable_ptr) | set) & !clear) & 7;
            avm_own_set(vm, flags, stable_ptr, lv_num(f64::from(attrs)));
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_keys(
    v: *mut dg_avm1_t,
    mut object: lv_t,
    inherited: bool,
) -> lv_t {
    unsafe {
        let vm = as_avm(v);
        let keys = lv_list((*vm).r, 0, ptr::null(), false);
        let seen_keys = lv_list((*vm).r, 0, ptr::null(), false);
        let held = [object, keys, seen_keys];
        let mut span = lv_root_span_t {
            next: (*(*vm).r).external_roots,
            values: held.as_ptr(),
            count: 3,
        };
        (*(*vm).r).external_roots = &raw mut span;
        let mut count = 0u32;
        let mut seen_count = 0u32;
        let mut depth = 0u32;
        while lv_type(object) == LV_PROPLIST {
            if depth == 256 {
                avm_fail_str(vm, "cyclic or over-deep enumeration");
                break;
            }
            let obj_count = lv_count((*vm).r, object);
            for i in 1..=obj_count {
                let key = lv_at((*vm).r, object, i * 2 - 1);
                if lv_type(key) != LV_STRING && lv_type(key) != LV_SYMBOL {
                    continue;
                }
                let key_cstr = lv_cstr((*vm).r, key);
                let mut seen = false;
                for j in 1..=seen_count {
                    if avm_key(vm, lv_at((*vm).r, seen_keys, j), key_cstr) {
                        seen = true;
                        break;
                    }
                }
                if !seen {
                    seen_count += 1;
                    lv_set_at((*vm).r, seen_keys, seen_count, key);
                    if (avm_attributes(vm, object, lv_cstr((*vm).r, key)) & 1) == 0 {
                        count += 1;
                        lv_set_at((*vm).r, keys, count, key);
                    }
                }
            }
            if !inherited {
                break;
            }
            object = dg_avm1_prototype(v, object);
            depth += 1;
        }
        avm_unroot((*vm).r, &raw mut span);
        keys
    }
}

unsafe fn avm_get(
    v: *mut Avm1,
    mut object: lv_t,
    key: *const c_char,
    owner: *mut lv_t,
) -> lv_t {
    unsafe {
        let kb = cstr_bytes(key);
        let mut stable = [MaybeUninit::<c_char>::uninit(); 1024];
        if kb.len() >= stable.len() {
            avm_fail_str(v, "property name exceeds capacity");
            return 0;
        }
        let key_ptr = copy_c_uninit(&mut stable, kb);
        let mut value: lv_t = 0;
        if let Some(host_get) = (*v).host.get {
            if host_get((*v).context, as_opaque(v), object, key_ptr, &raw mut value) {
                if !owner.is_null() {
                    *owner = object;
                }
                return value;
            }
        }
        if kb == b"__proto__" {
            return dg_avm1_prototype(as_opaque(v), object);
        }
        let mut depth = 0u32;
        while lv_type(object) == LV_PROPLIST {
            if depth == 256 {
                avm_fail_str(v, "cyclic or over-deep prototype chain");
                return 0;
            }
            let at = avm_own(v, object, key_ptr);
            if at != 0 {
                if !owner.is_null() {
                    *owner = object;
                }
                return lv_at((*v).r, object, at);
            }
            object = dg_avm1_prototype(as_opaque(v), object);
            depth += 1;
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_get(
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
) -> lv_t {
    unsafe { avm_get(as_avm(v), object, key, ptr::null_mut()) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_set(
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
    value: lv_t,
) {
    unsafe {
        let vm = as_avm(v);
        // AVM1's temporary primitive wrappers do not retain property writes.
        if lv_type(object) != LV_PROPLIST {
            return;
        }
        let kb = cstr_bytes(key);
        let mut stable = [MaybeUninit::<c_char>::uninit(); 1024];
        if kb.len() >= stable.len() {
            avm_fail_str(vm, "property name exceeds capacity");
            return;
        }
        let key_ptr = copy_c_uninit(&mut stable, kb);
        let mut owner = object;
        let mut depth = 0u32;
        while lv_type(owner) == LV_PROPLIST {
            if depth == 256 {
                avm_fail_str(vm, "cyclic or over-deep property write");
                return;
            }
            if avm_own(vm, owner, key_ptr) != 0 {
                if (avm_attributes(vm, owner, key_ptr) & 4) != 0 {
                    return;
                }
                break;
            }
            depth += 1;
            owner = dg_avm1_prototype(v, owner);
        }
        if let Some(host_set) = (*vm).host.set {
            if host_set((*vm).context, v, object, key_ptr, value) {
                return;
            }
        }
        if kb == b"__proto__" {
            dg_avm1_set_prototype(v, object, value);
            return;
        }
        avm_own_set(vm, object, key_ptr, value);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_delete(
    v: *mut dg_avm1_t,
    object: lv_t,
    key: *const c_char,
) -> bool {
    unsafe {
        let vm = as_avm(v);
        let at = avm_own(vm, object, key);
        if at != 0 && (avm_attributes(vm, object, key) & 2) != 0 {
            return false;
        }
        if at != 0 {
            lv_set_at((*vm).r, object, at - 1, 0);
            lv_set_at((*vm).r, object, at, 0);
        }
        let flags = avm_internal(vm, object, AVM_FLAGS);
        if flags != 0 {
            avm_own_set(vm, flags, key, lv_num(0.0));
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_callable(v: *mut dg_avm1_t, object: lv_t) -> bool {
    unsafe {
        let vm = as_avm(v);
        if avm_internal(vm, object, AVM_SUPER_RECEIVER) != 0 {
            return true;
        }
        let code = avm_internal(vm, object, AVM_CODE);
        lv_type(code) == LV_NUMBER
            && lv_numeric(code) > 0.0
            && lv_numeric(code) <= f64::from((*vm).function_count)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_truth(v: *mut dg_avm1_t, value: lv_t) -> bool {
    unsafe {
        let vm = as_avm(v);
        match lv_type(value) {
            LV_VOID | LV_AVM_NULL => false,
            LV_AVM_BOOLEAN => lv_id(value) != 0,
            LV_NUMBER => {
                let n = lv_numeric(value);
                n != 0.0 && !n.is_nan()
            }
            LV_STRING | LV_SYMBOL => *lv_cstr((*vm).r, value) != 0,
            _ => true,
        }
    }
}

unsafe fn avm_primitive(v: *mut Avm1, value: lv_t, string: bool) -> lv_t {
    unsafe {
        if lv_type(value) != LV_PROPLIST {
            return value;
        }
        let names = if string {
            [c"toString".as_ptr(), c"valueOf".as_ptr()]
        } else {
            [c"valueOf".as_ptr(), c"toString".as_ptr()]
        };
        for &name in &names {
            let fn_val = dg_avm1_get(as_opaque(v), value, name);
            let mut out: lv_t = 0;
            if dg_avm1_callable(as_opaque(v), fn_val)
                && dg_avm1_invoke(as_opaque(v), fn_val, value, 0, ptr::null(), 4096, &raw mut out)
                && lv_type(out) != LV_PROPLIST
            {
                return out;
            }
            if (*(*v).r).failed {
                return 0;
            }
        }
        let label = if dg_avm1_callable(as_opaque(v), value)
            && avm_internal(v, value, AVM_SUPER_RECEIVER) == 0
        {
            c"[type Function]".as_ptr()
        } else {
            c"[object Object]".as_ptr()
        };
        lv_text((*v).r, label, false)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_number(v: *mut dg_avm1_t, mut value: lv_t) -> f64 {
    unsafe {
        let vm = as_avm(v);
        value = avm_primitive(vm, value, false);
        match lv_type(value) {
            LV_VOID => {
                if (*vm).version <= 6 {
                    0.0
                } else {
                    f64::NAN
                }
            }
            LV_AVM_NULL => 0.0,
            LV_AVM_BOOLEAN => {
                if lv_id(value) != 0 {
                    1.0
                } else {
                    0.0
                }
            }
            LV_NUMBER => lv_numeric(value),
            LV_STRING | LV_SYMBOL => parse_avm_number(cstr_bytes(lv_cstr((*vm).r, value))),
            _ => f64::NAN,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_string(v: *mut dg_avm1_t, mut value: lv_t) -> lv_t {
    unsafe {
        let vm = as_avm(v);
        value = avm_primitive(vm, value, true);
        match lv_type(value) {
            LV_STRING => value,
            LV_SYMBOL => lv_text((*vm).r, lv_cstr((*vm).r, value), false),
            LV_VOID => lv_text(
                (*vm).r,
                if (*vm).version <= 6 {
                    c"".as_ptr()
                } else {
                    c"undefined".as_ptr()
                },
                false,
            ),
            LV_AVM_NULL => lv_text((*vm).r, c"null".as_ptr(), false),
            LV_AVM_BOOLEAN => lv_text(
                (*vm).r,
                if lv_id(value) != 0 {
                    c"true".as_ptr()
                } else {
                    c"false".as_ptr()
                },
                false,
            ),
            LV_NUMBER => {
                let n = lv_numeric(value);
                let mut text = [0 as c_char; 64];
                if n.is_nan() {
                    write_c_buf(&mut text, b"NaN");
                } else if n.is_infinite() {
                    if n < 0.0 {
                        write_c_buf(&mut text, b"-Infinity");
                    } else {
                        write_c_buf(&mut text, b"Infinity");
                    }
                } else if n == 0.0 {
                    write_c_buf(&mut text, b"0");
                } else {
                    let s = format_g15(n);
                    write_c_buf(&mut text, s.as_bytes());
                }
                lv_text((*vm).r, text.as_ptr(), false)
            }
            _ => lv_text((*vm).r, c"undefined".as_ptr(), false),
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_create(
    r: *mut lv_runtime_t,
    version: c_uint,
    host: dg_avm1_host_t,
    context: *mut c_void,
) -> *mut dg_avm1_t {
    unsafe {
        if SERIAL.load(Ordering::Relaxed) == u32::MAX {
            lv_fail(r, c"AVM1 identity capacity exceeded".as_ptr());
            return ptr::null_mut();
        }
        let v = c_calloc(1, size_of::<Avm1>()) as *mut Avm1;
        if v.is_null() {
            lv_fail(r, c"AVM1 allocation failed".as_ptr());
            return ptr::null_mut();
        }
        let identity = match SERIAL.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
            cur.checked_add(1)
        }) {
            Ok(prev) => prev + 1,
            Err(_) => {
                c_free(v as *mut u8);
                lv_fail(r, c"AVM1 identity capacity exceeded".as_ptr());
                return ptr::null_mut();
            }
        };
        (*v).r = r;
        (*v).identity = identity;
        (*v).version = version;
        (*v).host = host;
        (*v).context = context;
        (*v).span = lv_root_span_t {
            next: (*r).external_roots,
            values: (*v).roots.as_ptr(),
            count: AVM_ROOTS as c_uint,
        };
        (*r).external_roots = &raw mut (*v).span;
        let global = dg_avm1_object(as_opaque(v), 0);
        (*v).roots[AVM_GLOBAL] = global;
        avm_own_set(v, global, c"_global".as_ptr(), global);
        avm_own_set(v, global, c"undefined".as_ptr(), 0);
        avm_own_set(v, global, c"NaN".as_ptr(), lv_float(f64::NAN));
        avm_own_set(v, global, c"Infinity".as_ptr(), lv_float(f64::INFINITY));
        as_opaque(v)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_dispose(v: *mut dg_avm1_t) {
    unsafe {
        if v.is_null() {
            return;
        }
        let vm = as_avm(v);
        avm_unroot((*vm).r, &raw mut (*vm).span);
        for i in 0..(*vm).pool_count as usize {
            c_free((*vm).pools[i].strings as *mut u8);
        }
        for i in 0..(*vm).function_count as usize {
            c_free((*vm).functions[i].native as *mut u8);
        }
        c_free(vm as *mut u8);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_native(v: *mut dg_avm1_t, name: *const c_char) -> lv_t {
    unsafe {
        let vm = as_avm(v);
        let nb = cstr_bytes(name);
        let mut n = 0usize;
        while n < (*vm).function_count as usize {
            let nat = (*vm).functions[n].native;
            if !nat.is_null() && cstr_bytes(nat) == nb {
                break;
            }
            n += 1;
        }
        if n == (*vm).function_count as usize {
            if n == AVM_FUNCTIONS {
                avm_fail_str(vm, "function definition capacity exceeded");
                return 0;
            }
            let copy = c_malloc(nb.len() + 1) as *mut c_char;
            if copy.is_null() {
                avm_fail_str(vm, "native function allocation failed");
                return 0;
            }
            ptr::copy_nonoverlapping(name, copy, nb.len() + 1);
            (*vm).functions[n].native = copy;
            (*vm).function_count += 1;
        }
        let fn_val = dg_avm1_object(v, 0);
        avm_internal_set(vm, fn_val, AVM_CODE, lv_num((n + 1) as f64));
        fn_val
    }
}

unsafe fn avm_u16(v: *mut Avm1, b: *const u8, length: u32, at: &mut u32) -> u32 {
    unsafe {
        if *at > length || length - *at < 2 {
            avm_fail_str(v, "truncated u16");
            return 0;
        }
        let n = u32::from(*b.add(*at as usize)) | (u32::from(*b.add(*at as usize + 1)) << 8);
        *at += 2;
        n
    }
}

unsafe fn avm_cstring(v: *mut Avm1, b: *const u8, length: u32, at: &mut u32) -> *const c_char {
    unsafe {
        if *at > length {
            avm_fail_str(v, "string outside action");
            return c"".as_ptr();
        }
        let rem = (length - *at) as usize;
        let slice = core::slice::from_raw_parts(b.add(*at as usize), rem);
        let Some(pos) = slice.iter().position(|&byte| byte == 0) else {
            avm_fail_str(v, "unterminated string");
            return c"".as_ptr();
        };
        let text = b.add(*at as usize) as *const c_char;
        *at += (pos as u32) + 1;
        text
    }
}

unsafe fn avm_push(v: *mut Avm1, value: lv_t) -> bool {
    unsafe {
        if (*v).stack_top as usize == AVM_STACK {
            avm_fail_str(v, "operand stack capacity exceeded");
            return false;
        }
        let top = (*v).stack_top as usize;
        (*v).roots[2 + top] = value;
        (*v).stack_top += 1;
        true
    }
}

unsafe fn avm_pop(v: *mut Avm1) -> lv_t {
    unsafe {
        let base = if (*v).depth != 0 {
            (*v).frames[((*v).depth - 1) as usize].stack_base
        } else {
            0
        };
        if (*v).stack_top <= base {
            avm_fail_str(v, "operand stack underflow");
            return 0;
        }
        (*v).stack_top -= 1;
        let top = (*v).stack_top as usize;
        let value = (*v).roots[2 + top];
        (*v).roots[2 + top] = 0;
        if !(*v).instruction_roots.is_null() {
            let span = (*v).instruction_roots;
            if (*span).count as usize == AVM_ARGUMENTS + 4 {
                avm_fail_str(v, "instruction temporary capacity exceeded");
                return 0;
            }
            let idx = (*span).count as usize;
            *((*span).values as *mut lv_t).add(idx) = value;
            (*span).count += 1;
        }
        value
    }
}

unsafe fn avm_scope(v: *mut Avm1, slot: usize) -> lv_t {
    unsafe {
        if (*v).depth != 0 {
            *avm_frame_root(v, (*v).depth - 1, slot)
        } else {
            (*v).roots[AVM_GLOBAL]
        }
    }
}

unsafe fn avm_target(v: *mut Avm1, target: lv_t) -> lv_t {
    unsafe {
        if lv_type(target) == LV_PROPLIST {
            return target;
        }
        let text = dg_avm1_string(as_opaque(v), target);
        let path = lv_cstr((*v).r, text);
        if *path == 0 {
            return avm_scope(v, AVM_TARGET);
        }
        if let Some(host_target) = (*v).host.target {
            return host_target((*v).context, as_opaque(v), avm_scope(v, AVM_TARGET), path);
        }
        0
    }
}

unsafe fn avm_variable(
    v: *mut Avm1,
    name: *const c_char,
    owner: *mut lv_t,
    key: *mut c_char,
    capacity: usize,
) -> lv_t {
    unsafe {
        let nb = cstr_bytes(name);
        if nb.len() >= capacity {
            avm_fail_str(v, "variable path exceeds capacity");
            return 0;
        }
        ptr::copy_nonoverlapping(name, key, nb.len() + 1);
        let key_slice = core::slice::from_raw_parts(key as *const u8, nb.len());
        let sep_pos = key_slice
            .iter()
            .rposition(|&b| b == b':')
            .or_else(|| key_slice.iter().rposition(|&b| b == b'.'));
        if let Some(pos) = sep_pos {
            *key.add(pos) = 0;
            let mut object: lv_t = 0;
            if let Some(host_target) = (*v).host.target {
                object = host_target((*v).context, as_opaque(v), avm_scope(v, AVM_TARGET), key);
            }
            if object == 0 {
                let mut nested = [MaybeUninit::<c_char>::uninit(); 1024];
                let mut ignored: lv_t = 0;
                object = avm_variable(
                    v,
                    key,
                    &raw mut ignored,
                    nested.as_mut_ptr() as *mut c_char,
                    nested.len(),
                );
            }
            let tail_len = nb.len() - (pos + 1);
            ptr::copy(key.add(pos + 1), key, tail_len + 1);
            if !owner.is_null() {
                *owner = object;
            }
            return dg_avm1_get(as_opaque(v), object, key);
        }
        let scopes = avm_scope(v, AVM_SCOPE);
        let count = lv_count((*v).r, scopes);
        for i in 1..=count {
            let object = lv_at((*v).r, scopes, i);
            let value = dg_avm1_get(as_opaque(v), object, key);
            if value != 0 || avm_own(v, object, key) != 0 {
                if !owner.is_null() {
                    *owner = object;
                }
                return value;
            }
        }
        if !owner.is_null() {
            *owner = avm_scope(v, AVM_TARGET);
        }
        0
    }
}

unsafe fn avm_pool(v: *mut Avm1, data: *const u8, length: u32) -> u32 {
    unsafe {
        for i in 0..(*v).pool_count as usize {
            if (*v).pools[i].source == data {
                return (i + 1) as u32;
            }
        }
        let mut at = 0u32;
        let count = avm_u16(v, data, length, &mut at);
        if count > 4096 || (*v).pool_count as usize == AVM_POOLS {
            avm_fail_str(v, "constant pool capacity exceeded");
            return 0;
        }
        let strings = if count != 0 {
            c_calloc(count as usize, size_of::<*const c_char>()) as *mut *const c_char
        } else {
            ptr::null_mut()
        };
        if count != 0 && strings.is_null() {
            avm_fail_str(v, "constant pool allocation failed");
            return 0;
        }
        for i in 0..count as usize {
            if (*(*v).r).failed {
                break;
            }
            *strings.add(i) = avm_cstring(v, data, length, &mut at);
        }
        if at != length || (*(*v).r).failed {
            c_free(strings as *mut u8);
            avm_fail_str(v, "invalid constant pool length");
            return 0;
        }
        let idx = (*v).pool_count as usize;
        (*v).pools[idx] = AvmPool {
            source: data,
            strings,
            count,
        };
        (*v).pool_count += 1;
        (*v).pool_count
    }
}

unsafe fn avm_return(v: *mut Avm1, mut result: lv_t) {
    unsafe {
        let n = (*v).depth - 1;
        let f = (*v).frames[n as usize];
        if f.construct && lv_type(result) != LV_PROPLIST {
            result = *avm_frame_root(v, n, AVM_THIS);
        }
        while (*v).stack_top > f.stack_base {
            (*v).stack_top -= 1;
            (*v).roots[2 + (*v).stack_top as usize] = 0;
        }
        for i in 0..f.register_count as usize {
            (*v).roots[AVM_REGISTER_ROOT + f.register_base as usize + i] = 0;
        }
        (*v).register_top = f.register_base;
        for i in 0..4 {
            *avm_frame_root(v, n, i) = 0;
        }
        (*v).depth -= 1;
        (*v).roots[AVM_RESULT] = result;
        if f.result {
            avm_push(v, result);
        }
    }
}

unsafe fn avm_enter(
    v: *mut Avm1,
    fn_val: lv_t,
    receiver: lv_t,
    owner: lv_t,
    argc: u32,
    args: *const lv_t,
    result: bool,
    construct: bool,
) -> bool {
    unsafe {
        let id = (lv_numeric(avm_internal(v, fn_val, AVM_CODE)) as u32 - 1) as usize;
        let function = (*v).functions[id];
        if (*v).depth as usize == AVM_FRAMES
            || (function.registers as usize)
                > AVM_ROOTS - AVM_REGISTER_ROOT - (*v).register_top as usize
        {
            avm_fail_str(v, "call frame/register capacity exceeded");
            return false;
        }
        let n = (*v).depth;
        (*v).depth += 1;
        let register_base = (*v).register_top;
        let register_count = function.registers;
        (*v).frames[n as usize] = AvmFrame {
            code: function.code,
            length: function.length,
            pc: 0,
            stack_base: (*v).stack_top,
            register_base,
            register_count,
            pool: function.pool,
            result,
            construct,
        };
        (*v).register_top += register_count;
        *avm_frame_root(v, n, AVM_FUNCTION) = fn_val;
        *avm_frame_root(v, n, AVM_THIS) = receiver;
        let target = avm_internal(v, fn_val, AVM_DEF_TARGET);
        *avm_frame_root(v, n, AVM_TARGET) = if target != 0 {
            target
        } else if n != 0 {
            *avm_frame_root(v, n - 1, AVM_TARGET)
        } else {
            (*v).roots[AVM_GLOBAL]
        };
        let closure = avm_internal(v, fn_val, AVM_CLOSURE);
        let scopes = lv_list((*v).r, 0, ptr::null(), false);
        *avm_frame_root(v, n, AVM_SCOPE) = scopes;
        let locals = dg_avm1_object(as_opaque(v), 0);
        lv_set_at((*v).r, scopes, 1, locals);
        let count = if lv_type(closure) == LV_LIST {
            lv_count((*v).r, closure)
        } else {
            0
        };
        for i in 1..=count {
            let s = lv_at((*v).r, closure, i);
            lv_set_at((*v).r, scopes, i + 1, s);
        }
        if count == 0 {
            lv_set_at((*v).r, scopes, 2, *avm_frame_root(v, n, AVM_TARGET));
            lv_set_at((*v).r, scopes, 3, (*v).roots[AVM_GLOBAL]);
        }
        let flags = function.flags;
        let mut reg = 1u32;
        if (flags & 2) == 0 {
            avm_own_set(v, locals, c"this".as_ptr(), receiver);
        }
        let mut super_obj: lv_t = 0;
        if (*v).version >= 6 && ((flags & 32) == 0 || (flags & 16) != 0) {
            super_obj = dg_avm1_object(as_opaque(v), dg_avm1_prototype(as_opaque(v), owner));
            avm_internal_set(v, super_obj, AVM_SUPER_RECEIVER, receiver);
            let mut constructor = avm_internal(v, owner, AVM_CONSTRUCTOR);
            if constructor == 0 {
                constructor = dg_avm1_get(
                    as_opaque(v),
                    dg_avm1_prototype(as_opaque(v), owner),
                    c"constructor".as_ptr(),
                );
            }
            avm_internal_set(v, super_obj, AVM_SUPER_CONSTRUCTOR, constructor);
            if (flags & 32) == 0 {
                avm_own_set(v, locals, c"super".as_ptr(), super_obj);
            }
        }
        let mut arguments: lv_t = 0;
        if (flags & 8) == 0 || (flags & 4) != 0 {
            arguments = dg_avm1_object(as_opaque(v), 0);
            if (flags & 8) == 0 {
                avm_own_set(v, locals, c"arguments".as_ptr(), arguments);
            }
            let mut key = [MaybeUninit::<c_char>::uninit(); 16];
            for i in 0..argc {
                let key_ptr = format_u32_c(&mut key, i);
                avm_own_set(v, arguments, key_ptr, *args.add(i as usize));
            }
            avm_own_set(v, arguments, c"length".as_ptr(), lv_num(f64::from(argc)));
            avm_own_set(v, arguments, c"callee".as_ptr(), fn_val);
            dg_avm1_flags(as_opaque(v), arguments, c"length".as_ptr(), 1, 0);
            dg_avm1_flags(as_opaque(v), arguments, c"callee".as_ptr(), 1, 0);
        }

        let mut at = 0u32;
        for i in 0..function.argument_count {
            if (*(*v).r).failed {
                break;
            }
            let r = if function.version2 {
                let b = u32::from(*function.parameters.add(at as usize));
                at += 1;
                b
            } else {
                0
            };
            let name = avm_cstring(v, function.parameters, function.parameter_length, &mut at);
            let value = if i < argc { *args.add(i as usize) } else { 0 };
            if r != 0 {
                if r >= register_count {
                    avm_fail_str(v, "function argument register overflow");
                    return false;
                }
                (*v).roots[AVM_REGISTER_ROOT + register_base as usize + r as usize] = value;
            } else {
                avm_own_set(v, locals, name, value);
            }
        }

        macro_rules! avm_preload {
            ($flag:expr, $val:expr) => {
                if (flags & ($flag)) != 0 {
                    if reg >= register_count {
                        avm_fail_str(v, "function preload register overflow");
                        return false;
                    }
                    let val = $val;
                    (*v).roots[AVM_REGISTER_ROOT + register_base as usize + reg as usize] = val;
                    reg += 1;
                }
            };
        }
        avm_preload!(1, receiver);
        avm_preload!(4, arguments);
        avm_preload!(16, super_obj);
        avm_preload!(
            64,
            dg_avm1_get(
                as_opaque(v),
                *avm_frame_root(v, n, AVM_TARGET),
                c"_root".as_ptr()
            )
        );
        avm_preload!(
            128,
            dg_avm1_get(
                as_opaque(v),
                *avm_frame_root(v, n, AVM_TARGET),
                c"_parent".as_ptr()
            )
        );
        avm_preload!(256, (*v).roots[AVM_GLOBAL]);
        let _ = reg;

        !(*(*v).r).failed
    }
}

// Native callbacks supply a function value rather than a property key. Find
// its defining object so an inherited method's super starts above that
// method, even when called on a further-derived instance.
unsafe fn avm_function_owner(v: *mut Avm1, mut receiver: lv_t, fn_val: lv_t) -> lv_t {
    unsafe {
        let mut depth = 0u32;
        while lv_type(receiver) == LV_PROPLIST {
            if depth == 256 {
                avm_fail_str(v, "cyclic or over-deep method owner");
                return 0;
            }
            let count = lv_count((*v).r, receiver);
            for i in 1..=count {
                let key = lv_at((*v).r, receiver, i * 2 - 1);
                if (lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL)
                    && lv_at((*v).r, receiver, i * 2) == fn_val
                {
                    return receiver;
                }
            }
            receiver = dg_avm1_prototype(as_opaque(v), receiver);
            depth += 1;
        }
        0
    }
}

unsafe fn avm_call(
    v: *mut Avm1,
    mut fn_val: lv_t,
    mut receiver: lv_t,
    mut owner: lv_t,
    argc: u32,
    args: *const lv_t,
    push: bool,
    construct: bool,
) -> bool {
    unsafe {
        let mut super_receiver = avm_internal(v, fn_val, AVM_SUPER_RECEIVER);
        let mut super_call = super_receiver != 0;
        if super_receiver != 0 {
            receiver = super_receiver;
            fn_val = avm_internal(v, fn_val, AVM_SUPER_CONSTRUCTOR);
            owner = dg_avm1_get(as_opaque(v), fn_val, c"prototype".as_ptr());
        } else {
            super_receiver = avm_internal(v, receiver, AVM_SUPER_RECEIVER);
            if super_receiver != 0 {
                super_call = true;
                receiver = super_receiver;
            }
        }
        if !dg_avm1_callable(as_opaque(v), fn_val) {
            (*v).roots[AVM_RESULT] = 0;
            return !push || avm_push(v, 0);
        }
        if owner == 0 {
            owner = avm_function_owner(v, receiver, fn_val);
        }
        if construct || owner == 0 {
            owner = dg_avm1_get(as_opaque(v), fn_val, c"prototype".as_ptr());
        }
        // SWF6 starts an ordinary call's super at the receiver's parent prototype,
        // even for an inherited override. Calls through super then advance from
        // that selected prototype. SWF7 uses the actual defining method owner.
        if (*v).version == 6 && !construct && !super_call {
            owner = dg_avm1_prototype(as_opaque(v), receiver);
        }
        if argc as usize > AVM_ARGUMENTS {
            avm_fail_str(v, "argument capacity exceeded");
            return false;
        }
        let mut held = [MaybeUninit::<lv_t>::uninit(); AVM_ARGUMENTS + 2];
        let held_ptr = held.as_mut_ptr() as *mut lv_t;
        *held_ptr = fn_val;
        *held_ptr.add(1) = receiver;
        for i in 0..argc as usize {
            *held_ptr.add(i + 2) = *args.add(i);
        }
        let mut span = lv_root_span_t {
            next: (*(*v).r).external_roots,
            values: held_ptr as *const lv_t,
            count: argc + 2,
        };
        (*(*v).r).external_roots = &raw mut span;
        if construct {
            let proto = dg_avm1_get(as_opaque(v), fn_val, c"prototype".as_ptr());
            receiver = dg_avm1_object(as_opaque(v), proto);
            *held_ptr.add(1) = receiver;
            avm_internal_set(v, receiver, AVM_CONSTRUCTOR, fn_val);
        }
        let id = (lv_numeric(avm_internal(v, fn_val, AVM_CODE)) as u32 - 1) as usize;
        let native = (*v).functions[id].native;
        let ok = if !native.is_null() {
            let mut out: lv_t = 0;
            let prev_depth = (*v).native_depth;
            (*v).native_depth += 1;
            let call_ok = if prev_depth == 16 {
                avm_fail_str(v, "native callback depth exceeded");
                false
            } else {
                let res = if let Some(host_call) = (*v).host.call {
                    host_call(
                        (*v).context,
                        as_opaque(v),
                        native,
                        receiver,
                        argc,
                        args,
                        &raw mut out,
                    )
                } else {
                    false
                };
                if !res {
                    avm_fail_bytes(v, b"native function unavailable: ", cstr_bytes(native));
                }
                res
            };
            (*v).native_depth -= 1;
            if construct && lv_type(out) != LV_PROPLIST {
                out = receiver;
            }
            if construct && lv_type(out) == LV_PROPLIST {
                avm_internal_set(v, out, AVM_CONSTRUCTOR, fn_val);
            }
            (*v).roots[AVM_RESULT] = out;
            if push {
                avm_push(v, out);
            }
            call_ok
        } else {
            avm_enter(v, fn_val, receiver, owner, argc, args, push, construct)
        };
        avm_unroot((*v).r, &raw mut span);
        ok && !(*(*v).r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_start(
    v: *mut dg_avm1_t,
    target: lv_t,
    code: *const u8,
    length: c_uint,
) -> bool {
    unsafe {
        let vm = as_avm(v);
        if (*vm).depth != 0 {
            avm_fail_str(vm, "action started while VM busy");
            return false;
        }
        if code.is_null() || length == 0 || length > 1024 * 1024 || lv_type(target) != LV_PROPLIST {
            avm_fail_str(vm, "invalid action entry");
            return false;
        }
        (*vm).depth = 1;
        (*vm).stack_top = 0;
        (*vm).register_top = 4;
        (*vm).frames[0] = AvmFrame {
            code,
            length,
            pc: 0,
            stack_base: 0,
            register_base: 0,
            register_count: 4,
            pool: 0,
            result: false,
            construct: false,
        };
        *avm_frame_root(vm, 0, AVM_THIS) = target;
        *avm_frame_root(vm, 0, AVM_TARGET) = target;
        let scopes = lv_list((*vm).r, 0, ptr::null(), false);
        *avm_frame_root(vm, 0, AVM_SCOPE) = scopes;
        lv_set_at((*vm).r, scopes, 1, target);
        lv_set_at((*vm).r, scopes, 2, (*vm).roots[AVM_GLOBAL]);
        (*vm).roots[AVM_RESULT] = 0;
        !(*(*vm).r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_invoke(
    v: *mut dg_avm1_t,
    fn_val: lv_t,
    receiver: lv_t,
    argc: c_uint,
    args: *const lv_t,
    budget: c_uint,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let vm = as_avm(v);
        let depth = (*vm).depth;
        if !avm_call(vm, fn_val, receiver, 0, argc, args, false, false) {
            return false;
        }
        let status = avm_run_until(vm, budget, depth);
        if status == DG_AVM1_BUSY {
            avm_fail_str(vm, "synchronous call instruction bound exceeded");
            return false;
        }
        *out = (*vm).roots[AVM_RESULT];
        status == DG_AVM1_IDLE
    }
}

unsafe fn avm_name(v: *mut Avm1, value: lv_t, out: &mut [MaybeUninit<c_char>]) -> bool {
    unsafe {
        let text = dg_avm1_string(as_opaque(v), value);
        let s = cstr_bytes(lv_cstr((*v).r, text));
        if s.len() >= out.len() {
            avm_fail_str(v, "action name exceeds capacity");
            return false;
        }
        copy_c_uninit(out, s);
        !(*(*v).r).failed
    }
}

unsafe fn avm_arguments(v: *mut Avm1, args: &mut [MaybeUninit<lv_t>; AVM_ARGUMENTS]) -> u32 {
    unsafe {
        let count = dg_avm1_number(as_opaque(v), avm_pop(v));
        if !count.is_finite()
            || count < 0.0
            || count > AVM_ARGUMENTS as f64
            || count.floor() != count
        {
            avm_fail_str(v, "invalid argument count");
            return 0;
        }
        let n = count as u32;
        for i in 0..n as usize {
            args[i].write(avm_pop(v));
        }
        n
    }
}

unsafe fn avm_native_call(
    v: *mut Avm1,
    name: *const c_char,
    receiver: lv_t,
    argc: u32,
    args: *const lv_t,
) -> bool {
    unsafe {
        let mut out: lv_t = 0;
        let ok = if let Some(host_call) = (*v).host.call {
            host_call(
                (*v).context,
                as_opaque(v),
                name,
                receiver,
                argc,
                args,
                &raw mut out,
            )
        } else {
            false
        };
        if !ok {
            avm_fail_bytes(v, b"native action unavailable: ", cstr_bytes(name));
        }
        ok
    }
}

unsafe fn avm_equal(v: *mut Avm1, mut a: lv_t, mut b: lv_t, strict: bool) -> bool {
    unsafe {
        let mut ta = lv_type(a);
        let mut tb = lv_type(b);
        if ta == LV_SYMBOL {
            ta = LV_STRING;
        }
        if tb == LV_SYMBOL {
            tb = LV_STRING;
        }
        if ta == tb {
            if ta == LV_NUMBER {
                return lv_numeric(a) == lv_numeric(b);
            }
            if ta == LV_STRING {
                return cstr_bytes(lv_cstr((*v).r, a)) == cstr_bytes(lv_cstr((*v).r, b));
            }
            return a == b;
        }
        if strict {
            return false;
        }
        if (ta == LV_VOID && tb == LV_AVM_NULL) || (tb == LV_VOID && ta == LV_AVM_NULL) {
            return true;
        }
        if ta == LV_VOID || tb == LV_VOID || ta == LV_AVM_NULL || tb == LV_AVM_NULL {
            return false;
        }
        if ta == LV_AVM_BOOLEAN {
            a = lv_num(if lv_id(a) != 0 { 1.0 } else { 0.0 });
        }
        if tb == LV_AVM_BOOLEAN {
            b = lv_num(if lv_id(b) != 0 { 1.0 } else { 0.0 });
        }
        ta = lv_type(a);
        tb = lv_type(b);
        if ta == LV_PROPLIST && (tb == LV_NUMBER || tb == LV_STRING || tb == LV_SYMBOL) {
            a = avm_primitive(v, a, false);
        }
        if tb == LV_PROPLIST && (ta == LV_NUMBER || ta == LV_STRING || ta == LV_SYMBOL) {
            b = avm_primitive(v, b, false);
        }
        ta = lv_type(a);
        tb = lv_type(b);
        if ta == LV_NUMBER || tb == LV_NUMBER {
            return dg_avm1_number(as_opaque(v), a) == dg_avm1_number(as_opaque(v), b);
        }
        false
    }
}

unsafe fn avm_uint(v: *mut Avm1, value: lv_t) -> u32 {
    unsafe {
        let mut n = dg_avm1_number(as_opaque(v), value);
        if !n.is_finite() || n == 0.0 {
            return 0;
        }
        n = n.trunc() % 4294967296.0;
        if n < 0.0 {
            n += 4294967296.0;
        }
        n as u32
    }
}

unsafe fn avm_define_function(
    v: *mut Avm1,
    f: *mut AvmFrame,
    opcode: u32,
    data: *const u8,
    size: u32,
) {
    unsafe {
        let mut at = 0u32;
        let name = avm_cstring(v, data, size, &mut at);
        let argc = avm_u16(v, data, size, &mut at);
        let mut registers = 4u32;
        let mut flags = 0u32;
        if argc as usize > AVM_ARGUMENTS {
            avm_fail_str(v, "function argument capacity exceeded");
            return;
        }
        let version2 = opcode == 0x8e;
        if version2 {
            if at == size {
                avm_fail_str(v, "truncated function registers");
                return;
            }
            registers = u32::from(*data.add(at as usize));
            at += 1;
            flags = avm_u16(v, data, size, &mut at);
            if (flags & !511u32) != 0 {
                avm_fail_str(v, "invalid function preload flags");
                return;
            }
            if (flags & 3) == 3 || (flags & 12) == 12 || (flags & 48) == 48 {
                avm_fail_str(v, "conflicting function preload/suppress flags");
                return;
            }
        }
        let parameters = at;
        for _ in 0..argc {
            if (*(*v).r).failed {
                break;
            }
            if version2 {
                if at == size {
                    avm_fail_str(v, "truncated parameter register");
                    return;
                }
                at += 1;
            }
            avm_cstring(v, data, size, &mut at);
        }
        let parameter_length = at - parameters;
        let length = avm_u16(v, data, size, &mut at);
        if (*(*v).r).failed || at != size || length > (*f).length - (*f).pc {
            avm_fail_str(v, "invalid function body range");
            return;
        }
        let body = (*f).code.add((*f).pc as usize);
        (*f).pc += length;
        let pool = (*f).pool;
        let mut id = 0usize;
        while id < (*v).function_count as usize
            && ((*v).functions[id].code != body || (*v).functions[id].pool != pool)
        {
            id += 1;
        }
        if id == (*v).function_count as usize {
            if id == AVM_FUNCTIONS {
                avm_fail_str(v, "function definition capacity exceeded");
                return;
            }
            (*v).functions[id] = AvmFunction {
                code: body,
                parameters: data.add(parameters as usize),
                length,
                argument_count: argc,
                parameter_length,
                registers,
                flags,
                pool,
                version2,
                native: ptr::null_mut(),
            };
            (*v).function_count += 1;
        }
        let fn_val = dg_avm1_object(as_opaque(v), 0);
        avm_internal_set(v, fn_val, AVM_CODE, lv_num((id + 1) as f64));
        avm_internal_set(v, fn_val, AVM_CLOSURE, avm_scope(v, AVM_SCOPE));
        avm_internal_set(v, fn_val, AVM_DEF_TARGET, avm_scope(v, AVM_TARGET));
        let object = dg_avm1_get(as_opaque(v), (*v).roots[AVM_GLOBAL], c"Object".as_ptr());
        let obj_proto = dg_avm1_get(as_opaque(v), object, c"prototype".as_ptr());
        let prototype = dg_avm1_object(as_opaque(v), obj_proto);
        avm_own_set(v, fn_val, c"prototype".as_ptr(), prototype);
        avm_own_set(v, prototype, c"constructor".as_ptr(), fn_val);
        dg_avm1_flags(as_opaque(v), fn_val, c"prototype".as_ptr(), 1, 0);
        dg_avm1_flags(as_opaque(v), prototype, c"constructor".as_ptr(), 1, 0);
        if *name != 0 {
            let scopes = avm_scope(v, AVM_SCOPE);
            avm_own_set(v, lv_at((*v).r, scopes, 1), name, fn_val);
        } else {
            avm_push(v, fn_val);
        }
    }
}

unsafe fn avm_push_data(v: *mut Avm1, f: *mut AvmFrame, data: *const u8, size: u32) {
    unsafe {
        let mut at = 0u32;
        while at < size && !(*(*v).r).failed {
            let ty = u32::from(*data.add(at as usize));
            at += 1;
            let value: lv_t = match ty {
                0 => {
                    let s = avm_cstring(v, data, size, &mut at);
                    avm_source_text(v, s)
                }
                1 => {
                    if size - at < 4 {
                        avm_fail_str(v, "truncated float");
                        return;
                    }
                    let bits = u32::from(*data.add(at as usize))
                        | (u32::from(*data.add(at as usize + 1)) << 8)
                        | (u32::from(*data.add(at as usize + 2)) << 16)
                        | (u32::from(*data.add(at as usize + 3)) << 24);
                    at += 4;
                    lv_float(f64::from(f32::from_bits(bits)))
                }
                2 => dg_avm1_null(),
                3 => 0,
                4 => {
                    if at == size || u32::from(*data.add(at as usize)) >= (*f).register_count {
                        avm_fail_str(v, "invalid register operand");
                        return;
                    }
                    let reg = usize::from(*data.add(at as usize));
                    at += 1;
                    (*v).roots[AVM_REGISTER_ROOT + (*f).register_base as usize + reg]
                }
                5 => {
                    if at == size || *data.add(at as usize) > 1 {
                        avm_fail_str(v, "invalid boolean operand");
                        return;
                    }
                    let b = *data.add(at as usize) != 0;
                    at += 1;
                    dg_avm1_boolean(b)
                }
                6 => {
                    if size - at < 8 {
                        avm_fail_str(v, "truncated double");
                        return;
                    }
                    let mut bits = 0u64;
                    for i in 0..8usize {
                        let off = if i < 4 { i + 4 } else { i - 4 };
                        bits |= u64::from(*data.add(at as usize + off)) << (i * 8);
                    }
                    at += 8;
                    lv_float(f64::from_bits(bits))
                }
                7 => {
                    if size - at < 4 {
                        avm_fail_str(v, "truncated integer");
                        return;
                    }
                    let bits = u32::from(*data.add(at as usize))
                        | (u32::from(*data.add(at as usize + 1)) << 8)
                        | (u32::from(*data.add(at as usize + 2)) << 16)
                        | (u32::from(*data.add(at as usize + 3)) << 24);
                    at += 4;
                    lv_num(f64::from(bits as i32))
                }
                8 | 9 => {
                    let id = if ty == 8 {
                        if at == size {
                            avm_fail_str(v, "truncated constant operand");
                            return;
                        }
                        let b = u32::from(*data.add(at as usize));
                        at += 1;
                        b
                    } else {
                        avm_u16(v, data, size, &mut at)
                    };
                    let pool = (*f).pool;
                    if pool == 0 || id >= (*v).pools[(pool - 1) as usize].count {
                        avm_fail_str(v, "constant operand outside pool");
                        return;
                    }
                    let s = *(*v).pools[(pool - 1) as usize].strings.add(id as usize);
                    avm_source_text(v, s)
                }
                _ => {
                    avm_fail_str(v, "unknown Push value type");
                    return;
                }
            };
            avm_push(v, value);
        }
    }
}

struct BoundaryEntry {
    code: usize,
    length: u32,
    bits: Vec<u64>,
}

thread_local! {
    static BOUNDARY_CACHE: RefCell<Vec<BoundaryEntry>> = const { RefCell::new(Vec::new()) };
}

unsafe fn avm_boundary(f: *const AvmFrame, target: u32) -> bool {
    unsafe {
        let code = (*f).code;
        let length = (*f).length;
        if target > length {
            return false;
        }
        let code_key = code as usize;
        BOUNDARY_CACHE.with(|cell| {
            let mut cache = cell.borrow_mut();
            if let Some(pos) = cache
                .iter()
                .position(|e| e.code == code_key && e.length == length)
            {
                let entry = &cache[pos];
                let idx = (target >> 6) as usize;
                return idx < entry.bits.len() && ((entry.bits[idx] >> (target & 63)) & 1) != 0;
            }
            let words = ((length as usize) + 64) >> 6;
            let mut bits = vec![0u64; words];
            let mut at = 0u32;
            loop {
                bits[(at >> 6) as usize] |= 1u64 << (at & 63);
                if at >= length {
                    break;
                }
                let opcode = u32::from(*code.add(at as usize));
                at += 1;
                let mut op_len = 0u32;
                if opcode >= 128 {
                    if length - at < 2 {
                        break;
                    }
                    op_len = u32::from(*code.add(at as usize))
                        | (u32::from(*code.add(at as usize + 1)) << 8);
                    at += 2;
                    if op_len > length - at {
                        break;
                    }
                }
                let mut end = at + op_len;
                if opcode == 0x9b || opcode == 0x8e {
                    if op_len < 2 {
                        break;
                    }
                    let body = u32::from(*code.add((end - 2) as usize))
                        | (u32::from(*code.add((end - 1) as usize)) << 8);
                    if body > length - end {
                        break;
                    }
                    end += body;
                }
                at = end;
            }
            let idx = (target >> 6) as usize;
            let ok = idx < bits.len() && ((bits[idx] >> (target & 63)) & 1) != 0;
            if cache.len() >= 16 {
                cache.remove(0);
            }
            cache.push(BoundaryEntry {
                code: code_key,
                length,
                bits,
            });
            ok
        })
    }
}

unsafe fn avm_branch(v: *mut Avm1, f: *mut AvmFrame, data: *const u8, length: u32) {
    unsafe {
        if length != 2 {
            avm_fail_str(v, "invalid branch operand");
            return;
        }
        let offset = i16::from_le_bytes([*data, *data.add(1)]) as i64;
        let next = i64::from((*f).pc) + offset;
        if next < 0 || next > i64::from((*f).length) || !avm_boundary(f, next as u32) {
            avm_fail_str(v, "branch outside action boundary");
            return;
        }
        (*f).pc = next as u32;
    }
}

unsafe fn avm_step(v: *mut Avm1) {
    unsafe {
        let f = (*v).frames.as_mut_ptr().add(((*v).depth - 1) as usize);
        if (*f).pc == (*f).length {
            avm_return(v, 0);
            return;
        }
        if (*f).pc > (*f).length {
            avm_fail_str(v, "program counter outside action");
            return;
        }
        let opcode = u32::from(*(*f).code.add((*f).pc as usize));
        (*f).pc += 1;
        let mut size = 0u32;
        if opcode >= 128 {
            let mut pc = (*f).pc;
            size = avm_u16(v, (*f).code, (*f).length, &mut pc);
            (*f).pc = pc;
        }
        if (*(*v).r).failed || size > (*f).length - (*f).pc {
            avm_fail_str(v, "truncated action record");
            return;
        }
        let data = (*f).code.add((*f).pc as usize);
        (*f).pc += size;

        let mut held = [MaybeUninit::<lv_t>::uninit(); AVM_ARGUMENTS + 4];
        let mut span = lv_root_span_t {
            next: (*(*v).r).external_roots,
            values: held.as_mut_ptr() as *const lv_t,
            count: 0,
        };
        let previous = (*v).instruction_roots;
        (*v).instruction_roots = &raw mut span;
        (*(*v).r).external_roots = &raw mut span;
        (*(*v).r).atomic_depth += 1;
        (*(*v).r).step_serial = (*(*v).r).step_serial.wrapping_add(1);
        (*(*v).r).steps = (*(*v).r).steps.wrapping_add(1);

        let mut name = [MaybeUninit::<c_char>::uninit(); 1024];
        let name_ptr = name.as_ptr() as *const c_char;
        let mut at = 0u32;

        match opcode {
            0 => {
                avm_return(v, 0);
            }
            4 | 5 => {
                let method = if opcode == 4 {
                    c"MovieClip.nextFrame".as_ptr()
                } else {
                    c"MovieClip.prevFrame".as_ptr()
                };
                avm_native_call(v, method, avm_scope(v, AVM_TARGET), 0, ptr::null());
            }
            6 | 7 => {
                let method = if opcode == 6 {
                    c"MovieClip.play".as_ptr()
                } else {
                    c"MovieClip.stop".as_ptr()
                };
                avm_native_call(v, method, avm_scope(v, AVM_TARGET), 0, ptr::null());
            }
            0x0a | 0x0b | 0x0c | 0x0d | 0x3f => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                let left = dg_avm1_number(as_opaque(v), a);
                let right = dg_avm1_number(as_opaque(v), b);
                let res = match opcode {
                    0x0a => left + right,
                    0x0b => left - right,
                    0x0c => left * right,
                    0x0d => left / right,
                    _ => left % right,
                };
                avm_push(v, lv_float(res));
            }
            0x10 | 0x11 => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                let res = if opcode == 0x10 {
                    dg_avm1_truth(as_opaque(v), a) && dg_avm1_truth(as_opaque(v), b)
                } else {
                    dg_avm1_truth(as_opaque(v), a) || dg_avm1_truth(as_opaque(v), b)
                };
                avm_push(v, dg_avm1_boolean(res));
            }
            0x12 => {
                let a = avm_pop(v);
                avm_push(v, dg_avm1_boolean(!dg_avm1_truth(as_opaque(v), a)));
            }
            0x17 => {
                let _ = avm_pop(v);
            }
            0x1c => {
                let a = avm_pop(v);
                if avm_name(v, a, &mut name) {
                    let mut owner: lv_t = 0;
                    let mut key = [MaybeUninit::<c_char>::uninit(); 1024];
                    let val = avm_variable(
                        v,
                        name_ptr,
                        &raw mut owner,
                        key.as_mut_ptr() as *mut c_char,
                        key.len(),
                    );
                    avm_push(v, val);
                }
            }
            0x1d | 0x3c => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                if avm_name(v, a, &mut name) {
                    if opcode == 0x3c {
                        let scopes = avm_scope(v, AVM_SCOPE);
                        avm_own_set(v, lv_at((*v).r, scopes, 1), name_ptr, b);
                    } else {
                        let mut owner: lv_t = 0;
                        let mut key = [MaybeUninit::<c_char>::uninit(); 1024];
                        let key_ptr = key.as_mut_ptr() as *mut c_char;
                        let _ = avm_variable(v, name_ptr, &raw mut owner, key_ptr, key.len());
                        if !(*(*v).r).failed {
                            dg_avm1_set(as_opaque(v), owner, key_ptr, b);
                        }
                    }
                }
            }
            0x20 => {
                let a = avm_target(v, avm_pop(v));
                if lv_type(a) != LV_PROPLIST {
                    avm_fail_str(v, "SetTarget target missing");
                } else {
                    *avm_frame_root(v, (*v).depth - 1, AVM_TARGET) = a;
                }
            }
            0x22 | 0x23 => {
                const PROPERTIES: [&core::ffi::CStr; 22] = [
                    c"_x",
                    c"_y",
                    c"_xscale",
                    c"_yscale",
                    c"_currentframe",
                    c"_totalframes",
                    c"_alpha",
                    c"_visible",
                    c"_width",
                    c"_height",
                    c"_rotation",
                    c"_target",
                    c"_framesloaded",
                    c"_name",
                    c"_droptarget",
                    c"_url",
                    c"_highquality",
                    c"_focusrect",
                    c"_soundbuftime",
                    c"_quality",
                    c"_xmouse",
                    c"_ymouse",
                ];
                let c = if opcode == 0x23 { avm_pop(v) } else { 0 };
                let b = avm_pop(v);
                let a = avm_target(v, avm_pop(v));
                let index = dg_avm1_number(as_opaque(v), b);
                if !(0.0..PROPERTIES.len() as f64).contains(&index) || index.floor() != index {
                    avm_fail_str(v, "invalid indexed property");
                } else if opcode == 0x22 {
                    let val = dg_avm1_get(as_opaque(v), a, PROPERTIES[index as usize].as_ptr());
                    avm_push(v, val);
                } else {
                    dg_avm1_set(as_opaque(v), a, PROPERTIES[index as usize].as_ptr(), c);
                }
            }
            0x26 => {
                let a = dg_avm1_string(as_opaque(v), avm_pop(v));
                if let Some(host_trace) = (*v).host.trace {
                    host_trace((*v).context, lv_cstr((*v).r, a));
                }
            }
            0x27 => {
                let mut args = [0 as lv_t; 6];
                let a = avm_target(v, avm_pop(v));
                args[0] = avm_pop(v);
                let b = avm_pop(v);
                let mut count = 1u32;
                if dg_avm1_truth(as_opaque(v), b) {
                    let y2 = avm_pop(v);
                    let x2 = avm_pop(v);
                    let y1 = avm_pop(v);
                    let x1 = avm_pop(v);
                    args[1] = x1;
                    args[2] = y1;
                    args[3] = x2;
                    args[4] = y2;
                    count = 5;
                }
                avm_native_call(v, c"MovieClip.startDrag".as_ptr(), a, count, args.as_ptr());
            }
            0x28 => {
                avm_native_call(
                    v,
                    c"MovieClip.stopDrag".as_ptr(),
                    avm_scope(v, AVM_TARGET),
                    0,
                    ptr::null(),
                );
            }
            0x30 => {
                let limit = dg_avm1_number(as_opaque(v), avm_pop(v));
                (*(*v).r).random_state = (*(*v).r)
                    .random_state
                    .wrapping_mul(1664525)
                    .wrapping_add(1013904223);
                let val = if limit.is_finite() && limit > 0.0 {
                    (f64::from((*(*v).r).random_state) / 4294967296.0 * limit.floor()).floor()
                } else {
                    0.0
                };
                avm_push(v, lv_num(val));
            }
            0x34 => {
                let mut out: lv_t = 0;
                let ok = if let Some(host_call) = (*v).host.call {
                    host_call(
                        (*v).context,
                        as_opaque(v),
                        c"getTimer".as_ptr(),
                        avm_scope(v, AVM_TARGET),
                        0,
                        ptr::null(),
                        &raw mut out,
                    )
                } else {
                    false
                };
                if !ok {
                    avm_fail_str(v, "clock service unavailable");
                } else {
                    avm_push(v, out);
                }
            }
            0x3a => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                if avm_name(v, b, &mut name) {
                    let ok = dg_avm1_delete(as_opaque(v), a, name_ptr);
                    avm_push(v, dg_avm1_boolean(ok));
                }
            }
            0x3b => {
                let a = avm_pop(v);
                if avm_name(v, a, &mut name) {
                    let mut owner: lv_t = 0;
                    let mut key = [MaybeUninit::<c_char>::uninit(); 1024];
                    let key_ptr = key.as_mut_ptr() as *mut c_char;
                    let _ = avm_variable(v, name_ptr, &raw mut owner, key_ptr, key.len());
                    if !(*(*v).r).failed {
                        let ok = dg_avm1_delete(as_opaque(v), owner, key_ptr);
                        avm_push(v, dg_avm1_boolean(ok));
                    }
                }
            }
            0x3d | 0x40 | 0x52 | 0x53 => {
                let mut args = [MaybeUninit::<lv_t>::uninit(); AVM_ARGUMENTS];
                let mut receiver = avm_scope(v, AVM_TARGET);
                let mut fn_val: lv_t = 0;
                let mut owner: lv_t = 0;
                let a = avm_pop(v);
                if opcode == 0x52 || opcode == 0x53 {
                    receiver = avm_pop(v);
                    if lv_type(a) == LV_VOID || (avm_name(v, a, &mut name) && *name_ptr == 0) {
                        fn_val = receiver;
                    } else if !(*(*v).r).failed {
                        fn_val = avm_get(v, receiver, name_ptr, &raw mut owner);
                    }
                } else if dg_avm1_callable(as_opaque(v), a) {
                    fn_val = a;
                } else if avm_name(v, a, &mut name) {
                    let mut key = [MaybeUninit::<c_char>::uninit(); 1024];
                    fn_val = avm_variable(
                        v,
                        name_ptr,
                        &raw mut receiver,
                        key.as_mut_ptr() as *mut c_char,
                        key.len(),
                    );
                }
                let count = avm_arguments(v, &mut args);
                if !(*(*v).r).failed {
                    avm_call(
                        v,
                        fn_val,
                        receiver,
                        owner,
                        count,
                        args.as_ptr() as *const lv_t,
                        true,
                        opcode == 0x40 || opcode == 0x53,
                    );
                }
            }
            0x3e => {
                let a = avm_pop(v);
                if !(*(*v).r).failed {
                    avm_return(v, a);
                }
            }
            0x41 => {
                let a = avm_pop(v);
                if avm_name(v, a, &mut name) {
                    let scopes = avm_scope(v, AVM_SCOPE);
                    avm_own_set(v, lv_at((*v).r, scopes, 1), name_ptr, 0);
                }
            }
            0x42 | 0x43 => {
                let count = dg_avm1_number(as_opaque(v), avm_pop(v));
                let maximum = if opcode == 0x43 {
                    AVM_ARGUMENTS / 2
                } else {
                    AVM_ARGUMENTS
                };
                if !count.is_finite()
                    || count < 0.0
                    || count > maximum as f64
                    || count.floor() != count
                {
                    avm_fail_str(v, "invalid initializer count");
                } else {
                    let ctor_name = if opcode == 0x43 {
                        c"Object".as_ptr()
                    } else {
                        c"Array".as_ptr()
                    };
                    let constructor = dg_avm1_get(as_opaque(v), (*v).roots[AVM_GLOBAL], ctor_name);
                    let proto = dg_avm1_get(as_opaque(v), constructor, c"prototype".as_ptr());
                    let object = dg_avm1_object(as_opaque(v), proto);
                    let mut idx_buf = [MaybeUninit::<c_char>::uninit(); 16];
                    for i in 0..(count as u32) {
                        if (*(*v).r).failed {
                            break;
                        }
                        let a = avm_pop(v);
                        let prop_ptr = if opcode == 0x43 {
                            let k = avm_pop(v);
                            avm_name(v, k, &mut name);
                            name_ptr
                        } else {
                            format_u32_c(&mut idx_buf, i)
                        };
                        avm_own_set(v, object, prop_ptr, a);
                    }
                    if opcode == 0x42 {
                        avm_own_set(v, object, c"length".as_ptr(), lv_num(count));
                        dg_avm1_flags(as_opaque(v), object, c"length".as_ptr(), 1, 0);
                    }
                    avm_push(v, object);
                }
            }
            0x44 => {
                let a = avm_pop(v);
                let ty = match lv_type(a) {
                    LV_VOID => c"undefined".as_ptr(),
                    LV_AVM_BOOLEAN => c"boolean".as_ptr(),
                    LV_NUMBER => c"number".as_ptr(),
                    LV_STRING | LV_SYMBOL => c"string".as_ptr(),
                    _ => {
                        if dg_avm1_callable(as_opaque(v), a)
                            && avm_internal(v, a, AVM_SUPER_RECEIVER) == 0
                        {
                            c"function".as_ptr()
                        } else {
                            c"object".as_ptr()
                        }
                    }
                };
                let mut b: lv_t = 0;
                let overridden = if lv_type(a) == LV_PROPLIST {
                    if let Some(host_get) = (*v).host.get {
                        host_get(
                            (*v).context,
                            as_opaque(v),
                            a,
                            c"__avm_typeof".as_ptr(),
                            &raw mut b,
                        ) && lv_type(b) == LV_STRING
                    } else {
                        false
                    }
                } else {
                    false
                };
                if overridden {
                    avm_push(v, b);
                } else {
                    avm_push(v, lv_text((*v).r, ty, false));
                }
            }
            0x47 => {
                let b = avm_primitive(v, avm_pop(v), false);
                let a = avm_primitive(v, avm_pop(v), false);
                if lv_type(a) == LV_STRING
                    || lv_type(a) == LV_SYMBOL
                    || lv_type(b) == LV_STRING
                    || lv_type(b) == LV_SYMBOL
                {
                    let a = dg_avm1_string(as_opaque(v), a);
                    let b = dg_avm1_string(as_opaque(v), b);
                    let lb = cstr_bytes(lv_cstr((*v).r, a));
                    let rb = cstr_bytes(lv_cstr((*v).r, b));
                    if lb.len() + rb.len() > 65536 {
                        avm_fail_str(v, "concatenated string exceeds budget");
                    } else {
                        let text = c_malloc(lb.len() + rb.len() + 1);
                        if text.is_null() {
                            avm_fail_str(v, "string allocation failed");
                        } else {
                            ptr::copy_nonoverlapping(lb.as_ptr(), text, lb.len());
                            ptr::copy_nonoverlapping(rb.as_ptr(), text.add(lb.len()), rb.len());
                            *text.add(lb.len() + rb.len()) = 0;
                            let c = lv_text((*v).r, text as *const c_char, false);
                            c_free(text);
                            avm_push(v, c);
                        }
                    }
                } else {
                    let sum = dg_avm1_number(as_opaque(v), a) + dg_avm1_number(as_opaque(v), b);
                    avm_push(v, lv_float(sum));
                }
            }
            0x48 | 0x67 => {
                let b = avm_primitive(v, avm_pop(v), false);
                let a = avm_primitive(v, avm_pop(v), false);
                if (lv_type(a) == LV_STRING || lv_type(a) == LV_SYMBOL)
                    && (lv_type(b) == LV_STRING || lv_type(b) == LV_SYMBOL)
                {
                    let ord = cstr_bytes(lv_cstr((*v).r, a)).cmp(cstr_bytes(lv_cstr((*v).r, b)));
                    let res = if opcode == 0x48 {
                        ord.is_lt()
                    } else {
                        ord.is_gt()
                    };
                    avm_push(v, dg_avm1_boolean(res));
                } else {
                    let left = dg_avm1_number(as_opaque(v), a);
                    let right = dg_avm1_number(as_opaque(v), b);
                    let res = if opcode == 0x48 {
                        left < right
                    } else {
                        left > right
                    };
                    avm_push(v, dg_avm1_boolean(res));
                }
            }
            0x49 | 0x66 => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                let eq = avm_equal(v, a, b, opcode == 0x66);
                avm_push(v, dg_avm1_boolean(eq));
            }
            0x4a => {
                let a = avm_pop(v);
                avm_push(v, lv_float(dg_avm1_number(as_opaque(v), a)));
            }
            0x4b => {
                let a = avm_pop(v);
                avm_push(v, dg_avm1_string(as_opaque(v), a));
            }
            0x4c => {
                if (*v).stack_top <= (*f).stack_base {
                    avm_fail_str(v, "duplicate on empty stack");
                } else {
                    let top = (*v).roots[2 + ((*v).stack_top - 1) as usize];
                    avm_push(v, top);
                }
            }
            0x4d => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                avm_push(v, b);
                avm_push(v, a);
            }
            0x4e => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                if avm_name(v, b, &mut name) {
                    let val = dg_avm1_get(as_opaque(v), a, name_ptr);
                    avm_push(v, val);
                }
            }
            0x4f => {
                let c = avm_pop(v);
                let b = avm_pop(v);
                let a = avm_pop(v);
                if avm_name(v, b, &mut name) {
                    dg_avm1_set(as_opaque(v), a, name_ptr, c);
                }
            }
            0x50 | 0x51 => {
                let a = avm_pop(v);
                let delta = if opcode == 0x50 { 1.0 } else { -1.0 };
                avm_push(v, lv_float(dg_avm1_number(as_opaque(v), a) + delta));
            }
            0x54 => {
                let b = avm_pop(v);
                let mut a = avm_pop(v);
                let prototype = dg_avm1_get(as_opaque(v), b, c"prototype".as_ptr());
                let mut found = false;
                let mut i = 0u32;
                while lv_type(a) == LV_PROPLIST && i < 256 {
                    a = dg_avm1_prototype(as_opaque(v), a);
                    if a != 0 && a == prototype {
                        found = true;
                        break;
                    }
                    i += 1;
                }
                avm_push(v, dg_avm1_boolean(found));
            }
            0x55 | 0x46 => {
                let mut a = avm_pop(v);
                if opcode == 0x46 && avm_name(v, a, &mut name) {
                    let mut owner: lv_t = 0;
                    let mut key = [MaybeUninit::<c_char>::uninit(); 1024];
                    a = avm_variable(
                        v,
                        name_ptr,
                        &raw mut owner,
                        key.as_mut_ptr() as *mut c_char,
                        key.len(),
                    );
                }
                let keys = dg_avm1_keys(as_opaque(v), a, true);
                avm_push(v, dg_avm1_null());
                let count = lv_count((*v).r, keys);
                for i in 1..=count {
                    if (*(*v).r).failed {
                        break;
                    }
                    avm_push(v, lv_at((*v).r, keys, i));
                }
            }
            0x60..=0x65 => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                let left = avm_uint(v, a);
                let right = avm_uint(v, b);
                let shift = right & 31;
                let result = match opcode {
                    0x60 => left & right,
                    0x61 => left | right,
                    0x62 => left ^ right,
                    0x63 => left << shift,
                    0x65 => left >> shift,
                    _ => ((left as i32) >> shift) as u32,
                };
                let val = if opcode == 0x65 {
                    lv_num(f64::from(result))
                } else {
                    lv_num(f64::from(result as i32))
                };
                avm_push(v, val);
            }
            0x69 => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                let proto = dg_avm1_get(as_opaque(v), b, c"prototype".as_ptr());
                let c = dg_avm1_object(as_opaque(v), proto);
                avm_internal_set(v, c, AVM_CONSTRUCTOR, b);
                avm_own_set(v, c, c"constructor".as_ptr(), b);
                dg_avm1_flags(as_opaque(v), c, c"constructor".as_ptr(), 1, 0);
                avm_own_set(v, a, c"prototype".as_ptr(), c);
            }
            0x81 => {
                if size != 2 {
                    avm_fail_str(v, "invalid GotoFrame");
                } else {
                    let frame = avm_u16(v, data, size, &mut at) + 1;
                    let a = lv_num(f64::from(frame));
                    avm_native_call(
                        v,
                        c"MovieClip.gotoAndStop".as_ptr(),
                        avm_scope(v, AVM_TARGET),
                        1,
                        &raw const a,
                    );
                }
            }
            0x87 => {
                if size != 1
                    || u32::from(*data) >= (*f).register_count
                    || (*v).stack_top <= (*f).stack_base
                {
                    avm_fail_str(v, "invalid StoreRegister");
                } else {
                    let reg = usize::from(*data);
                    (*v).roots[AVM_REGISTER_ROOT + (*f).register_base as usize + reg] =
                        (*v).roots[2 + ((*v).stack_top - 1) as usize];
                }
            }
            0x88 => {
                (*f).pool = avm_pool(v, data, size);
            }
            0x8b => {
                let path = avm_cstring(v, data, size, &mut at);
                if at != size {
                    avm_fail_str(v, "invalid SetTarget operand");
                } else {
                    let target = if *path == 0 {
                        avm_scope(v, AVM_THIS)
                    } else if let Some(host_target) = (*v).host.target {
                        host_target((*v).context, as_opaque(v), avm_scope(v, AVM_TARGET), path)
                    } else {
                        0
                    };
                    if lv_type(target) != LV_PROPLIST {
                        avm_fail_str(v, "SetTarget target missing");
                    } else {
                        *avm_frame_root(v, (*v).depth - 1, AVM_TARGET) = target;
                    }
                }
            }
            0x8e | 0x9b => {
                avm_define_function(v, f, opcode, data, size);
            }
            0x96 => {
                avm_push_data(v, f, data, size);
            }
            0x99 => {
                avm_branch(v, f, data, size);
            }
            0x9a => {
                let b = avm_pop(v);
                let a = avm_pop(v);
                if size != 1 || (*data & 0x3c) != 0 {
                    avm_fail_str(v, "invalid GetURL2 flags");
                } else {
                    let args = [a, b, lv_num(f64::from(*data))];
                    avm_native_call(
                        v,
                        c"getURL".as_ptr(),
                        avm_scope(v, AVM_TARGET),
                        3,
                        args.as_ptr(),
                    );
                }
            }
            0x9d => {
                let cond = avm_pop(v);
                if dg_avm1_truth(as_opaque(v), cond) {
                    avm_branch(v, f, data, size);
                } else if size != 2 {
                    avm_fail_str(v, "invalid If operand");
                }
            }
            0x9f => {
                if size == 0
                    || (*data & !3u8) != 0
                    || size != if (*data & 2) != 0 { 3 } else { 1 }
                {
                    avm_fail_str(v, "invalid GotoFrame2 flags");
                } else {
                    let mut a = avm_pop(v);
                    if (*data & 2) != 0 {
                        at = 1;
                        let bias = avm_u16(v, data, size, &mut at);
                        a = lv_num(dg_avm1_number(as_opaque(v), a) + f64::from(bias));
                    }
                    let method = if (*data & 1) != 0 {
                        c"MovieClip.gotoAndPlay".as_ptr()
                    } else {
                        c"MovieClip.gotoAndStop".as_ptr()
                    };
                    avm_native_call(v, method, avm_scope(v, AVM_TARGET), 1, &raw const a);
                }
            }
            _ => {
                let msg = format!("unsupported opcode 0x{opcode:02x}");
                avm_fail_str(v, &msg);
            }
        }

        (*v).instruction_roots = previous;
        avm_unroot((*v).r, &raw mut span);
        (*(*v).r).atomic_depth -= 1;
    }
}

unsafe fn avm_run_until(v: *mut Avm1, mut budget: u32, depth: u32) -> dg_avm1_status_t {
    unsafe {
        while (*v).depth > depth && budget > 0 && !(*(*v).r).failed {
            budget -= 1;
            avm_step(v);
        }
        if crate::lingo::should_collect((*v).r) {
            lv_collect((*v).r);
        }
        if (*(*v).r).failed {
            DG_AVM1_ERROR
        } else if (*v).depth > depth {
            DG_AVM1_BUSY
        } else {
            DG_AVM1_IDLE
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_avm1_run(v: *mut dg_avm1_t, budget: c_uint) -> dg_avm1_status_t {
    unsafe { avm_run_until(as_avm(v), budget, 0) }
}
