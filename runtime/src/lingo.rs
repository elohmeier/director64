//! Lingo VM runtime: value operations, compacting GC with allocation chain,
//! string encoding (UTF-8 / Western CP1252 raw bytes), numeric conversions,
//! chunk expressions, property/list/object protocols, builtins, and bytecode VM.
//!
//! Replaces `runtime/lingo/lingo_runtime.c` and `runtime/lingo/string_encoding.inc`.

#![allow(unsafe_op_in_unsafe_fn)]

use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char, c_int, c_uchar, c_uint, c_void};
use core::fmt::Write as _;
use core::ptr;
use core::slice;

use crate::c_abi::{
    LB_BIN_ADD, LB_BIN_AND, LB_BIN_CONCAT, LB_BIN_CONCAT_SPACE, LB_BIN_CONTAINS, LB_BIN_COUNT,
    LB_BIN_DIV, LB_BIN_EQ, LB_BIN_GE, LB_BIN_GT, LB_BIN_INTERSECTS, LB_BIN_LE, LB_BIN_LT,
    LB_BIN_MOD, LB_BIN_MUL, LB_BIN_NE, LB_BIN_OR, LB_BIN_POW, LB_BIN_STARTS, LB_BIN_SUB,
    LB_BIN_WITHIN, LB_BINARY, LB_BRANCH, LB_CALL, LB_CALL_BUILTIN, LB_CALL_BUILTIN_EXPR, LB_CHUNK,
    LB_CHUNK_COUNT, LB_CHUNK_DELETE, LB_CHUNK_SET, LB_DBL, LB_DECLARE, LB_GET, LB_GLOBAL, LB_INDEX,
    LB_INVOKE, LB_INVOKE_EXPR, LB_INVOKE_LOCAL, LB_INVOKE_LOCAL_EXPR, LB_INVOKE_METHOD,
    LB_INVOKE_METHOD_EXPR, LB_JUMP, LB_LAST_CHUNK, LB_LINE, LB_LIST, LB_LIST_EXTEND, LB_LOCAL,
    LB_NAME_COUNT, LB_NUM8, LB_NUM32, LB_NUMD, LB_REFERENCE, LB_RESULT, LB_RETURN, LB_RETURN_VOID,
    LB_SELF, LB_SELF_SLOT, LB_SET, LB_SET_GLOBAL, LB_SET_INDEX, LB_SET_LOCAL, LB_SET_SELF,
    LB_SET_SELF_SLOT, LB_SET_THE, LB_SYM, LB_TEXT, LB_THE, LB_TRACE, LB_UN_COUNT, LB_UN_NEG,
    LB_UN_NOT, LB_UNARY, LB_VOID, LB_YIELD, LN_ABORT, LN_ABS, LN_ADD, LN_ADDAT, LN_ADDPROP,
    LN_APPEND, LN_ATAN, LN_BITAND, LN_BITNOT, LN_BITOR, LN_BITXOR, LN_CALL, LN_CASTLIB, LN_CHARS,
    LN_CHARTONUM, LN_CLEARGLOBALS, LN_CLEARPROPS, LN_COS, LN_COUNT, LN_COUNT_CHARS, LN_COUNT_ITEMS,
    LN_COUNT_LINES, LN_COUNT_WORDS, LN_DELETEALL, LN_DELETEAT, LN_DELETEONE, LN_DELETEPROP, LN_DO,
    LN_DUPLICATE, LN_EXP, LN_FIELD, LN_FINDPOS, LN_FINDPOSNEAR, LN_FLOAT, LN_FLOATP,
    LN_FRAMESTOHMS, LN_GETAPROP, LN_GETAT, LN_GETLAST, LN_GETONE, LN_GETPOS, LN_GETPROP,
    LN_GETPROPAT, LN_HEIGHT, LN_HEXSTRING, LN_HMSTOFRAMES, LN_ILK, LN_INSIDE, LN_INTEGER,
    LN_INTEGERP, LN_INTERSECT, LN_INTERSECTS, LN_ITEMDELIMITER, LN_LENGTH, LN_LIST, LN_LISTP,
    LN_LOG, LN_MAP, LN_MAX, LN_MAXINTEGER, LN_MEMBER, LN_MIN, LN_NEW, LN_NOTHING, LN_NUMTOCHAR,
    LN_OBJECTP, LN_OFFSET, LN_PI, LN_POINT, LN_POWER, LN_RANDOM, LN_RECT, LN_RESULT, LN_RGB,
    LN_SAVE, LN_SCRIPT, LN_SET_COLOR_PROP, LN_SETAPROP, LN_SETAT, LN_SETPROP, LN_SIN, LN_SORT,
    LN_SQRT, LN_STRING,
    LN_STRINGP,
    LN_SYMBOL, LN_SYMBOLP, LN_TAN, LN_TEXT, LN_TEXT_RANGE, LN_UNION, LN_VALUE, LN_VOIDP, LN_WIDTH,
    LN_XTRA, LV_BYTES, LV_CALL, LV_CALL_SLOTS, LV_CASTLIB, LV_COLOR, LV_CONTINUE,
    LV_DYNAMIC_SYMBOL_SLOTS, LV_DYNAMIC_SYMBOLS, LV_FIELD, LV_FILE, LV_FRAMES, LV_GLOBALS,
    LV_GLOBALS_VIEW, LV_HEAP_BYTES, LV_IMAGE, LV_INSTANCE, LV_LIST, LV_LOCALS, LV_MEMBER,
    LV_NO_SYMBOL, LV_NUMBER, LV_OBJECTS, LV_PROPLIST, LV_RETURN, LV_ROOTS, LV_SCRIPT, LV_SCRIPTS,
    LV_SHARED, LV_SOUND, LV_SPRITE, LV_STACK_SLOTS, LV_STRING, LV_SYMBOL, LV_SYMBOL_BYTES,
    LV_TEXT_BYTES, LV_VOID, LV_WINDOW, LV_XTRA, LV_YIELD, dg_profile_t, lb_symbol_table_t,
    lv_call_cache_t, lv_flow_t, lv_frame_t, lv_handler_t, lv_movie_t, lv_object_t, lv_runtime_t,
    lv_services_t, lv_t, lv_type_t,
};
use crate::c_helpers::{
    dg_p_d5, dg_p_d8, dg_p_d10, dg_p_d85, dg_p_modern, lv_color_index, lv_float, lv_id, lv_is_float, lv_make, lv_numeric,
    lv_type,
};

include!(concat!(env!("OUT_DIR"), "/lingo_names_table.rs"));

const _: () = assert!(LB_NAME_TEXT.len() == LB_NAME_COUNT as usize);
const _: () = assert!(LV_OBJECTS < u16::MAX as u32);

const EMPTY_CSTR: *const c_char = c"".as_ptr();
const LV_GLOBAL_SLOTS: usize = 2048;

struct SyncCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for SyncCell<T> {}

impl<T> SyncCell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }

    #[inline]
    fn get(&self) -> *mut T {
        self.0.get()
    }
}

/// The corpus symbols loaded from the game package (`runtime/package/package.c`);
/// empty until loaded.
static PACKAGE_SYMBOLS: SyncCell<lb_symbol_table_t> = SyncCell::new(lb_symbol_table_t {
    text: ptr::null(),
    count: 0,
    buckets: ptr::null(),
    bucket_count: 0,
});

/// Handle map for `duplicate()` on nested/cyclic lists (synchronous, single-threaded).
static DUPLICATE_COPIES: SyncCell<[u16; LV_OBJECTS as usize]> =
    SyncCell::new([0u16; LV_OBJECTS as usize]);

static EMPTY_ARG: lv_t = 0;

#[inline]
fn dg_p_d7_up(p: &dg_profile_t) -> bool {
    p.version >= 700
}

#[inline]
fn dg_p_cap_random16(p: &dg_profile_t) -> bool {
    p.version >= 700
}

#[inline(always)]
const fn fold_char(c: u8) -> u8 {
    if c >= b'A' && c <= b'Z' { c + 32 } else { c }
}

#[inline(always)]
const fn c_isspace(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

#[inline]
unsafe fn c_strlen(s: *const c_char) -> usize {
    if s.is_null() {
        return 0;
    }
    CStr::from_ptr(s).to_bytes().len()
}

#[inline]
unsafe fn c_bytes<'a>(s: *const c_char) -> &'a [u8] {
    if s.is_null() {
        &[]
    } else {
        CStr::from_ptr(s).to_bytes()
    }
}

#[inline]
unsafe fn equal_text(mut a: *const c_char, mut b: *const c_char) -> bool {
    loop {
        let x = *a as u8;
        let y = *b as u8;
        a = a.add(1);
        b = b.add(1);
        if x != y && fold_char(x) != fold_char(y) {
            return false;
        }
        if x == 0 || y == 0 {
            return x == y;
        }
    }
}

#[inline]
unsafe fn equal_text_bytes(a: *const c_char, b: &[u8]) -> bool {
    let sa = c_bytes(a);
    sa.len() == b.len() && sa.iter().zip(b.iter()).all(|(&x, &y)| fold_char(x) == fold_char(y))
}

#[inline]
unsafe fn cstr_eq_exact(a: *const c_char, b: &[u8]) -> bool {
    c_bytes(a) == b
}

#[inline]
unsafe fn local_name_id(r: *const lv_runtime_t, name: *const c_char) -> u32 {
    if (*r).name_id_for == name {
        u32::from((*r).name_id)
    } else {
        lb_name_id(name)
    }
}

/// Fixed-capacity NUL-terminated C string writer (portable replacement for `snprintf`).
struct CBufWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
    overflowed: bool,
}

impl<'a> CBufWriter<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        if !buf.is_empty() {
            buf[0] = 0;
        }
        Self {
            buf,
            len: 0,
            overflowed: false,
        }
    }

    fn push_bytes(&mut self, bytes: &[u8]) {
        if self.buf.is_empty() {
            self.overflowed = true;
            return;
        }
        let max = self.buf.len() - 1;
        let avail = max.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        if take < bytes.len() {
            self.overflowed = true;
        }
        if take > 0 {
            self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
            self.len += take;
        }
        self.buf[self.len] = 0;
    }

    fn finish(self) -> (usize, bool) {
        if !self.buf.is_empty() {
            self.buf[self.len] = 0;
        }
        (self.len, !self.overflowed)
    }
}

impl core::fmt::Write for CBufWriter<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.push_bytes(s.as_bytes());
        Ok(())
    }
}

#[inline]
unsafe fn c_char_buf_as_u8_mut<'a>(buf: *mut c_char, cap: usize) -> &'a mut [u8] {
    if cap == 0 || buf.is_null() {
        &mut []
    } else {
        slice::from_raw_parts_mut(buf as *mut u8, cap)
    }
}

/// Pure-Rust decimal `strtod` equivalent matching C prefix parsing & `ERANGE`
/// semantics on both native and `wasm32-unknown-unknown`.
///
/// Returns `Some((value, consumed_bytes, range_error))` if a valid decimal
/// number prefix was parsed, or `None` if no number prefix exists.
fn parse_c_double(s: &[u8]) -> Option<(f64, usize, bool)> {
    let mut i = 0;
    while i < s.len() && c_isspace(s[i]) {
        i += 1;
    }
    let start = i;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        i += 1;
    }
    let mut has_digits = false;
    let mut has_nonzero = false;
    while i < s.len() && s[i].is_ascii_digit() {
        has_digits = true;
        if s[i] != b'0' {
            has_nonzero = true;
        }
        i += 1;
    }
    if i < s.len() && s[i] == b'.' {
        i += 1;
        while i < s.len() && s[i].is_ascii_digit() {
            has_digits = true;
            if s[i] != b'0' {
                has_nonzero = true;
            }
            i += 1;
        }
    }
    if !has_digits {
        return None;
    }
    let mantissa_end = i;
    if i < s.len() && (s[i] == b'e' || s[i] == b'E') {
        let mut e = i + 1;
        if e < s.len() && (s[e] == b'+' || s[e] == b'-') {
            e += 1;
        }
        let exp_digits_start = e;
        while e < s.len() && s[e].is_ascii_digit() {
            e += 1;
        }
        if e > exp_digits_start {
            i = e;
        } else {
            i = mantissa_end;
        }
    }
    let token = core::str::from_utf8(&s[start..i]).ok()?;
    let val = token.parse::<f64>().ok()?;
    let range_error = !val.is_finite() || (val == 0.0 && has_nonzero);
    Some((val, i, range_error))
}

/// Pure-Rust implementation of C99 `%.15g` formatting.
fn format_g15(val: f64, out: &mut CBufWriter<'_>) {
    if val.is_nan() {
        if val.is_sign_negative() {
            out.push_bytes(b"-nan");
        } else {
            out.push_bytes(b"nan");
        }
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
            out.push_bytes(b"0");
        }
        return;
    }
    if val.is_sign_negative() {
        out.push_bytes(b"-");
    }
    let abs = val.abs();
    // Format with 15 significant digits (1 leading + 14 fractional) in scientific form.
    let mut sci_raw = [0u8; 40];
    let sci_len = {
        let mut sw = CBufWriter::new(&mut sci_raw);
        let _ = write!(sw, "{abs:.14e}");
        sw.finish().0
    };
    let sci = &sci_raw[..sci_len];
    let e_pos = match sci.iter().position(|&b| b == b'e') {
        Some(p) => p,
        None => {
            out.push_bytes(sci);
            return;
        }
    };
    let exp_str = core::str::from_utf8(&sci[e_pos + 1..]).unwrap_or("0");
    let exp: i32 = exp_str.parse().unwrap_or(0);
    // Extract the 15 significant digits (skipping the decimal point at index 1).
    let mut digits = [0u8; 16];
    let mut dlen = 0usize;
    for &b in &sci[..e_pos] {
        if b.is_ascii_digit() && dlen < digits.len() {
            digits[dlen] = b;
            dlen += 1;
        }
    }
    if dlen == 0 {
        out.push_bytes(b"0");
        return;
    }
    if exp < -4 || exp >= 15 {
        // Scientific notation: d[.frac]e+XX
        out.push_bytes(&digits[..1]);
        let mut frac_end = dlen;
        while frac_end > 1 && digits[frac_end - 1] == b'0' {
            frac_end -= 1;
        }
        if frac_end > 1 {
            out.push_bytes(b".");
            out.push_bytes(&digits[1..frac_end]);
        }
        let sign = if exp >= 0 { '+' } else { '-' };
        let abs_exp = exp.unsigned_abs();
        let _ = write!(out, "e{sign}{abs_exp:02}");
    } else if exp < 0 {
        // Fixed notation: 0.00...digits
        out.push_bytes(b"0.");
        for _ in 0..((-exp - 1) as usize) {
            out.push_bytes(b"0");
        }
        let mut end = dlen;
        while end > 0 && digits[end - 1] == b'0' {
            end -= 1;
        }
        out.push_bytes(&digits[..end]);
    } else {
        // Fixed notation: int_part[.frac_part]
        let int_len = (exp + 1) as usize;
        if int_len >= dlen {
            out.push_bytes(&digits[..dlen]);
            for _ in dlen..int_len {
                out.push_bytes(b"0");
            }
        } else {
            out.push_bytes(&digits[..int_len]);
            let mut frac_end = dlen;
            while frac_end > int_len && digits[frac_end - 1] == b'0' {
                frac_end -= 1;
            }
            if frac_end > int_len {
                out.push_bytes(b".");
                out.push_bytes(&digits[int_len..frac_end]);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Error handling & initialization
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_fail(r: *mut lv_runtime_t, message: *const c_char) {
    if (*r).failed {
        return;
    }
    (*r).failed = true;
    let err_cap = (*r).error.len();
    let mut w = CBufWriter::new(c_char_buf_as_u8_mut((*r).error.as_mut_ptr(), err_cap));
    if (*r).depth != 0 {
        let f = &(*r).frames[((*r).depth - 1) as usize];
        w.push_bytes(c_bytes((*f.movie).name));
        let _ = write!(w, ":{}:", (*f.handler).member);
        w.push_bytes(c_bytes((*f.handler).name));
        let _ = write!(w, ":{}: ", f.line);
        w.push_bytes(c_bytes(message));
    } else {
        w.push_bytes(c_bytes(message));
    }
    w.finish();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_script_fail(r: *mut lv_runtime_t, message: *const c_char) {
    if (*r).failed {
        return;
    }
    lv_fail(r, message);
    (*r).script_error = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_recover_script(r: *mut lv_runtime_t) -> bool {
    if !(*r).failed || !(*r).script_error {
        return false;
    }
    let cap = (*r).last_script_error.len();
    let mut w = CBufWriter::new(c_char_buf_as_u8_mut(
        (*r).last_script_error.as_mut_ptr(),
        cap,
    ));
    w.push_bytes(c_bytes((*r).error.as_ptr()));
    w.finish();
    (*r).script_error_count = (*r).script_error_count.wrapping_add(1);
    (*r).failed = false;
    (*r).script_error = false;
    (*r).aborted = false;
    (*r).yielded = false;
    (*r).error[0] = 0;
    (*r).depth = 0;
    (*r).atomic_depth = 0;
    (*r).arithmetic_depth = 0;
    (*r).result = 0;
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lb_name_id(name: *const c_char) -> c_uint {
    if name.is_null() {
        return LB_NAME_COUNT;
    }
    let mut folded = [0u8; 64];
    let mut n = 0usize;
    while n < folded.len() - 1 {
        let c = *name.add(n) as u8;
        if c == 0 {
            break;
        }
        folded[n] = fold_char(c);
        n += 1;
    }
    if *name.add(n) != 0 {
        return LB_NAME_COUNT;
    }
    let query = &folded[..n];
    let mut low = 0usize;
    let mut high = LB_NAME_COUNT as usize;
    while low < high {
        let mid = (low + high) / 2;
        let entry = LB_NAME_TEXT[mid];
        let entry_bytes = &entry[..entry.len() - 1];
        match query.cmp(entry_bytes) {
            core::cmp::Ordering::Equal => return mid as c_uint,
            core::cmp::Ordering::Less => high = mid,
            core::cmp::Ordering::Greater => low = mid + 1,
        }
    }
    LB_NAME_COUNT
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_init_profile(
    r: *mut lv_runtime_t,
    profile: dg_profile_t,
    services: lv_services_t,
    context: *mut c_void,
    names: *const *const c_char,
    count: c_uint,
    seed: u32,
) {
    ptr::write_bytes(r, 0, 1);
    (*r).profile = profile;
    (*r).services = services;
    (*r).context = context;
    (*r).global_names = names;
    (*r).global_count = count;
    index_globals(r);
    (*r).random_state = if seed != 0 { seed } else { 1 };
    (*r).item_delimiter = b',';
    (*r).allocation_first = LV_OBJECTS as u16;
    (*r).allocation_last = LV_OBJECTS as u16;
    if count > LV_GLOBALS {
        lv_fail(r, c"too many globals".as_ptr());
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_set_profile(r: *mut lv_runtime_t, profile: dg_profile_t) {
    (*r).profile = profile;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_num(number: f64) -> lv_t {
    if (-2147483648.0..=2147483647.0).contains(&number) {
        let i = number as i32;
        if f64::from(i) == number {
            return lv_make(LV_NUMBER, i);
        }
    }
    lv_float(number)
}

// ---------------------------------------------------------------------------
// Heap, objects, allocation chain, GC
// ---------------------------------------------------------------------------

#[inline]
const fn is_object(value: lv_t) -> bool {
    let ty = lv_type(value);
    (ty >= LV_STRING && ty <= LV_PROPLIST && ty != LV_SYMBOL) || ty == LV_INSTANCE
}

unsafe fn object(r: *mut lv_runtime_t, value: lv_t) -> *mut lv_object_t {
    if !is_object(value) {
        lv_script_fail(r, c"operation on a non-object value".as_ptr());
        return ptr::null_mut();
    }
    let id = lv_id(value);
    if id < 0
        || (id as u32) >= LV_OBJECTS
        || u32::from((*r).objects[id as usize].type_) != lv_type(value)
    {
        lv_fail(r, c"invalid heap reference".as_ptr());
        return ptr::null_mut();
    }
    (*r).objects.as_mut_ptr().add(id as usize)
}

#[inline]
unsafe fn bytes_per(obj: *const lv_object_t) -> u32 {
    if u32::from((*obj).type_) >= LV_LIST {
        core::mem::size_of::<lv_t>() as u32
    } else {
        1
    }
}

#[inline]
const fn aligned(n: u32) -> u32 {
    (n + 7) & !7
}

unsafe fn allocation_remove(r: *mut lv_runtime_t, id: u32) {
    let prev = (*r).objects[id as usize].previous;
    let next = (*r).objects[id as usize].next;
    if u32::from(prev) < LV_OBJECTS {
        (*r).objects[prev as usize].next = next;
    } else {
        (*r).allocation_first = next;
    }
    if u32::from(next) < LV_OBJECTS {
        (*r).objects[next as usize].previous = prev;
    } else {
        (*r).allocation_last = prev;
    }
}

unsafe fn allocation_append(r: *mut lv_runtime_t, id: u32) {
    let last = (*r).allocation_last;
    (*r).objects[id as usize].previous = last;
    (*r).objects[id as usize].next = LV_OBJECTS as u16;
    if u32::from(last) < LV_OBJECTS {
        (*r).objects[last as usize].next = id as u16;
    } else {
        (*r).allocation_first = id as u16;
    }
    (*r).allocation_last = id as u16;
}

unsafe fn allocation_insert(r: *mut lv_runtime_t, id: u32) {
    let offset = (*r).objects[id as usize].offset;
    let mut after = LV_OBJECTS;
    let mut i = u32::from((*r).allocation_first);
    while i < LV_OBJECTS {
        if (*r).objects[i as usize].offset > offset {
            break;
        }
        after = i;
        i = u32::from((*r).objects[i as usize].next);
    }
    if after == LV_OBJECTS {
        let first = (*r).allocation_first;
        (*r).objects[id as usize].previous = LV_OBJECTS as u16;
        (*r).objects[id as usize].next = first;
        if u32::from(first) < LV_OBJECTS {
            (*r).objects[first as usize].previous = id as u16;
        } else {
            (*r).allocation_last = id as u16;
        }
        (*r).allocation_first = id as u16;
    } else {
        let next = (*r).objects[after as usize].next;
        (*r).objects[id as usize].previous = after as u16;
        (*r).objects[id as usize].next = next;
        (*r).objects[after as usize].next = id as u16;
        if u32::from(next) < LV_OBJECTS {
            (*r).objects[next as usize].previous = id as u16;
        } else {
            (*r).allocation_last = id as u16;
        }
    }
}

unsafe fn allocate(r: *mut lv_runtime_t, ty: u32, count: u32) -> lv_t {
    let unit = if ty >= LV_LIST {
        core::mem::size_of::<lv_t>() as u32
    } else {
        1
    };
    if count > LV_HEAP_BYTES / unit {
        lv_fail(r, c"native value heap exhausted".as_ptr());
        return 0;
    }
    let bytes = aligned(count * unit);
    let mut offset = (*r).heap_used;
    let mut tail = bytes <= LV_HEAP_BYTES - (*r).heap_used;
    if !tail {
        emergency_collect(r);
        offset = (*r).heap_used;
        tail = bytes <= LV_HEAP_BYTES - (*r).heap_used;
        if !tail {
            offset = emergency_room(r, bytes);
            if offset == u32::MAX {
                lv_fail(r, c"native value heap exhausted".as_ptr());
                return 0;
            }
        }
    }
    let mut handle = LV_OBJECTS;
    for i in (*r).object_hint..LV_OBJECTS {
        if (*r).objects[i as usize].type_ == 0 {
            handle = i;
            break;
        }
    }
    if handle == LV_OBJECTS && emergency_collect(r) {
        for i in (*r).object_hint..LV_OBJECTS {
            if (*r).objects[i as usize].type_ == 0 {
                handle = i;
                break;
            }
        }
    }
    if handle == LV_OBJECTS {
        lv_fail(r, c"native object handles exhausted".as_ptr());
        return 0;
    }
    if tail {
        offset = (*r).heap_used;
    }
    (*r).allocation_serial = (*r).allocation_serial.wrapping_add(1);
    (*r).objects[handle as usize] = lv_object_t {
        offset,
        count,
        capacity: count,
        type_: ty as u8,
        mark: 0,
        geometry: 0,
        sorted: 0,
        script: 0,
        previous: 0,
        next: 0,
        birth: (*r).allocation_serial,
    };
    if tail {
        allocation_append(r, handle);
    } else {
        allocation_insert(r, handle);
    }
    (*r).object_count += 1;
    if (*r).object_count > (*r).object_high_water {
        (*r).object_high_water = (*r).object_count;
    }
    (*r).object_hint = handle + 1;
    if (*r).object_limit <= handle {
        (*r).object_limit = handle + 1;
    }
    if offset + bytes > (*r).heap_used {
        (*r).heap_used = offset + bytes;
        if (*r).heap_used > (*r).heap_high_water {
            (*r).heap_high_water = (*r).heap_used;
        }
    }
    (*r).allocations_since_gc += 1;
    lv_make(ty, handle as i32)
}

// A D8.5 Lingo color has identity. Keep packed colors at the graphics
// boundary and use a GC handle in Lingo. Tag 0x7f is outside the 0..16
// RGB/index tags. A color is a leaf, so its slot needs no heap bytes.
// The script field, unused on leaves, holds the packed color including
// its palette tag. Never expose the slot as a list or copy it on duplicate.
const COLOR_HANDLE: lv_t = lv_make(LV_COLOR, 0x7f00_0000);

#[inline]
const fn is_color_handle(value: lv_t) -> bool {
    value & !0x00ff_ffff == COLOR_HANDLE
}

unsafe fn color_slot(r: *mut lv_runtime_t, color: lv_t) -> *mut lv_object_t {
    let index = lv_id(color) as usize;
    if index >= LV_OBJECTS as usize || (*r).objects[index].type_ != LV_COLOR as u8 {
        lv_fail(r, c"invalid color reference".as_ptr());
        return ptr::null_mut();
    }
    (*r).objects.as_mut_ptr().add(index)
}

pub(crate) unsafe fn color_value(r: *mut lv_runtime_t, packed: lv_t) -> lv_t {
    if !dg_p_d85(&(*r).profile) || is_color_handle(packed) {
        return packed;
    }
    let slot = allocate(r, LV_COLOR, 0);
    if slot == 0 {
        return 0;
    }
    (*r).objects[lv_id(slot) as usize].script = packed as i32;
    COLOR_HANDLE | slot
}

#[inline]
pub(crate) unsafe fn color_snapshot(r: *mut lv_runtime_t, value: lv_t) -> lv_t {
    if !is_color_handle(value) {
        return value;
    }
    let slot = color_slot(r, value);
    if slot.is_null() { 0 } else { lv_make(LV_COLOR, (*slot).script) }
}

unsafe fn set_color_property(
    r: *mut lv_runtime_t, owner: lv_t, prop: *const c_char, value: lv_t,
) -> lv_t {
    let mut rgb = lv_id(color_snapshot(r, owner)) as u32;
    let shift = if equal_text_bytes(prop, b"red") {
        16
    } else if equal_text_bytes(prop, b"green") {
        8
    } else if equal_text_bytes(prop, b"blue") {
        0
    } else if equal_text_bytes(prop, b"paletteindex") {
        let mut pal = 0;
        let mut yld = false;
        if let Some(call) = (*r).services.call
            && call(r, c"paletteindex".as_ptr(), 1, &value, &mut pal, &mut yld)
            && lv_type(pal) == LV_COLOR
        {
            rgb = lv_id(color_snapshot(r, pal)) as u32;
        }
        -1
    } else {
        return owner;
    };
    if shift >= 0 {
        let component = checked_integer(r, value, dg_p_d85(&(*r).profile) && lv_is_float(value));
        rgb = (rgb & !(255 << shift)) | ((component.clamp(0, 255) as u32) << shift);
    }
    if (*r).failed {
        return owner;
    }
    if is_color_handle(owner) {
        let slot = color_slot(r, owner);
        if !slot.is_null() {
            (*slot).script = rgb as i32;
        }
        owner
    } else {
        lv_make(LV_COLOR, rgb as i32)
    }
}

// ---------------------------------------------------------------------------
// Symbols & strings & Western/UTF-8 encoding (string_encoding.inc)
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_use_symbols(table: lb_symbol_table_t) {
    *PACKAGE_SYMBOLS.get() = table;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_symbol(r: *mut lv_runtime_t, text: *const c_char) -> lv_t {
    if (*r).symbol_for == text && (*r).symbol != LV_NO_SYMBOL {
        return lv_make(LV_SYMBOL, (*r).symbol as i32);
    }
    let hash = lv_text_hash(text);
    let syms = *PACKAGE_SYMBOLS.get();
    if syms.bucket_count != 0 {
        let bucket = (hash & (syms.bucket_count - 1)) as usize;
        let start = u32::from(*syms.buckets.add(bucket));
        let end = u32::from(*syms.buckets.add(bucket + 1));
        for id in start..end {
            if equal_text(*syms.text.add(id as usize), text) {
                return lv_make(LV_SYMBOL, id as i32);
            }
        }
    }
    let mask = LV_DYNAMIC_SYMBOL_SLOTS - 1;
    let mut probe = hash & mask;
    loop {
        let slot = u32::from((*r).dynamic_symbol_slot[probe as usize]);
        if slot == 0 {
            let n = c_strlen(text) + 1;
            if (*r).dynamic_symbol_count >= LV_DYNAMIC_SYMBOLS
                || n > (LV_SYMBOL_BYTES - (*r).symbol_text_used) as usize
            {
                lv_fail(r, c"symbol table exhausted".as_ptr());
                return 0;
            }
            let index = (*r).dynamic_symbol_count;
            (*r).dynamic_symbol_count += 1;
            let text_used = (*r).symbol_text_used;
            (*r).dynamic_symbol_offset[index as usize] = text_used as u16;
            ptr::copy_nonoverlapping(
                text as *const u8,
                (*r).symbol_text.as_mut_ptr().add(text_used as usize) as *mut u8,
                n,
            );
            (*r).symbol_text_used += n as u32;
            (*r).dynamic_symbol_slot[probe as usize] = (index + 1) as u16;
            return lv_make(LV_SYMBOL, (syms.count + index) as i32);
        }
        let off = usize::from((*r).dynamic_symbol_offset[(slot - 1) as usize]);
        if equal_text((*r).symbol_text.as_ptr().add(off), text) {
            return lv_make(LV_SYMBOL, (syms.count + slot - 1) as i32);
        }
        probe = (probe + 1) & mask;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_symbol_text(r: *const lv_runtime_t, value: lv_t) -> *const c_char {
    let mut id = lv_id(value) as u32;
    let syms = *PACKAGE_SYMBOLS.get();
    if id < syms.count {
        return *syms.text.add(id as usize);
    }
    id -= syms.count;
    if id < (*r).dynamic_symbol_count {
        let off = usize::from((*r).dynamic_symbol_offset[id as usize]);
        (*r).symbol_text.as_ptr().add(off)
    } else {
        EMPTY_CSTR
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_symbol_id(r: *mut lv_runtime_t, name: *const c_char) -> c_uint {
    if (*r).symbol_for == name && (*r).symbol != LV_NO_SYMBOL {
        return (*r).symbol;
    }
    let value = lv_symbol(r, name);
    if lv_type(value) == LV_SYMBOL {
        lv_id(value) as c_uint
    } else {
        LV_NO_SYMBOL
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_text(r: *mut lv_runtime_t, text: *const c_char, symbol: bool) -> lv_t {
    if symbol {
        return lv_symbol(r, text);
    }
    let length = c_strlen(text);
    if length >= LV_HEAP_BYTES as usize {
        lv_fail(r, c"string exceeds heap".as_ptr());
        return 0;
    }
    let value = allocate(r, LV_STRING, (length as u32) + 1);
    if !(*r).failed {
        let off = (*r).objects[lv_id(value) as usize].offset as usize;
        ptr::copy_nonoverlapping(text as *const u8, (*r).heap.as_mut_ptr().add(off), length + 1);
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_bytes(r: *mut lv_runtime_t, data: *const c_void, size: c_uint) -> lv_t {
    if size >= LV_HEAP_BYTES {
        lv_fail(r, c"string exceeds heap".as_ptr());
        return 0;
    }
    let value = allocate(r, LV_STRING, size + 1);
    if !(*r).failed {
        let off = (*r).objects[lv_id(value) as usize].offset as usize;
        let p = (*r).heap.as_mut_ptr().add(off);
        if size > 0 {
            ptr::copy_nonoverlapping(data as *const u8, p, size as usize);
        }
        *p.add(size as usize) = 0;
        (*r).objects[lv_id(value) as usize].geometry = 1;
    }
    value
}

unsafe fn string_length(r: *mut lv_runtime_t, value: lv_t) -> u32 {
    if lv_type(value) == LV_VOID {
        return 0;
    }
    if lv_type(value) == LV_SYMBOL {
        return c_strlen(lv_symbol_text(r, value)) as u32;
    }
    let o = object(r, value);
    if !o.is_null() && (*o).count != 0 {
        (*o).count - 1
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_cstr(r: *mut lv_runtime_t, value: lv_t) -> *const c_char {
    if lv_type(value) == LV_VOID {
        return EMPTY_CSTR;
    }
    if lv_type(value) == LV_SYMBOL {
        return lv_symbol_text(r, value);
    }
    if lv_type(value) != LV_STRING {
        lv_script_fail(r, c"expected string/symbol".as_ptr());
        return EMPTY_CSTR;
    }
    let obj = object(r, value);
    if !obj.is_null() {
        (*r).heap.as_ptr().add((*obj).offset as usize) as *const c_char
    } else {
        EMPTY_CSTR
    }
}

// --- string_encoding.inc ---

unsafe fn text_is_raw(r: *mut lv_runtime_t, value: lv_t) -> bool {
    let o = if lv_type(value) == LV_STRING {
        object(r, value)
    } else {
        ptr::null_mut()
    };
    !o.is_null() && (*o).geometry == 1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_byte_count(r: *mut lv_runtime_t, value: lv_t) -> c_uint {
    string_length(r, value)
}

const TEXT_CP1252: [u16; 32] = [
    0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
    0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014, 0x2dc,
    0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
];

#[inline]
const fn text_byte_scalar(c: u32) -> u32 {
    if c >= 128 && c < 160 {
        TEXT_CP1252[(c - 128) as usize] as u32
    } else {
        c
    }
}

#[inline]
fn text_scalar_byte(c: u32) -> Option<u8> {
    if c < 128 || (160..=255).contains(&c) {
        return Some(c as u8);
    }
    for (i, &cp) in TEXT_CP1252.iter().enumerate() {
        if u32::from(cp) == c {
            return Some((128 + i) as u8);
        }
    }
    None
}

unsafe fn text_decode(s: *const u8, n: usize) -> (u32, usize) {
    let c = u32::from(*s);
    let need: usize = if (0xc2..=0xdf).contains(&c) {
        2
    } else if (0xe0..=0xef).contains(&c) {
        3
    } else if (0xf0..=0xf4).contains(&c) {
        4
    } else {
        1
    };
    if need == 1 || need > n {
        return (text_byte_scalar(c), 1);
    }
    let mut cp = c & ((1u32 << (7 - need)) - 1);
    for i in 1..need {
        let bi = *s.add(i);
        if (bi & 0xc0) != 0x80 {
            return (text_byte_scalar(c), 1);
        }
        cp = (cp << 6) | u32::from(bi & 63);
    }
    if (need == 2 && cp < 128)
        || (need == 3 && cp < 2048)
        || (need == 4 && cp < 65536)
        || cp > 0x10ffff
        || (0xd800..=0xdfff).contains(&cp)
    {
        return (text_byte_scalar(c), 1);
    }
    (cp, need)
}

#[derive(Copy, Clone)]
struct TextSlice {
    ptr: *const u8,
    len: usize,
    raw: bool,
}

impl TextSlice {
    #[inline(always)]
    unsafe fn from_value(r: *mut lv_runtime_t, value: lv_t) -> Self {
        Self {
            ptr: lv_cstr(r, value) as *const u8,
            len: string_length(r, value) as usize,
            raw: text_is_raw(r, value),
        }
    }

    #[inline(always)]
    unsafe fn next(&self, at: usize) -> (u32, usize) {
        if self.raw {
            (text_byte_scalar(u32::from(*self.ptr.add(at))), 1)
        } else {
            text_decode(self.ptr.add(at), self.len - at)
        }
    }
}

unsafe fn text_next(r: *mut lv_runtime_t, value: lv_t, at: usize) -> (u32, usize) {
    TextSlice::from_value(r, value).next(at)
}

unsafe fn text_char_count(r: *mut lv_runtime_t, value: lv_t) -> u32 {
    let ts = TextSlice::from_value(r, value);
    if ts.raw {
        return ts.len as u32;
    }
    let mut count = 0u32;
    let mut i = 0usize;
    while i < ts.len {
        let (_, step) = ts.next(i);
        i += step;
        count += 1;
    }
    count
}

#[inline]
fn text_encode(c: u32, out: &mut [u8; 4]) -> usize {
    if c < 128 {
        out[0] = c as u8;
        1
    } else if c < 2048 {
        out[0] = (0xc0 | (c >> 6)) as u8;
        out[1] = (0x80 | (c & 63)) as u8;
        2
    } else if c < 65536 {
        out[0] = (0xe0 | (c >> 12)) as u8;
        out[1] = (0x80 | ((c >> 6) & 63)) as u8;
        out[2] = (0x80 | (c & 63)) as u8;
        3
    } else {
        out[0] = (0xf0 | (c >> 18)) as u8;
        out[1] = (0x80 | ((c >> 12) & 63)) as u8;
        out[2] = (0x80 | ((c >> 6) & 63)) as u8;
        out[3] = (0x80 | (c & 63)) as u8;
        4
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_text_utf8(r: *mut lv_runtime_t, value: lv_t) -> lv_t {
    if !text_is_raw(r, value) {
        return value;
    }
    let n = string_length(r, value) as usize;
    let mut length = 0usize;
    let s = lv_cstr(r, value) as *const u8;
    for i in 0..n {
        let mut bytes = [0u8; 4];
        length += text_encode(text_byte_scalar(u32::from(*s.add(i))), &mut bytes);
    }
    if length >= LV_HEAP_BYTES as usize {
        lv_fail(r, c"decoded text exceeds heap".as_ptr());
        return 0;
    }
    let result = allocate(r, LV_STRING, (length as u32) + 1);
    if (*r).failed {
        return 0;
    }
    let s = lv_cstr(r, value) as *const u8;
    let out = (*r)
        .heap
        .as_mut_ptr()
        .add((*r).objects[lv_id(result) as usize].offset as usize);
    let mut at = 0usize;
    for i in 0..n {
        let mut enc = [0u8; 4];
        let k = text_encode(text_byte_scalar(u32::from(*s.add(i))), &mut enc);
        ptr::copy_nonoverlapping(enc.as_ptr(), out.add(at), k);
        at += k;
    }
    *out.add(at) = 0;
    result
}

unsafe fn text_legacy_bytes(r: *mut lv_runtime_t, value: lv_t) -> lv_t {
    if text_is_raw(r, value) {
        return value;
    }
    let count = text_char_count(r, value);
    let result = allocate(r, LV_STRING, count + 1);
    if (*r).failed {
        return 0;
    }
    let out = (*r)
        .heap
        .as_mut_ptr()
        .add((*r).objects[lv_id(result) as usize].offset as usize);
    let ts = TextSlice::from_value(r, value);
    let mut at = 0usize;
    let mut i = 0usize;
    while at < ts.len {
        let (cp, step) = ts.next(at);
        let Some(b) = text_scalar_byte(cp) else {
            lv_script_fail(
                r,
                c"character cannot be represented in Western Director byte string".as_ptr(),
            );
            return 0;
        };
        *out.add(i) = b;
        i += 1;
        at += step;
    }
    *out.add(count as usize) = 0;
    (*r).objects[lv_id(result) as usize].geometry = 1;
    result
}

#[inline]
const fn text_fold(c: u32) -> u32 {
    if (c >= b'A' as u32 && c <= b'Z' as u32) || (c >= 0xc0 && c <= 0xde && c != 0xd7) {
        c + 32
    } else if c == 0x152 {
        0x153
    } else if c == 0x160 {
        0x161
    } else if c == 0x17d {
        0x17e
    } else if c == 0x178 {
        0xff
    } else {
        c
    }
}

unsafe fn text_compare(r: *mut lv_runtime_t, a: lv_t, b: lv_t) -> i32 {
    let ta = TextSlice::from_value(r, a);
    let tb = TextSlice::from_value(r, b);
    let mut x = 0usize;
    let mut y = 0usize;
    while x < ta.len && y < tb.len {
        let (ca, sx) = ta.next(x);
        let (cb, sy) = tb.next(y);
        let fa = text_fold(ca);
        let fb = text_fold(cb);
        if fa != fb {
            return if fa < fb { -1 } else { 1 };
        }
        x += sx;
        y += sy;
    }
    i32::from(x < ta.len) - i32::from(y < tb.len)
}

unsafe fn text_find(r: *mut lv_runtime_t, haystack: lv_t, needle: lv_t, first_only: bool) -> u32 {
    let th = TextSlice::from_value(r, haystack);
    let tn = TextSlice::from_value(r, needle);
    if tn.len == 0 {
        return 0;
    }
    let mut index = 1u32;
    let mut start = 0usize;
    while start < th.len {
        let mut a = start;
        let mut b = 0usize;
        while a < th.len && b < tn.len {
            let (ca, sa) = th.next(a);
            let (cb, sb) = tn.next(b);
            if text_fold(ca) != text_fold(cb) {
                break;
            }
            a += sa;
            b += sb;
        }
        if b == tn.len {
            return index;
        }
        if first_only {
            break;
        }
        let (_, step) = th.next(start);
        start += step;
        index += 1;
    }
    0
}

// ---------------------------------------------------------------------------
// Numeric conversions & truthiness
// ---------------------------------------------------------------------------

unsafe fn parse_number(s: *const c_char) -> Option<f64> {
    let bytes = c_bytes(s);
    let (parsed, end, range_err) = parse_c_double(bytes)?;
    if range_err {
        return None;
    }
    let mut i = end;
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
        i += 1;
    }
    if i != bytes.len() {
        return None;
    }
    Some(parsed)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_number(r: *mut lv_runtime_t, value: lv_t) -> f64 {
    let ty = lv_type(value);
    if ty == LV_NUMBER {
        return lv_numeric(value);
    }
    if ty == LV_VOID {
        return 0.0;
    }
    if ty == LV_MEMBER || ty == LV_FIELD {
        return f64::from((lv_id(value) as u32) & 65535);
    }
    if ty >= LV_SPRITE {
        return f64::from(lv_id(color_snapshot(r, value)));
    }
    if ty == LV_STRING {
        if let Some(parsed) = parse_number(lv_cstr(r, value)) {
            return parsed;
        }
    }
    if ty == LV_SYMBOL {
        let s = lv_cstr(r, value);
        if equal_text_bytes(s, b"true") {
            return 1.0;
        }
        if equal_text_bytes(s, b"false") {
            return 0.0;
        }
    }
    lv_script_fail(r, c"non-numeric value in arithmetic".as_ptr());
    0.0
}

unsafe fn integral_operand(r: *mut lv_runtime_t, v: lv_t) -> bool {
    if lv_type(v) == LV_STRING {
        let s = lv_cstr(r, v);
        if let Some(parsed) = parse_number(s) {
            let bytes = c_bytes(s);
            return parsed == parsed.trunc()
                && !bytes.iter().any(|&b| b == b'.' || b == b'e' || b == b'E');
        }
        return false;
    }
    if lv_type(v) == LV_NUMBER {
        return !lv_is_float(v);
    }
    lv_id(v) == 0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_integer(r: *mut lv_runtime_t, value: lv_t) -> i32 {
    checked_integer(r, value, false)
}

pub(crate) unsafe fn checked_integer(r: *mut lv_runtime_t, value: lv_t, round: bool) -> i32 {
    let n = lv_number(r, value);
    if !n.is_finite() || n < f64::from(i32::MIN) || n > f64::from(i32::MAX) {
        lv_script_fail(r, c"integer out of range".as_ptr());
        return 0;
    }
    if round { n.round() as i32 } else { n as i32 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_truth(r: *mut lv_runtime_t, value: lv_t) -> bool {
    match lv_type(value) {
        LV_VOID => false,
        LV_NUMBER => lv_numeric(value) != 0.0,
        LV_SYMBOL => !equal_text_bytes(lv_cstr(r, value), b"false"),
        LV_STRING => *lv_cstr(r, value) != 0,
        _ => true,
    }
}

// ---------------------------------------------------------------------------
// Lists, points, rects, indexing, resize
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_byte_list(
    r: *mut lv_runtime_t,
    data: *const c_uchar,
    size: c_uint,
) -> lv_t {
    let value = allocate(r, LV_BYTES, size + 1);
    if (*r).failed {
        return 0;
    }
    let off = (*r).objects[lv_id(value) as usize].offset as usize;
    let bytes = (*r).heap.as_mut_ptr().add(off);
    if size > 0 {
        ptr::copy_nonoverlapping(data, bytes, size as usize);
    }
    *bytes.add(size as usize) = 0;
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_list(
    r: *mut lv_runtime_t,
    count: c_uint,
    items: *const lv_t,
    props: bool,
) -> lv_t {
    let value = allocate(r, if props { LV_PROPLIST } else { LV_LIST }, count);
    if !(*r).failed && count != 0 {
        let off = (*r).objects[lv_id(value) as usize].offset as usize;
        ptr::copy_nonoverlapping(
            items as *const u8,
            (*r).heap.as_mut_ptr().add(off),
            (count as usize) * core::mem::size_of::<lv_t>(),
        );
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_point(r: *mut lv_runtime_t, x: f64, y: f64) -> lv_t {
    let values = [lv_num(x), lv_num(y)];
    let result = lv_list(r, 2, values.as_ptr(), false);
    if !(*r).failed {
        (*r).objects[lv_id(result) as usize].geometry = 2;
    }
    result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_rect(
    r: *mut lv_runtime_t,
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
) -> lv_t {
    let values = [lv_num(left), lv_num(top), lv_num(right), lv_num(bottom)];
    let result = lv_list(r, 4, values.as_ptr(), false);
    if !(*r).failed {
        (*r).objects[lv_id(result) as usize].geometry = 4;
    }
    result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_count(r: *mut lv_runtime_t, value: lv_t) -> c_uint {
    let ty = lv_type(value);
    if ty == LV_GLOBALS_VIEW {
        return (*r).global_count;
    }
    if ty == LV_SYMBOL || ty == LV_STRING {
        return text_char_count(r, value);
    }
    let obj = object(r, value);
    if obj.is_null() {
        return 0;
    }
    let ot = u32::from((*obj).type_);
    if ot == LV_PROPLIST {
        (*obj).count / 2
    } else if ot >= LV_LIST {
        (*obj).count
    } else {
        (*obj).count.saturating_sub(1)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_at(r: *mut lv_runtime_t, value: lv_t, index: c_uint) -> lv_t {
    let obj = object(r, value);
    if !obj.is_null() && u32::from((*obj).type_) == LV_BYTES {
        if index == 0 || index >= (*obj).count {
            lv_script_fail(r, c"list index out of range".as_ptr());
            return 0;
        }
        return lv_num(f64::from((*r).heap[((*obj).offset + index - 1) as usize]));
    }
    if obj.is_null() || u32::from((*obj).type_) < LV_LIST || index == 0 || index > (*obj).count {
        lv_script_fail(r, c"list index out of range".as_ptr());
        return 0;
    }
    let items = (*r).heap.as_ptr().add((*obj).offset as usize) as *const lv_t;
    *items.add((index - 1) as usize)
}

unsafe fn resize(r: *mut lv_runtime_t, obj: *mut lv_object_t, size: u32) -> bool {
    let unit = bytes_per(obj);
    if size <= (*obj).capacity {
        if size > (*obj).count {
            ptr::write_bytes(
                (*r).heap
                    .as_mut_ptr()
                    .add(((*obj).offset + (*obj).count * unit) as usize),
                0,
                ((size - (*obj).count) * unit) as usize,
            );
        }
        (*obj).count = size;
        return true;
    }
    let mut capacity = if size < 16 { 16 } else { size.saturating_mul(2) };
    if capacity > LV_HEAP_BYTES / unit
        || aligned(capacity * unit) > LV_HEAP_BYTES - (*r).heap_used
    {
        capacity = size;
        if capacity > LV_HEAP_BYTES / unit {
            lv_fail(r, c"list growth exceeds heap".as_ptr());
            return false;
        }
        if aligned(capacity * unit) > LV_HEAP_BYTES - (*r).heap_used {
            (*obj).birth = (*r).step_serial;
            emergency_collect(r);
            if aligned(capacity * unit) > LV_HEAP_BYTES - (*r).heap_used {
                let need_bytes = aligned(capacity * unit);
                let hole = emergency_room(r, need_bytes);
                if hole == u32::MAX {
                    lv_fail(r, c"list growth exceeds heap".as_ptr());
                    return false;
                }
                let old_bytes = ((*obj).count * unit) as usize;
                let zero_bytes = ((capacity - (*obj).count) * unit) as usize;
                ptr::copy_nonoverlapping(
                    (*r).heap.as_ptr().add((*obj).offset as usize),
                    (*r).heap.as_mut_ptr().add(hole as usize),
                    old_bytes,
                );
                ptr::write_bytes(
                    (*r).heap.as_mut_ptr().add((hole as usize) + old_bytes),
                    0,
                    zero_bytes,
                );
                let id = obj.offset_from((*r).objects.as_ptr()) as u32;
                allocation_remove(r, id);
                (*obj).offset = hole;
                (*obj).count = size;
                (*obj).capacity = capacity;
                allocation_insert(r, id);
                if hole + need_bytes > (*r).heap_used {
                    (*r).heap_used = hole + need_bytes;
                }
                return true;
            }
        }
    }
    let heap_used = (*r).heap_used;
    let old_bytes = ((*obj).count * unit) as usize;
    let zero_bytes = ((capacity - (*obj).count) * unit) as usize;
    ptr::copy_nonoverlapping(
        (*r).heap.as_ptr().add((*obj).offset as usize),
        (*r).heap.as_mut_ptr().add(heap_used as usize),
        old_bytes,
    );
    ptr::write_bytes(
        (*r).heap.as_mut_ptr().add((heap_used as usize) + old_bytes),
        0,
        zero_bytes,
    );
    (*obj).offset = heap_used;
    let id = obj.offset_from((*r).objects.as_ptr()) as u32;
    allocation_remove(r, id);
    allocation_append(r, id);
    (*obj).count = size;
    (*obj).capacity = capacity;
    (*r).heap_used += aligned(capacity * unit);
    if (*r).heap_used > (*r).heap_high_water {
        (*r).heap_high_water = (*r).heap_used;
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_set_at(
    r: *mut lv_runtime_t,
    value: lv_t,
    index: c_uint,
    item: lv_t,
) -> bool {
    let obj = object(r, value);
    if obj.is_null()
        || u32::from((*obj).type_) < LV_LIST
        || index == 0
        || index > LV_HEAP_BYTES / (core::mem::size_of::<lv_t>() as u32)
    {
        lv_fail(r, c"invalid list assignment".as_ptr());
        return false;
    }
    if index > (*obj).count && !resize(r, obj, index) {
        return false;
    }
    let items = (*r).heap.as_mut_ptr().add((*obj).offset as usize) as *mut lv_t;
    *items.add((index - 1) as usize) = item;
    true
}

// ---------------------------------------------------------------------------
// Garbage collector & reference tracing
// ---------------------------------------------------------------------------

unsafe fn mark(r: *mut lv_runtime_t, value: lv_t, depth: u32) {
    if is_color_handle(value) {
        let slot = color_slot(r, value);
        if !slot.is_null() {
            (*slot).mark = 1;
        }
        return;
    }
    if !is_object(value) {
        return;
    }
    let obj = object(r, value);
    if obj.is_null() || (*obj).mark != 0 {
        return;
    }
    (*obj).mark = 1;
    if depth > 256 {
        lv_fail(r, c"object nesting limit".as_ptr());
        return;
    }
    if u32::from((*obj).type_) >= LV_LIST {
        let count = (*obj).count;
        let offset = (*obj).offset as usize;
        for i in 0..count {
            let item = *((*r).heap.as_ptr().add(offset) as *const lv_t).add(i as usize);
            mark(r, item, depth + 1);
        }
    }
}

unsafe fn referenced(
    r: *mut lv_runtime_t,
    value: lv_t,
    ty: lv_type_t,
    id: i32,
    seen: &mut [u8],
    depth: u32,
) -> bool {
    if lv_type(value) == ty && lv_id(value) == id {
        return true;
    }
    if !is_object(value) {
        return false;
    }
    let o = object(r, value);
    if o.is_null() {
        return true;
    }
    let vid = lv_id(value) as u32;
    let byte = (vid >> 3) as usize;
    let bit = 1u8 << (vid & 7);
    if (seen[byte] & bit) != 0 {
        return false;
    }
    seen[byte] |= bit;
    if depth > 256 {
        lv_fail(r, c"resource reference nesting limit".as_ptr());
        return true;
    }
    if u32::from((*o).type_) < LV_LIST {
        return false;
    }
    let count = (*o).count;
    let offset = (*o).offset as usize;
    for i in 0..count {
        let item = *((*r).heap.as_ptr().add(offset) as *const lv_t).add(i as usize);
        if referenced(r, item, ty, id, seen, depth + 1) {
            return true;
        }
    }
    false
}

unsafe fn collect_referenced_ids(
    r: *mut lv_runtime_t,
    value: lv_t,
    ty: lv_type_t,
    out: &mut std::collections::HashSet<i32>,
    seen: &mut [u8],
    depth: u32,
) -> bool {
    if lv_type(value) == ty {
        out.insert(lv_id(value));
        return false;
    }
    if !is_object(value) {
        return false;
    }
    let o = object(r, value);
    if o.is_null() {
        return true;
    }
    let vid = lv_id(value) as u32;
    let byte = (vid >> 3) as usize;
    let bit = 1u8 << (vid & 7);
    if (seen[byte] & bit) != 0 {
        return false;
    }
    seen[byte] |= bit;
    if depth > 256 {
        lv_fail(r, c"resource reference nesting limit".as_ptr());
        return true;
    }
    if u32::from((*o).type_) < LV_LIST {
        return false;
    }
    let count = (*o).count;
    let offset = (*o).offset as usize;
    for i in 0..count {
        let item = *((*r).heap.as_ptr().add(offset) as *const lv_t).add(i as usize);
        if collect_referenced_ids(r, item, ty, out, seen, depth + 1) {
            return true;
        }
    }
    false
}

/// Single-pass traversal collecting every live handle id of `ty` reachable from
/// roots, globals, scripts, and active frames. Returns `false` if traversal hit
/// a malformed/over-deep object (caller should conservatively retain all entries).
pub(crate) unsafe fn lv_collect_referenced_ids(
    r: *mut lv_runtime_t,
    ty: lv_type_t,
    out: &mut std::collections::HashSet<i32>,
) -> bool {
    let mut seen = [0u8; (LV_OBJECTS as usize + 7) / 8];
    let mut span = (*r).external_roots;
    while !span.is_null() {
        for i in 0..(*span).count {
            if collect_referenced_ids(r, *(*span).values.add(i as usize), ty, out, &mut seen, 0) {
                return false;
            }
        }
        span = (*span).next;
    }
    for i in 0..(*r).global_count as usize {
        if collect_referenced_ids(r, (*r).globals[i], ty, out, &mut seen, 0) {
            return false;
        }
    }
    for i in 0..LV_ROOTS as usize {
        if collect_referenced_ids(r, (*r).roots[i], ty, out, &mut seen, 0) {
            return false;
        }
    }
    for i in 0..(*r).script_count as usize {
        if collect_referenced_ids(r, (*r).script_objects[i], ty, out, &mut seen, 0) {
            return false;
        }
    }
    if collect_referenced_ids(r, (*r).result, ty, out, &mut seen, 0)
        || collect_referenced_ids(r, (*r).the_result, ty, out, &mut seen, 0)
    {
        return false;
    }
    for i in 0..(*r).depth as usize {
        let f = &(*r).frames[i];
        if collect_referenced_ids(r, f.self_, ty, out, &mut seen, 0) {
            return false;
        }
        let local_slots = f.temps.offset_from(f.locals) as usize;
        for j in 0..local_slots {
            if collect_referenced_ids(r, *f.locals.add(j), ty, out, &mut seen, 0) {
                return false;
            }
        }
        for j in 0..f.temp_count as usize {
            if collect_referenced_ids(r, *f.temps.add(j), ty, out, &mut seen, 0) {
                return false;
            }
        }
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_has_reference(r: *mut lv_runtime_t, ty: lv_type_t, id: i32) -> bool {
    let mut seen = [0u8; (LV_OBJECTS as usize + 7) / 8];
    let mut span = (*r).external_roots;
    while !span.is_null() {
        for i in 0..(*span).count {
            if referenced(r, *(*span).values.add(i as usize), ty, id, &mut seen, 0) {
                return true;
            }
        }
        span = (*span).next;
    }
    for i in 0..(*r).global_count as usize {
        if referenced(r, (*r).globals[i], ty, id, &mut seen, 0) {
            return true;
        }
    }
    for i in 0..LV_ROOTS as usize {
        if referenced(r, (*r).roots[i], ty, id, &mut seen, 0) {
            return true;
        }
    }
    for i in 0..(*r).script_count as usize {
        if referenced(r, (*r).script_objects[i], ty, id, &mut seen, 0) {
            return true;
        }
    }
    if referenced(r, (*r).result, ty, id, &mut seen, 0)
        || referenced(r, (*r).the_result, ty, id, &mut seen, 0)
    {
        return true;
    }
    for i in 0..(*r).depth as usize {
        let f = &(*r).frames[i];
        if referenced(r, f.self_, ty, id, &mut seen, 0) {
            return true;
        }
        let local_slots = f.temps.offset_from(f.locals) as usize;
        for j in 0..local_slots {
            if referenced(r, *f.locals.add(j), ty, id, &mut seen, 0) {
                return true;
            }
        }
        for j in 0..f.temp_count as usize {
            if referenced(r, *f.temps.add(j), ty, id, &mut seen, 0) {
                return true;
            }
        }
    }
    false
}

unsafe fn mark_roots(r: *mut lv_runtime_t) {
    let mut span = (*r).external_roots;
    while !span.is_null() {
        for i in 0..(*span).count {
            mark(r, *(*span).values.add(i as usize), 0);
        }
        span = (*span).next;
    }
    for i in 0..(*r).global_count as usize {
        mark(r, (*r).globals[i], 0);
    }
    for i in 0..LV_ROOTS as usize {
        mark(r, (*r).roots[i], 0);
    }
    for i in 0..(*r).script_count as usize {
        mark(r, (*r).script_objects[i], 0);
    }
    mark(r, (*r).result, 0);
    mark(r, (*r).the_result, 0);
    for i in 0..(*r).depth as usize {
        mark(r, (*r).frames[i].self_, 0);
    }
    for i in 0..(*r).depth as usize {
        let f = &(*r).frames[i];
        let local_slots = f.temps.offset_from(f.locals) as usize;
        for j in 0..local_slots {
            mark(r, *f.locals.add(j), 0);
        }
    }
    for i in 0..(*r).depth as usize {
        let f = &(*r).frames[i];
        for j in 0..f.temp_count as usize {
            mark(r, *f.temps.add(j), 0);
        }
    }
}

unsafe fn emergency_collect(r: *mut lv_runtime_t) -> bool {
    let collect_started = match (*r).clock_us {
        Some(f) => f(),
        None => 0,
    };
    (*r).emergency_passes = (*r).emergency_passes.wrapping_add(1);
    for i in 0..(*r).object_limit as usize {
        (*r).objects[i].mark = 0;
    }
    mark_roots(r);
    let mut freed = false;
    let mut end = 0u32;
    let mut i = u32::from((*r).allocation_first);
    while i < LV_OBJECTS {
        let obj = (*r).objects.as_mut_ptr().add(i as usize);
        let following = u32::from((*obj).next);
        if (*obj).mark == 0 && (*obj).birth.wrapping_sub((*r).step_serial) >= 0x8000_0000 {
            allocation_remove(r, i);
            (*obj).type_ = 0;
            (*r).object_count -= 1;
            if (*r).object_hint > i {
                (*r).object_hint = i;
            }
            freed = true;
        } else {
            end = (*obj).offset + aligned((*obj).capacity * bytes_per(obj));
        }
        i = following;
    }
    (*r).heap_used = end;
    if let Some(f) = (*r).clock_us {
        (*r).collect_us = (*r).collect_us.wrapping_add(f().wrapping_sub(collect_started));
    }
    freed
}

unsafe fn emergency_room(r: *mut lv_runtime_t, bytes: u32) -> u32 {
    let mut previous_end = 0u32;
    let mut i = u32::from((*r).allocation_first);
    while i < LV_OBJECTS {
        let obj = (*r).objects.as_ptr().add(i as usize);
        if (*obj).offset.wrapping_sub(previous_end) >= bytes {
            return previous_end;
        }
        previous_end = (*obj).offset + aligned((*obj).capacity * bytes_per(obj));
        i = u32::from((*obj).next);
    }
    u32::MAX
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_collect(r: *mut lv_runtime_t) {
    if (*r).atomic_depth != 0 {
        return;
    }
    let collect_started = match (*r).clock_us {
        Some(f) => f(),
        None => 0,
    };
    (*r).collect_passes = (*r).collect_passes.wrapping_add(1);
    for i in 0..(*r).object_limit as usize {
        (*r).objects[i].mark = 0;
    }
    mark_roots(r);
    let mut live_limit = 0u32;
    let mut free_hint = (*r).object_hint;
    let mut next = 0u32;
    let mut i = u32::from((*r).allocation_first);
    while i < LV_OBJECTS {
        let obj = (*r).objects.as_mut_ptr().add(i as usize);
        let following = u32::from((*obj).next);
        if (*obj).mark == 0 {
            allocation_remove(r, i);
            (*obj).type_ = 0;
            (*r).object_count -= 1;
            if free_hint > i {
                free_hint = i;
            }
        } else {
            if live_limit <= i {
                live_limit = i + 1;
            }
            let bytes = (*obj).count * bytes_per(obj);
            if bytes != 0 && next != (*obj).offset {
                ptr::copy(
                    (*r).heap.as_ptr().add((*obj).offset as usize),
                    (*r).heap.as_mut_ptr().add(next as usize),
                    bytes as usize,
                );
            }
            (*obj).offset = next;
            (*obj).capacity = (*obj).count;
            next += aligned(bytes);
        }
        i = following;
    }
    (*r).heap_used = next;
    (*r).object_hint = free_hint;
    (*r).object_limit = live_limit;
    (*r).allocations_since_gc = 0;
    if let Some(f) = (*r).clock_us {
        (*r).collect_us = (*r).collect_us.wrapping_add(f().wrapping_sub(collect_started));
    }
}

// ---------------------------------------------------------------------------
// Equality, duplication, formatting
// ---------------------------------------------------------------------------

unsafe fn same_depth(r: *mut lv_runtime_t, a: lv_t, b: lv_t, depth: u32) -> bool {
    let ta = lv_type(a);
    let tb = lv_type(b);
    if (ta == LV_NUMBER && tb == LV_STRING) || (tb == LV_NUMBER && ta == LV_STRING) {
        let number = if ta == LV_NUMBER { a } else { b };
        let text = c_bytes(lv_cstr(r, if ta == LV_STRING { a } else { b }));
        if text.is_empty() {
            return (*r).profile.version != 600 && lv_numeric(number) == 0.0;
        }
        if let Some((parsed, end, _)) = parse_c_double(text) {
            return end == text.len() && parsed.is_finite() && lv_numeric(number) == parsed;
        }
        return false;
    }
    if (ta == LV_NUMBER || ta == LV_VOID) && (tb == LV_NUMBER || tb == LV_VOID) {
        return lv_number(r, a) == lv_number(r, b);
    }
    if dg_p_d10(&(*r).profile)
        && ((ta == LV_VOID && tb == LV_STRING) || (tb == LV_VOID && ta == LV_STRING))
    {
        return *lv_cstr(r, if ta == LV_STRING { a } else { b }) == 0;
    }
    if ta != tb {
        return false;
    }
    if ta == LV_STRING || ta == LV_SYMBOL {
        if lv_id(a) == lv_id(b) {
            return true;
        }
        return text_compare(r, a, b) == 0;
    }
    if (LV_LIST..=LV_PROPLIST).contains(&ta) && lv_id(a) != lv_id(b) {
        if depth >= 64 {
            lv_fail(r, c"cyclic/deep list comparison".as_ptr());
            return false;
        }
        let ao = object(r, a);
        let bo = object(r, b);
        if ao.is_null() || bo.is_null() || (*ao).count != (*bo).count {
            return false;
        }
        let count = (*ao).count;
        for i in 1..=count {
            let va = lv_at(r, a, i);
            let vb = lv_at(r, b, i);
            if !same_depth(r, va, vb, depth + 1) {
                return false;
            }
        }
        return true;
    }
    if ta == LV_COLOR {
        let a = color_snapshot(r, a);
        let b = color_snapshot(r, b);
        match (lv_color_index(a), lv_color_index(b)) {
            (Some(a), Some(b)) => return a == b,
            (None, None) => return lv_id(a) == lv_id(b),
            _ => return false,
        }
    }
    lv_id(a) == lv_id(b)
}

unsafe fn same(r: *mut lv_runtime_t, a: lv_t, b: lv_t) -> bool {
    same_depth(r, a, b, 0)
}

unsafe fn duplicate(
    r: *mut lv_runtime_t,
    value: lv_t,
    copies: *mut u16,
    depth: u32,
) -> lv_t {
    let ty = lv_type(value);
    if ty != LV_LIST && ty != LV_PROPLIST {
        return value;
    }
    let o = object(r, value);
    if o.is_null() || depth > 128 {
        lv_fail(r, c"duplicate nesting limit".as_ptr());
        return 0;
    }
    let vid = lv_id(value) as usize;
    let existing = *copies.add(vid);
    if existing != 0 {
        return lv_make(ty, i32::from(existing) - 1);
    }
    let count = (*o).count;
    let geometry = (*o).geometry;
    let sorted = (*o).sorted;
    let script = (*o).script;
    let copy = allocate(r, ty, count);
    if (*r).failed {
        return 0;
    }
    *copies.add(vid) = (lv_id(copy) + 1) as u16;
    let cid = lv_id(copy) as usize;
    (*r).objects[cid].geometry = geometry;
    (*r).objects[cid].sorted = sorted;
    (*r).objects[cid].script = script;
    for i in 1..=count {
        if (*r).failed {
            break;
        }
        let item = duplicate(r, lv_at(r, value, i), copies, depth + 1);
        lv_set_at(r, copy, i, item);
    }
    copy
}

unsafe fn format_value(
    r: *mut lv_runtime_t,
    v: lv_t,
    mut out: *mut c_char,
    mut capacity: usize,
    depth: u32,
) -> bool {
    if capacity == 0 || depth > 64 {
        return false;
    }
    let ty = lv_type(v);
    if ty == LV_VOID && depth > 0 && dg_p_d8(&(*r).profile) {
        let mut w = CBufWriter::new(c_char_buf_as_u8_mut(out, capacity));
        let _ = write!(w, "<Void>");
        return w.finish().1;
    }
    if let Some(fmt_fn) = (*r).services.format {
        if ty == LV_MEMBER || ty == LV_FIELD || ty == LV_CASTLIB {
            return fmt_fn(r, v, out, capacity);
        }
    }
    if ty == LV_STRING || ty == LV_SYMBOL {
        let s = lv_cstr(r, v);
        let n = c_strlen(s);
        if n >= capacity {
            return false;
        }
        ptr::copy_nonoverlapping(s as *const u8, out as *mut u8, n + 1);
        return true;
    }
    if ty == LV_LIST || ty == LV_PROPLIST || ty == LV_BYTES {
        if capacity < 3 {
            return false;
        }
        let obj = object(r, v);
        if obj.is_null() {
            return false;
        }
        // D8.5 string() retains geometry types, including inside lists.
        let opener: &[u8] = match ((*r).profile.version, ty, (*obj).geometry) {
            (850, LV_LIST, 2) => b"point(",
            (850, LV_LIST, 4) => b"rect(",
            _ => b"[",
        };
        if capacity < opener.len() + 2 {
            return false;
        }
        ptr::copy_nonoverlapping(opener.as_ptr(), out.cast::<u8>(), opener.len());
        out = out.add(opener.len());
        capacity -= opener.len();
        let count = if ty == LV_BYTES {
            lv_count(r, v)
        } else {
            (*obj).count
        };
        if count == 0 && ty == LV_PROPLIST {
            *out = b':' as c_char;
            out = out.add(1);
            capacity -= 1;
        }
        for i in 1..=count {
            if i > 1 {
                if capacity < 4 {
                    return false;
                }
                *out = if ty == LV_PROPLIST && (i & 1) == 0 {
                    b':' as c_char
                } else {
                    b',' as c_char
                };
                *out.add(1) = b' ' as c_char;
                out = out.add(2);
                capacity -= 2;
            }
            let item = lv_at(r, v, i);
            let quoted = lv_type(item) == LV_STRING;
            if quoted || lv_type(item) == LV_SYMBOL {
                if capacity < 3 {
                    return false;
                }
                *out = if quoted { b'"' as c_char } else { b'#' as c_char };
                out = out.add(1);
                capacity -= 1;
            }
            if !format_value(r, item, out, capacity, depth + 1) {
                return false;
            }
            let length = c_strlen(out);
            out = out.add(length);
            capacity -= length;
            if quoted {
                if capacity < 3 {
                    return false;
                }
                *out = b'"' as c_char;
                out = out.add(1);
                capacity -= 1;
            }
        }
        if capacity < 2 {
            return false;
        }
        *out = if opener.len() == 1 { b']' } else { b')' } as c_char;
        *out.add(1) = 0;
        return true;
    }
    if ty == LV_INSTANCE {
        let obj = object(r, v);
        let birth = if !obj.is_null() { (*obj).birth } else { 0 };
        let mut w = CBufWriter::new(c_char_buf_as_u8_mut(out, capacity));
        let _ = write!(w, "<instance {birth}>");
        return w.finish().1;
    }
    if ty == LV_COLOR && let Some(index) = lv_color_index(color_snapshot(r, v)) {
        let mut w = CBufWriter::new(c_char_buf_as_u8_mut(out, capacity));
        let _ = write!(w, "paletteIndex( {index} )");
        return w.finish().1;
    }
    let num = lv_number(r, v);
    let mut w = CBufWriter::new(c_char_buf_as_u8_mut(out, capacity));
    format_g15(num, &mut w);
    w.finish().1
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_format(
    r: *mut lv_runtime_t,
    value: lv_t,
    out: *mut c_char,
    capacity: usize,
) -> bool {
    format_value(r, value, out, capacity, 0)
}

unsafe fn string_value(r: *mut lv_runtime_t, value: lv_t) -> lv_t {
    if lv_type(value) == LV_STRING {
        return value;
    }
    let cap = (*r).text_scratch.len();
    if !lv_format(r, value, (*r).text_scratch.as_mut_ptr(), cap) {
        lv_fail(r, c"serialized value exceeds budget".as_ptr());
        return 0;
    }
    lv_text(r, (*r).text_scratch.as_ptr(), false)
}

// ---------------------------------------------------------------------------
// Binary & unary operators
// ---------------------------------------------------------------------------

const BINARY_NAMES: [&core::ffi::CStr; LB_BIN_COUNT as usize] = [
    c"=",
    c"<>",
    c"and",
    c"or",
    c"&",
    c"&&",
    c"contains",
    c"starts",
    c"<",
    c">",
    c"<=",
    c">=",
    c"within",
    c"intersects",
    c"+",
    c"-",
    c"*",
    c"/",
    c"mod",
    c"^",
];

#[inline]
unsafe fn numeric_binary(
    r: *mut lv_runtime_t,
    op: u32,
    x: f64,
    y: f64,
    integral: bool,
) -> lv_t {
    let mut result = 0.0f64;
    match op {
        LB_BIN_ADD => result = x + y,
        LB_BIN_SUB => result = x - y,
        LB_BIN_MUL => result = x * y,
        LB_BIN_DIV => {
            if y == 0.0 {
                lv_script_fail(r, c"division by zero".as_ptr());
            } else {
                result = if integral { (x / y).trunc() } else { x / y };
            }
        }
        LB_BIN_MOD => {
            if y == 0.0 {
                lv_script_fail(r, c"modulo by zero".as_ptr());
            } else {
                result = x % y;
            }
        }
        LB_BIN_POW => result = x.powf(y),
        LB_BIN_LT => result = f64::from(u8::from(x < y)),
        LB_BIN_GT => result = f64::from(u8::from(x > y)),
        LB_BIN_LE => result = f64::from(u8::from(x <= y)),
        LB_BIN_GE => result = f64::from(u8::from(x >= y)),
        _ => lv_fail(r, c"unsupported binary operator".as_ptr()),
    }
    if !result.is_finite() {
        lv_fail(r, c"non-finite arithmetic".as_ptr());
    }
    if integral {
        lv_num(result)
    } else {
        lv_float(result)
    }
}

unsafe fn list_order_d85(r: *mut lv_runtime_t, a: lv_t, b: lv_t, depth: u32) -> i32 {
    if depth >= 64 {
        lv_script_fail(r, c"recursive list comparison".as_ptr());
        return 0;
    }
    let a_list = lv_type(a) == LV_LIST || lv_type(a) == LV_PROPLIST;
    let b_list = lv_type(b) == LV_LIST || lv_type(b) == LV_PROPLIST;
    if !a_list && !b_list {
        let lt = binary_op(r, LB_BIN_LT, a, b);
        if lv_truth(r, lt) {
            return -1;
        }
        if !(*r).failed {
            let gt = binary_op(r, LB_BIN_GT, a, b);
            if lv_truth(r, gt) {
                return 1;
            }
        }
        return 0;
    }
    let na = if a_list { lv_count(r, a) } else { 0 };
    let nb = if b_list { lv_count(r, b) } else { 0 };
    let count = if a_list && b_list {
        na.min(nb)
    } else if a_list {
        na
    } else {
        nb
    };
    for i in 1..=count {
        if (*r).failed {
            break;
        }
        let left = if !a_list {
            a
        } else {
            lv_at(r, a, if lv_type(a) == LV_PROPLIST { i * 2 } else { i })
        };
        let right = if !b_list {
            b
        } else {
            lv_at(r, b, if lv_type(b) == LV_PROPLIST { i * 2 } else { i })
        };
        let order = list_order_d85(r, left, right, depth + 1);
        if order != 0 || (*r).failed {
            return order;
        }
    }
    if a_list && b_list {
        i32::from(na > nb) - i32::from(na < nb)
    } else {
        0
    }
}

unsafe fn binary_op(r: *mut lv_runtime_t, op: u32, mut a: lv_t, mut b: lv_t) -> lv_t {
    if op == LB_BIN_EQ {
        return lv_num(f64::from(u8::from(same(r, a, b))));
    }
    if op == LB_BIN_NE {
        return lv_num(f64::from(u8::from(!same(r, a, b))));
    }
    if op == LB_BIN_AND {
        return lv_num(f64::from(u8::from(lv_truth(r, a) && lv_truth(r, b))));
    }
    if op == LB_BIN_OR {
        return lv_num(f64::from(u8::from(lv_truth(r, a) || lv_truth(r, b))));
    }
    if op == LB_BIN_CONCAT || op == LB_BIN_CONCAT_SPACE {
        if (lv_type(a) == LV_STRING || lv_type(a) == LV_SYMBOL)
            && (lv_type(b) == LV_STRING || lv_type(b) == LV_SYMBOL)
        {
            let raw = text_is_raw(r, a) || text_is_raw(r, b);
            if raw {
                a = text_legacy_bytes(r, a);
                b = text_legacy_bytes(r, b);
            }
            let left = string_length(r, a);
            let right = string_length(r, b);
            let space = u32::from(op == LB_BIN_CONCAT_SPACE);
            let value = allocate(r, LV_STRING, left + right + space + 1);
            if !(*r).failed {
                let off = (*r).objects[lv_id(value) as usize].offset as usize;
                let p = (*r).heap.as_mut_ptr().add(off);
                if left > 0 {
                    ptr::copy_nonoverlapping(lv_cstr(r, a) as *const u8, p, left as usize);
                }
                if space != 0 {
                    *p.add(left as usize) = b' ';
                }
                if right > 0 {
                    ptr::copy_nonoverlapping(
                        lv_cstr(r, b) as *const u8,
                        p.add((left + space) as usize),
                        right as usize,
                    );
                }
                *p.add((left + right + space) as usize) = 0;
                (*r).objects[lv_id(value) as usize].geometry = u8::from(raw);
            }
            return value;
        }
        let joined = (*r).text_scratch.as_mut_ptr();
        let capacity = (*r).text_scratch.len();
        if !format_value(r, a, joined, capacity, 0) {
            lv_fail(r, c"concatenation exceeds budget".as_ptr());
            return 0;
        }
        let mut n = c_strlen(joined);
        if op == LB_BIN_CONCAT_SPACE {
            if n + 1 >= capacity {
                lv_fail(r, c"concatenation overflow".as_ptr());
                return 0;
            }
            *joined.add(n) = b' ' as c_char;
            n += 1;
        }
        if !format_value(r, b, joined.add(n), capacity - n, 0) {
            lv_fail(r, c"concatenation overflow".as_ptr());
            return 0;
        }
        return lv_text(r, joined, false);
    }
    if op == LB_BIN_CONTAINS || op == LB_BIN_STARTS {
        let mut left_text = [0 as c_char; 48];
        let mut right_text = [0 as c_char; 48];
        let left = if lv_type(a) == LV_NUMBER
            && format_value(r, a, left_text.as_mut_ptr(), left_text.len(), 0)
        {
            left_text.as_ptr()
        } else {
            lv_cstr(r, a)
        };
        let right = if lv_type(b) == LV_NUMBER
            && format_value(r, b, right_text.as_mut_ptr(), right_text.len(), 0)
        {
            right_text.as_ptr()
        } else {
            lv_cstr(r, b)
        };
        let left_value = if lv_type(a) == LV_NUMBER {
            lv_text(r, left, false)
        } else {
            a
        };
        let right_value = if lv_type(b) == LV_NUMBER {
            lv_text(r, right, false)
        } else {
            b
        };
        let hit = string_length(r, right_value) == 0
            || text_find(r, left_value, right_value, op == LB_BIN_STARTS) != 0;
        return lv_num(f64::from(u8::from(hit)));
    }
    if matches!(op, LB_BIN_LT | LB_BIN_GT | LB_BIN_LE | LB_BIN_GE) {
        let ta = lv_type(a);
        let tb = lv_type(b);
        let mut order = None;
        if matches!(ta, LV_STRING | LV_SYMBOL) && matches!(tb, LV_STRING | LV_SYMBOL) {
            order = Some(text_compare(r, a, b));
        } else if (*r).profile.version == 600 || dg_p_d85(&(*r).profile) {
            let mixed = match (ta, tb) {
                (LV_STRING, LV_NUMBER) => Some((a, b, true)),
                (LV_NUMBER, LV_STRING) => Some((b, a, false)),
                _ => None,
            };
            if let Some((text, number, text_first)) = mixed {
                let spelling = lv_cstr(r, text);
                let numeric = if (*r).profile.version == 600 {
                    let bytes = c_bytes(spelling);
                    parse_c_double(bytes).is_some_and(|(_, end, range_error)| {
                        end == bytes.len() && !range_error
                    })
                } else {
                    parse_number(spelling).is_some()
                };
                if !numeric {
                    let mut number_text = [0 as c_char; 64];
                    if format_value(r, number, number_text.as_mut_ptr(), number_text.len(), 0) {
                        let formatted = lv_text(r, number_text.as_ptr(), false);
                        let text_order = text_compare(r, text, formatted);
                        order = Some(if text_first { text_order } else { -text_order });
                    }
                }
            }
        }
        if let Some(order) = order {
            let result = match op {
                LB_BIN_LT => order < 0,
                LB_BIN_GT => order > 0,
                LB_BIN_LE => order <= 0,
                _ => order >= 0,
            };
            return lv_num(f64::from(u8::from(result)));
        }
    }
    let a_container = lv_type(a) == LV_LIST || lv_type(a) == LV_PROPLIST;
    let b_container = lv_type(b) == LV_LIST || lv_type(b) == LV_PROPLIST;
    if (a_container || b_container)
        && matches!(op, LB_BIN_LT | LB_BIN_GT | LB_BIN_LE | LB_BIN_GE)
    {
        if dg_p_d85(&(*r).profile) || (*r).profile.version >= 850 {
            let order = list_order_d85(r, a, b, 0);
            let res = match op {
                LB_BIN_LT => order < 0,
                LB_BIN_GT => order > 0,
                LB_BIN_LE => order <= 0,
                _ => order >= 0,
            };
            return lv_num(f64::from(u8::from(res)));
        }
        if !dg_p_d5(&(*r).profile) && (!a_container || !b_container) {
            return lv_num(0.0);
        }
        let na = if a_container { lv_count(r, a) } else { 0 };
        let nb = if b_container { lv_count(r, b) } else { 0 };
        let count = if a_container && b_container {
            na.min(nb)
        } else {
            na.max(nb)
        };
        for i in 1..=count {
            if (*r).failed {
                break;
            }
            let left = if lv_type(a) == LV_PROPLIST {
                lv_at(r, a, i * 2)
            } else if a_container {
                lv_at(r, a, i)
            } else {
                a
            };
            let right = if lv_type(b) == LV_PROPLIST {
                lv_at(r, b, i * 2)
            } else if b_container {
                lv_at(r, b, i)
            } else {
                b
            };
            let cmp = binary_op(r, op, left, right);
            if !lv_truth(r, cmp) {
                return lv_num(0.0);
            }
        }
        return lv_num(1.0);
    }
    if op == LB_BIN_WITHIN || op == LB_BIN_INTERSECTS {
        let args = [a, b];
        let mut result: lv_t = 0;
        let mut yld = false;
        let handled = match (*r).services.call {
            Some(call_fn) => call_fn(
                r,
                BINARY_NAMES[op as usize].as_ptr(),
                2,
                args.as_ptr(),
                &mut result,
                &mut yld,
            ),
            None => false,
        };
        if !handled {
            lv_fail(r, c"missing collision service".as_ptr());
        }
        return result;
    }
    if (a_container || b_container)
        && matches!(
            op,
            LB_BIN_ADD | LB_BIN_SUB | LB_BIN_MUL | LB_BIN_DIV | LB_BIN_MOD | LB_BIN_POW
        )
    {
        let na = if a_container { lv_count(r, a) } else { u32::MAX };
        let nb = if b_container { lv_count(r, b) } else { u32::MAX };
        let count = na.min(nb);
        let props = lv_type(a) == LV_PROPLIST;
        let mapped = allocate(
            r,
            if props { LV_PROPLIST } else { LV_LIST },
            if props { count * 2 } else { count },
        );
        if (*r).failed {
            return 0;
        }
        if !props {
            let shape = if lv_type(a) == LV_LIST {
                object(r, a)
            } else if lv_type(b) == LV_LIST {
                object(r, b)
            } else {
                ptr::null_mut()
            };
            if !shape.is_null() && u32::from((*shape).geometry) == count {
                (*r).objects[lv_id(mapped) as usize].geometry = (*shape).geometry;
            }
        }
        for i in 1..=count {
            if (*r).failed {
                break;
            }
            let left = if lv_type(a) == LV_PROPLIST {
                lv_at(r, a, i * 2)
            } else if lv_type(a) == LV_LIST {
                lv_at(r, a, i)
            } else {
                a
            };
            let right = if lv_type(b) == LV_PROPLIST {
                lv_at(r, b, i * 2)
            } else if lv_type(b) == LV_LIST {
                lv_at(r, b, i)
            } else {
                b
            };
            if props && !(*r).failed {
                let k = lv_at(r, a, i * 2 - 1);
                lv_set_at(r, mapped, i * 2 - 1, k);
            }
            let v = binary_guarded(r, op, left, right);
            lv_set_at(r, mapped, if props { i * 2 } else { i }, v);
        }
        return mapped;
    }
    let x = lv_number(r, a);
    let y = lv_number(r, b);
    let integral = integral_operand(r, a) && integral_operand(r, b);
    numeric_binary(r, op, x, y, integral)
}

unsafe fn binary_guarded(r: *mut lv_runtime_t, op: u32, a: lv_t, b: lv_t) -> lv_t {
    if (*r).arithmetic_depth >= 64 {
        lv_script_fail(r, c"recursive list arithmetic".as_ptr());
        return 0;
    }
    (*r).arithmetic_depth += 1;
    let result = binary_op(r, op, a, b);
    (*r).arithmetic_depth -= 1;
    result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_binary(
    r: *mut lv_runtime_t,
    op: *const c_char,
    a: lv_t,
    b: lv_t,
) -> lv_t {
    let op_bytes = c_bytes(op);
    for (id, name) in BINARY_NAMES.iter().enumerate() {
        if op_bytes == name.to_bytes() {
            return binary_guarded(r, id as u32, a, b);
        }
    }
    lv_fail(r, c"unsupported binary operator".as_ptr());
    0
}

unsafe fn unary_op(r: *mut lv_runtime_t, op: u32, value: lv_t) -> lv_t {
    if op == LB_UN_NOT {
        return lv_num(f64::from(u8::from(!lv_truth(r, value))));
    }
    if op == LB_UN_NEG && lv_type(value) == LV_LIST {
        let shape = object(r, value);
        if !shape.is_null() && ((*shape).geometry == 2 || (*shape).geometry == 4) {
            return binary_guarded(r, LB_BIN_SUB, lv_num(0.0), value);
        }
    }
    let n = lv_number(r, value);
    lv_num(if op == LB_UN_NEG { -n } else { n })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_unary(r: *mut lv_runtime_t, op: *const c_char, value: lv_t) -> lv_t {
    let id = if cstr_eq_exact(op, b"not") {
        LB_UN_NOT
    } else if cstr_eq_exact(op, b"-") {
        LB_UN_NEG
    } else {
        LB_UN_COUNT
    };
    unary_op(r, id, value)
}

// ---------------------------------------------------------------------------
// Globals, properties, instances, scripts
// ---------------------------------------------------------------------------

unsafe fn index_globals(r: *mut lv_runtime_t) {
    (*r).global_slots = [0u16; LV_GLOBAL_SLOTS];
    let limit = ((*r).global_count as usize).min(LV_GLOBAL_SLOTS / 2);
    for i in 0..limit {
        let mut probe = (lv_text_hash(*(*r).global_names.add(i)) as usize) & (LV_GLOBAL_SLOTS - 1);
        while (*r).global_slots[probe] != 0 {
            probe = (probe + 1) & (LV_GLOBAL_SLOTS - 1);
        }
        (*r).global_slots[probe] = (i + 1) as u16;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_global_id(r: *mut lv_runtime_t, name: *const c_char) -> c_int {
    if ((*r).global_count as usize) > LV_GLOBAL_SLOTS / 2 {
        for i in 0..(*r).global_count as usize {
            if equal_text(name, *(*r).global_names.add(i)) {
                return i as c_int;
            }
        }
        return -1;
    }
    let mut probe = (lv_text_hash(name) as usize) & (LV_GLOBAL_SLOTS - 1);
    loop {
        let slot = usize::from((*r).global_slots[probe]);
        if slot == 0 {
            return -1;
        }
        if equal_text(name, *(*r).global_names.add(slot - 1)) {
            return (slot - 1) as c_int;
        }
        probe = (probe + 1) & (LV_GLOBAL_SLOTS - 1);
    }
}

unsafe fn property_key(r: *mut lv_runtime_t, a: lv_t, b: lv_t) -> bool {
    let ta = lv_type(a);
    let tb = lv_type(b);
    if ta == LV_SYMBOL && tb == LV_SYMBOL {
        return lv_id(a) == lv_id(b);
    }
    if (ta == LV_STRING || ta == LV_SYMBOL) && (tb == LV_STRING || tb == LV_SYMBOL) {
        if ta == tb && lv_id(a) == lv_id(b) {
            return true;
        }
        return text_compare(r, a, b) == 0;
    }
    if (ta == LV_SYMBOL && tb == LV_NUMBER) || (ta == LV_NUMBER && tb == LV_SYMBOL) {
        let number = if ta == LV_NUMBER { a } else { b };
        let text = c_bytes(lv_cstr(r, if ta == LV_SYMBOL { a } else { b }));
        if text.is_empty() {
            return false;
        }
        if let Some((parsed, end, _)) = parse_c_double(text) {
            return end == text.len() && parsed.is_finite() && lv_numeric(number) == parsed;
        }
        return false;
    }
    same(r, a, b)
}

unsafe fn prop_index(r: *mut lv_runtime_t, owner: lv_t, key: lv_t) -> u32 {
    let o = object(r, owner);
    if o.is_null() {
        return 0;
    }
    let count = (*o).count;
    let mut i = 1u32;
    while i < count {
        if property_key(r, lv_at(r, owner, i), key) {
            return i + 1;
        }
        i += 2;
    }
    0
}

unsafe fn named_property_index(r: *mut lv_runtime_t, owner: lv_t, name: *const c_char) -> u32 {
    let o = object(r, owner);
    if o.is_null() {
        return 0;
    }
    let id = lv_symbol_id(r, name);
    if id == LV_NO_SYMBOL {
        return 0;
    }
    let key = lv_make(LV_SYMBOL, id as i32);
    let count = (*o).count;
    let items = (*r).heap.as_ptr().add((*o).offset as usize) as *const lv_t;
    let mut i = 0u32;
    while i + 1 < count {
        let cur = *items.add(i as usize);
        if cur == key {
            return i + 2;
        }
        if lv_type(cur) == LV_STRING {
            let k = object(r, cur);
            if !k.is_null()
                && equal_text(
                    (*r).heap.as_ptr().add((*k).offset as usize) as *const c_char,
                    name,
                )
            {
                return i + 2;
            }
        }
        i += 2;
    }
    0
}

unsafe fn singleton(r: *mut lv_runtime_t, script: lv_t) -> lv_t {
    let sid = lv_id(script);
    let slot = (((sid as u32).wrapping_mul(2654435761)) >> 26) as usize & 63;
    let remembered = u32::from((*r).singleton_memo[slot].index);
    if (*r).singleton_memo[slot].script == sid && remembered < (*r).script_count {
        let value = (*r).script_objects[remembered as usize];
        if (*r).objects[lv_id(value) as usize].script == sid {
            return value;
        }
    }
    for i in 0..(*r).script_count as usize {
        let value = (*r).script_objects[i];
        if (*r).objects[lv_id(value) as usize].script == sid {
            (*r).singleton_memo[slot].script = sid;
            (*r).singleton_memo[slot].index = i as u16;
            return value;
        }
    }
    if (*r).script_count == LV_SCRIPTS {
        lv_fail(r, c"script property table exhausted".as_ptr());
        return 0;
    }
    let value = lv_instance(r, script);
    if !(*r).failed {
        let idx = (*r).script_count as usize;
        (*r).script_objects[idx] = value;
        (*r).script_count += 1;
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_instance(r: *mut lv_runtime_t, script: lv_t) -> lv_t {
    if lv_type(script) != LV_SCRIPT && lv_type(script) != LV_MEMBER {
        lv_fail(r, c"script reference required for instance".as_ptr());
        return 0;
    }
    let value = allocate(r, LV_INSTANCE, 0);
    if !(*r).failed {
        let sid = lv_id(script);
        (*r).objects[lv_id(value) as usize].script = sid;
        for i in 0..(*r).script_count as usize {
            let source = (*r).script_objects[i];
            let o = &(*r).objects[lv_id(source) as usize];
            if o.script != sid {
                continue;
            }
            let count = o.count;
            for j in 1..=count {
                if (*r).failed {
                    break;
                }
                let v = lv_at(r, source, j);
                lv_set_at(r, value, j, v);
            }
            break;
        }
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_index_get(r: *mut lv_runtime_t, mut owner: lv_t, key: lv_t) -> lv_t {
    if lv_type(owner) == LV_SCRIPT {
        owner = singleton(r, owner);
    }
    if lv_type(owner) == LV_GLOBALS_VIEW {
        if lv_type(key) == LV_NUMBER {
            let index = lv_integer(r, key) as u32;
            return if index != 0 && index <= (*r).global_count {
                (*r).globals[(index - 1) as usize]
            } else {
                0
            };
        }
        let id = lv_global_id(r, lv_cstr(r, key));
        return if id >= 0 { (*r).globals[id as usize] } else { 0 };
    }
    if lv_type(owner) == LV_SPRITE && (lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL) {
        return lv_get(r, ptr::null_mut(), lv_cstr(r, key), owner);
    }
    if lv_type(owner) == LV_PROPLIST && lv_type(key) == LV_NUMBER {
        let index = lv_integer(r, key) as u32;
        if index == 0 || index > lv_count(r, owner) {
            lv_script_fail(r, c"property list index out of range".as_ptr());
            return 0;
        }
        return lv_at(r, owner, index * 2);
    }
    if lv_type(owner) == LV_PROPLIST || lv_type(owner) == LV_INSTANCE {
        if lv_type(owner) == LV_PROPLIST
            && (lv_type(key) == LV_SYMBOL || lv_type(key) == LV_STRING)
        {
            if let Some(pget) = (*r).services.property_get {
                let mut value: lv_t = 0;
                if pget(r, owner, lv_cstr(r, key), &mut value) {
                    return value;
                }
            }
        }
        // A D10 instance can expose its ancestor's properties both as
        // obj.prop and as obj[#prop]. Lists still use their own key table.
        let index = if (*r).profile.version == 1000
            && lv_type(owner) == LV_INSTANCE
            && matches!(lv_type(key), LV_SYMBOL | LV_STRING)
        {
            inherited_property(r, &mut owner, lv_cstr(r, key))
        } else {
            prop_index(r, owner, key)
        };
        return if index != 0 { lv_at(r, owner, index) } else { 0 };
    }
    lv_at(r, owner, lv_integer(r, key) as u32)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_index_set(
    r: *mut lv_runtime_t,
    mut owner: lv_t,
    key: lv_t,
    value: lv_t,
) {
    if lv_type(owner) == LV_SCRIPT {
        owner = singleton(r, owner);
    }
    if lv_type(owner) == LV_GLOBALS_VIEW {
        let id = if lv_type(key) == LV_NUMBER {
            lv_integer(r, key) - 1
        } else {
            lv_global_id(r, lv_cstr(r, key))
        };
        if id >= 0 && (id as u32) < (*r).global_count {
            (*r).globals[id as usize] = value;
        }
        return;
    }
    if lv_type(owner) == LV_SPRITE && (lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL) {
        lv_set(r, ptr::null_mut(), lv_cstr(r, key), owner, value);
        return;
    }
    if lv_type(owner) == LV_PROPLIST && lv_type(key) == LV_NUMBER {
        let index = lv_integer(r, key) as u32;
        if index == 0 || index > lv_count(r, owner) {
            lv_script_fail(r, c"property list index out of range".as_ptr());
        } else {
            let prop = lv_at(r, owner, index * 2 - 1);
            let named = lv_type(prop) == LV_STRING || lv_type(prop) == LV_SYMBOL;
            if named {
                if let Some(pset) = (*r).services.property_set {
                    if pset(r, owner, lv_cstr(r, prop), value) {
                        return;
                    }
                }
            }
            lv_set_at(r, owner, index * 2, value);
            if named {
                if let Some(pchanged) = (*r).services.property_changed {
                    pchanged(r, owner, lv_cstr(r, prop));
                }
            }
        }
        return;
    }
    if lv_type(owner) == LV_PROPLIST || lv_type(owner) == LV_INSTANCE {
        let named = lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL;
        if lv_type(owner) == LV_PROPLIST && named {
            if let Some(pset) = (*r).services.property_set {
                if pset(r, owner, lv_cstr(r, key), value) {
                    return;
                }
            }
        }
        let mut index = prop_index(r, owner, key);
        if index == 0 {
            let o = object(r, owner);
            if o.is_null() {
                return;
            }
            index = (*o).count + 2;
            lv_set_at(r, owner, index - 1, key);
        }
        lv_set_at(r, owner, index, value);
        if lv_type(owner) == LV_PROPLIST && named {
            if let Some(pchanged) = (*r).services.property_changed {
                pchanged(r, owner, lv_cstr(r, key));
            }
        }
        return;
    }
    lv_set_at(r, owner, lv_integer(r, key) as u32, value);
}

unsafe fn script_identity(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    handler: *const lv_handler_t,
) -> lv_t {
    if let Some(sfn) = (*r).services.script {
        return sfn(r, movie, handler);
    }
    let mut id: u32 = 2166136261;
    let parts = [
        (*movie).name,
        if !(*handler).cast.is_null() {
            (*handler).cast
        } else {
            EMPTY_CSTR
        },
    ];
    for part in parts {
        for &b in c_bytes(part) {
            id = (id ^ u32::from(fold_char(b))).wrapping_mul(16777619);
        }
        id = (id ^ 255).wrapping_mul(16777619);
    }
    id = (id ^ u32::from((*handler).member)).wrapping_mul(16777619);
    lv_make(LV_SCRIPT, id as i32)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_self_get(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    property: *const c_char,
) -> lv_t {
    if lv_type((*f).self_) == LV_VOID {
        (*f).self_ = script_identity(r, (*f).movie, (*f).handler);
    }
    lv_get(r, f, property, (*f).self_)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_self_set(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    property: *const c_char,
    value: lv_t,
) {
    if lv_type((*f).self_) == LV_VOID {
        (*f).self_ = script_identity(r, (*f).movie, (*f).handler);
    }
    lv_set(r, f, property, (*f).self_, value);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_self_declare(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    property: *const c_char,
) {
    if lv_type((*f).self_) == LV_VOID {
        (*f).self_ = script_identity(r, (*f).movie, (*f).handler);
    }
    let mut owner = (*f).self_;
    if lv_type(owner) == LV_SCRIPT {
        owner = singleton(r, owner);
    }
    if lv_type(owner) != LV_INSTANCE && lv_type(owner) != LV_PROPLIST {
        return;
    }
    let key = lv_text(r, property, true);
    if prop_index(r, owner, key) == 0 {
        lv_index_set(r, owner, key, 0);
    }
}

unsafe fn geometry_index(o: *const lv_object_t, property: *const c_char) -> u32 {
    if (*o).geometry == 2 {
        if equal_text_bytes(property, b"loch") {
            return 1;
        }
        if equal_text_bytes(property, b"locv") {
            return 2;
        }
    }
    if (*o).geometry == 4 {
        const NAMES: [&[u8]; 4] = [b"left", b"top", b"right", b"bottom"];
        for (i, &n) in NAMES.iter().enumerate() {
            if equal_text_bytes(property, n) {
                return (i + 1) as u32;
            }
        }
    }
    0
}

unsafe fn inherited_property(
    r: *mut lv_runtime_t,
    owner: &mut lv_t,
    name: *const c_char,
) -> u32 {
    let mut current = *owner;
    for _ in 0..LV_OBJECTS {
        let index = named_property_index(r, current, name);
        if index != 0 {
            *owner = current;
            return index;
        }
        if lv_type(current) != LV_INSTANCE {
            return 0;
        }
        let anc = named_property_index(r, current, c"ancestor".as_ptr());
        if anc == 0 {
            return 0;
        }
        current = lv_at(r, current, anc);
        if lv_type(current) != LV_INSTANCE {
            return 0;
        }
    }
    lv_fail(r, c"cyclic script ancestor properties".as_ptr());
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_has_property(
    r: *mut lv_runtime_t,
    mut owner: lv_t,
    property: *const c_char,
) -> bool {
    inherited_property(r, &mut owner, property) != 0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_get(
    r: *mut lv_runtime_t,
    _f: *mut lv_frame_t,
    property: *const c_char,
    mut owner: lv_t,
) -> lv_t {
    let ln = local_name_id(r, property);
    let ty = lv_type(owner);
    if ty == LV_STRING && ln == LN_TEXT {
        return owner;
    }
    if ty == LV_VOID && ln == LN_ITEMDELIMITER {
        let text = [(*r).item_delimiter as c_char, 0];
        return lv_text(r, text.as_ptr(), false);
    }
    if ty == LV_INSTANCE && ln == LN_SCRIPT {
        let o = object(r, owner);
        return if !o.is_null() {
            lv_make(LV_SCRIPT, (*o).script)
        } else {
            0
        };
    }
    if ty == LV_PROPLIST && ln == LN_ILK {
        let mut result: lv_t = 0;
        let mut yld = false;
        builtin(r, c"ilk".as_ptr(), 1, &owner, &mut result, &mut yld);
        return result;
    }
    if ty == LV_STRING && ln == LN_VALUE {
        let mut result: lv_t = 0;
        let mut yld = false;
        builtin(r, c"value".as_ptr(), 1, &owner, &mut result, &mut yld);
        return result;
    }
    if ty == LV_PROPLIST || ty == LV_INSTANCE || ty == LV_SCRIPT {
        if ty == LV_PROPLIST && ln == LN_COUNT {
            return lv_num(f64::from(lv_count(r, owner)));
        }
        if ty == LV_PROPLIST {
            if let Some(pget) = (*r).services.property_get {
                let mut value: lv_t = 0;
                if pget(r, owner, property, &mut value) {
                    return value;
                }
            }
        }
        if ty == LV_SCRIPT {
            owner = singleton(r, owner);
        }
        let index = inherited_property(r, &mut owner, property);
        if dg_p_d10(&(*r).profile)
            && index == 0
            && lv_type(owner) == LV_INSTANCE
            && ln == LN_COUNT
        {
            let o = object(r, owner);
            return lv_num(f64::from(if !o.is_null() { (*o).count / 2 } else { 0 }));
        }
        return if index != 0 { lv_at(r, owner, index) } else { 0 };
    }
    if ty == LV_LIST {
        let o = object(r, owner);
        let index = if !o.is_null() {
            geometry_index(o, property)
        } else {
            0
        };
        if index != 0 {
            return lv_at(r, owner, index);
        }
        if ln == LN_COUNT {
            return lv_num(f64::from(lv_count(r, owner)));
        }
        if !o.is_null() && (*o).geometry == 4 && (ln == LN_WIDTH || ln == LN_HEIGHT) {
            let start = if ln == LN_WIDTH { 1 } else { 2 };
            let hi = lv_at(r, owner, start + 2);
            let lo = lv_at(r, owner, start);
            return binary_guarded(r, LB_BIN_SUB, hi, lo);
        }
    }
    if (ty == LV_STRING || ty == LV_SYMBOL || ty == LV_BYTES)
        && (ln == LN_LENGTH || ln == LN_COUNT)
    {
        return lv_num(f64::from(lv_count(r, owner)));
    }
    if matches!(ty, LV_VOID | LV_NUMBER | LV_STRING | LV_SYMBOL | LV_LIST) {
        const PROPERTIES: [&core::ffi::CStr; 11] = [
            c"ilk",
            c"integerp",
            c"floatp",
            c"stringp",
            c"symbolp",
            c"voidp",
            c"listp",
            c"string",
            c"symbol",
            c"integer",
            c"float",
        ];
        let p0 = fold_char(*property as u8);
        for &prop in &PROPERTIES {
            let pb = prop.to_bytes();
            if p0 == pb[0] && equal_text_bytes(property, pb) {
                let mut result: lv_t = 0;
                let mut yld = false;
                if builtin(r, prop.as_ptr(), 1, &owner, &mut result, &mut yld) {
                    return result;
                }
            }
        }
    }
    if ty == LV_VOID && ln == LN_RESULT {
        return (*r).the_result;
    }
    if ty == LV_VOID && ln == LN_MAXINTEGER {
        return lv_num(2147483647.0);
    }
    if let Some(get_fn) = (*r).services.get {
        let result = get_fn(r, property, color_snapshot(r, owner));
        return if lv_type(result) == LV_COLOR { color_value(r, result) } else { result };
    }
    lv_fail(r, c"missing property getter".as_ptr());
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_set(
    r: *mut lv_runtime_t,
    _f: *mut lv_frame_t,
    property: *const c_char,
    mut owner: lv_t,
    value: lv_t,
) {
    let ln = local_name_id(r, property);
    if is_color_handle(owner) && matches!(ln, crate::c_abi::LN_RED | crate::c_abi::LN_GREEN
        | crate::c_abi::LN_BLUE | crate::c_abi::LN_PALETTEINDEX)
    {
        set_color_property(r, owner, property, value);
        return;
    }
    if lv_type(owner) == LV_PROPLIST {
        if let Some(pset) = (*r).services.property_set {
            if pset(r, owner, property, value) {
                return;
            }
        }
    }
    if lv_type(owner) == LV_VOID && ln == LN_ITEMDELIMITER {
        (*r).item_delimiter = *lv_cstr(r, value) as u8;
        return;
    }
    if lv_type(owner) == LV_PROPLIST || lv_type(owner) == LV_INSTANCE || lv_type(owner) == LV_SCRIPT
    {
        if lv_type(owner) == LV_SCRIPT {
            owner = singleton(r, owner);
        }
        let mut index = inherited_property(r, &mut owner, property);
        if index == 0 {
            let o = object(r, owner);
            if o.is_null() {
                return;
            }
            index = (*o).count + 2;
            let k = lv_text(r, property, true);
            lv_set_at(r, owner, index - 1, k);
        }
        lv_set_at(r, owner, index, value);
        if lv_type(owner) == LV_PROPLIST {
            if let Some(pchanged) = (*r).services.property_changed {
                pchanged(r, owner, property);
            }
        }
        return;
    }
    if lv_type(owner) == LV_LIST {
        let o = object(r, owner);
        let index = if !o.is_null() {
            geometry_index(o, property)
        } else {
            0
        };
        if index != 0 {
            lv_set_at(r, owner, index, value);
            return;
        }
    }
    if let Some(set_fn) = (*r).services.set {
        set_fn(r, property, owner, value);
    } else {
        lv_fail(r, c"missing property setter".as_ptr());
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_reference(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    number: lv_t,
    library: lv_t,
) -> lv_t {
    if cstr_eq_exact(kind, b"sprite") {
        return lv_make(LV_SPRITE, lv_integer(r, number));
    }
    if cstr_eq_exact(kind, b"sound") {
        return lv_make(LV_SOUND, lv_integer(r, number));
    }
    if let Some(ref_fn) = (*r).services.reference {
        return ref_fn(r, kind, number, library);
    }
    lv_fail(r, c"missing cast/member resolver".as_ptr());
    0
}

// ---------------------------------------------------------------------------
// Chunk expressions
// ---------------------------------------------------------------------------

unsafe fn chunk_unit(r: *mut lv_runtime_t, kind: *const c_char) -> bool {
    let kb = c_bytes(kind);
    if matches!(kb, b"char" | b"word" | b"item" | b"line") {
        return true;
    }
    lv_fail(r, c"unsupported string chunk unit".as_ptr());
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_chunk_count(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    mut source: lv_t,
) -> c_uint {
    if lv_type(source) == LV_FIELD || lv_type(source) == LV_MEMBER {
        source = lv_get(r, ptr::null_mut(), c"text".as_ptr(), source);
    }
    if !chunk_unit(r, kind) {
        return 0;
    }
    let s = lv_cstr(r, source) as *const u8;
    if cstr_eq_exact(kind, b"char") {
        return text_char_count(r, source);
    }
    let mut count = 0u32;
    if cstr_eq_exact(kind, b"word") {
        let mut word = false;
        let mut p = s;
        while *p != 0 {
            let sp = c_isspace(*p);
            if !sp && !word {
                count += 1;
            }
            word = !sp;
            p = p.add(1);
        }
        return count;
    }
    let delimiter = if cstr_eq_exact(kind, b"item") {
        (*r).item_delimiter
    } else {
        b'\r'
    };
    if *s == 0 {
        return 0;
    }
    count = 1;
    let mut p = s;
    while *p != 0 {
        if *p == delimiter {
            count += 1;
        }
        p = p.add(1);
    }
    count
}

unsafe fn chunk_bounds(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    source: lv_t,
    first: lv_t,
    last: lv_t,
    start: *mut usize,
    end: *mut usize,
) -> bool {
    if !chunk_unit(r, kind) {
        return false;
    }
    let s = lv_cstr(r, source) as *const u8;
    let len = string_length(r, source) as usize;
    let mut a = lv_integer(r, first);
    let mut b = lv_integer(r, last);
    if a == -30000 {
        a = lv_chunk_count(r, kind, source) as i32;
        b = a;
    }
    if a < 1 {
        *start = 0;
        *end = len;
        return true;
    }
    if b < 1 {
        b = a;
    }
    *start = len;
    *end = len;
    if cstr_eq_exact(kind, b"char") {
        let ts = TextSlice::from_value(r, source);
        let a_idx = a as u32;
        let b_idx = b as u32;
        if ts.raw {
            if a_idx > ts.len as u32 {
                return false;
            }
            *start = (a_idx - 1) as usize;
            *end = (b_idx as usize).min(ts.len);
            if *end < *start {
                *end = *start;
            }
            return true;
        }
        let mut i = 0usize;
        let mut ch = 0u32;
        let mut start_byte = ts.len;
        let mut found_start = false;
        while i < ts.len {
            if ch + 1 == a_idx {
                start_byte = i;
                found_start = true;
            }
            let (_, step) = ts.next(i);
            i += step;
            ch += 1;
            if ch == b_idx && found_start {
                *start = start_byte;
                *end = i;
                return true;
            }
        }
        if !found_start {
            return false;
        }
        *start = start_byte;
        *end = ts.len;
        return true;
    }
    let words = cstr_eq_exact(kind, b"word");
    let mut found = false;
    let delimiter = if cstr_eq_exact(kind, b"item") {
        (*r).item_delimiter
    } else {
        b'\r'
    };
    let mut pos = 0usize;
    let mut index = 1i32;
    loop {
        if words {
            while pos < len && c_isspace(*s.add(pos)) {
                pos += 1;
            }
            if pos == len {
                break;
            }
        }
        if index == a {
            *start = pos;
            found = true;
        }
        while pos < len
            && if words {
                !c_isspace(*s.add(pos))
            } else {
                *s.add(pos) != delimiter
            }
        {
            pos += 1;
        }
        if index == b {
            *end = pos;
            break;
        }
        if pos == len {
            break;
        }
        if !words {
            pos += 1;
        }
        index += 1;
    }
    if *end < *start {
        *end = *start;
    }
    found
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_chunk(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    mut source: lv_t,
    first: lv_t,
    last: lv_t,
) -> lv_t {
    if lv_type(source) == LV_FIELD || lv_type(source) == LV_MEMBER {
        source = lv_get(r, ptr::null_mut(), c"text".as_ptr(), source);
    }
    let mut start = 0usize;
    let mut end = 0usize;
    if !chunk_bounds(r, kind, source, first, last, &mut start, &mut end) {
        return lv_text(r, EMPTY_CSTR, false);
    }
    let count = (end - start) as u32;
    let result = allocate(r, LV_STRING, count + 1);
    if !(*r).failed {
        let off = (*r).objects[lv_id(result) as usize].offset as usize;
        let p = (*r).heap.as_mut_ptr().add(off);
        if count > 0 {
            ptr::copy_nonoverlapping(
                (lv_cstr(r, source) as *const u8).add(start),
                p,
                count as usize,
            );
        }
        *p.add(count as usize) = 0;
        (*r).objects[lv_id(result) as usize].geometry = u8::from(text_is_raw(r, source));
    }
    result
}

unsafe fn replace_chunk(
    r: *mut lv_runtime_t,
    source: lv_t,
    start: usize,
    end: usize,
    mut value: lv_t,
    padding: u32,
    delimiter: u32,
) -> lv_t {
    let raw = text_is_raw(r, source);
    value = if raw {
        text_legacy_bytes(r, value)
    } else {
        lv_text_utf8(r, value)
    };
    let s = lv_cstr(r, source) as *const u8;
    let v = lv_cstr(r, value) as *const u8;
    let len = string_length(r, source) as usize;
    let n = string_length(r, value) as usize;
    let mut pad_bytes = [0u8; 4];
    let pad_size = if raw {
        pad_bytes[0] = delimiter as u8;
        1usize
    } else {
        text_encode(text_byte_scalar(delimiter), &mut pad_bytes)
    };
    let extra = (padding as u64) * (pad_size as u64);
    if start > end
        || end > len
        || extra >= u64::from(LV_TEXT_BYTES)
        || (len - (end - start) + n + extra as usize) >= LV_TEXT_BYTES as usize
    {
        lv_fail(r, c"invalid chunk assignment range".as_ptr());
        return 0;
    }
    let buffer = (*r).text_scratch.as_mut_ptr() as *mut u8;
    if start > 0 {
        ptr::copy_nonoverlapping(s, buffer, start);
    }
    for i in 0..padding as usize {
        ptr::copy_nonoverlapping(pad_bytes.as_ptr(), buffer.add(start + i * pad_size), pad_size);
    }
    if n > 0 {
        ptr::copy_nonoverlapping(v, buffer.add(start + extra as usize), n);
    }
    ptr::copy_nonoverlapping(
        s.add(end),
        buffer.add(start + extra as usize + n),
        len - end + 1,
    );
    let total = (len - (end - start) + n + extra as usize) as u32;
    let result = lv_bytes(r, buffer as *const c_void, total);
    if !(*r).failed {
        (*r).objects[lv_id(result) as usize].geometry = u8::from(raw);
    }
    result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_chunk_range(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    source: lv_t,
    first: lv_t,
    last: lv_t,
    start: *mut usize,
    end: *mut usize,
) -> bool {
    chunk_bounds(r, kind, source, first, last, start, end)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_chunk_set(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    mut source: lv_t,
    first: lv_t,
    last: lv_t,
    mut value: lv_t,
) -> lv_t {
    if lv_type(source) == LV_FIELD || lv_type(source) == LV_MEMBER {
        source = lv_get(r, ptr::null_mut(), c"text".as_ptr(), source);
    }
    let mut start = 0usize;
    let mut end = 0usize;
    let _ = chunk_bounds(r, kind, source, first, last, &mut start, &mut end);
    if (*r).failed {
        return 0;
    }
    if lv_type(value) != LV_STRING && lv_type(value) != LV_SYMBOL {
        value = string_value(r, value);
    }
    let mut padding = 0u32;
    let mut delimiter = u32::from(b' ');
    let at = lv_integer(r, first);
    if at > 0 {
        let mut count = lv_chunk_count(r, kind, source);
        if cstr_eq_exact(kind, b"line") || cstr_eq_exact(kind, b"item") {
            if count == 0 {
                count = 1;
            }
            if (at as u32) > count {
                padding = (at as u32) - count;
            }
            delimiter = if cstr_eq_exact(kind, b"line") {
                u32::from(b'\r')
            } else {
                u32::from((*r).item_delimiter)
            };
        } else if cstr_eq_exact(kind, b"char") && (at as u32) > count + 1 {
            padding = (at as u32) - count - 1;
        }
    }
    replace_chunk(r, source, start, end, value, padding, delimiter)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_chunk_delete(
    r: *mut lv_runtime_t,
    kind: *const c_char,
    mut source: lv_t,
    first: lv_t,
    last: lv_t,
) -> lv_t {
    if lv_type(source) == LV_FIELD || lv_type(source) == LV_MEMBER {
        source = lv_get(r, ptr::null_mut(), c"text".as_ptr(), source);
    }
    let mut start = 0usize;
    let mut end = 0usize;
    if !chunk_bounds(r, kind, source, first, last, &mut start, &mut end) {
        return source;
    }
    let s = lv_cstr(r, source) as *const u8;
    let len = string_length(r, source) as usize;
    if cstr_eq_exact(kind, b"word") {
        while end < len && c_isspace(*s.add(end)) {
            end += 1;
        }
    } else if cstr_eq_exact(kind, b"item") || cstr_eq_exact(kind, b"line") {
        let delimiter = if cstr_eq_exact(kind, b"item") {
            (*r).item_delimiter
        } else {
            b'\r'
        };
        if start != 0 && *s.add(start - 1) == delimiter {
            start -= 1;
        } else if end < len && *s.add(end) == delimiter {
            end += 1;
        }
    }
    replace_chunk(r, source, start, end, 0, 0, 0)
}

// ---------------------------------------------------------------------------
// Handler hashing, lookup, and frame pushing
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_text_hash(name: *const c_char) -> u32 {
    let mut digest: u32 = 2166136261;
    let mut p = name as *const u8;
    while *p != 0 {
        digest = (digest ^ u32::from(fold_char(*p))).wrapping_mul(16777619);
        p = p.add(1);
    }
    digest
}

#[inline(always)]
unsafe fn handler_matches(
    h: *const lv_handler_t,
    name: *const c_char,
    member: u32,
    cast: *const c_char,
) -> bool {
    if !cast.is_null() {
        if u32::from((*h).member) != member {
            return false;
        }
    } else if if member != 0 {
        u32::from((*h).member) != member
    } else {
        !cstr_eq_exact((*h).kind, b"MovieScript")
    } {
        return false;
    }
    if !equal_text((*h).name, name) {
        return false;
    }
    cast.is_null()
        || equal_text(
            if !(*h).cast.is_null() {
                (*h).cast
            } else {
                EMPTY_CSTR
            },
            cast,
        )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_scan(
    movie: *const lv_movie_t,
    name: *const c_char,
    member: c_uint,
    cast: *const c_char,
) -> *const lv_handler_t {
    if !(*movie).handler_buckets.is_null() {
        let bucket = (lv_text_hash(name) & ((*movie).bucket_count - 1)) as usize;
        let start = usize::from(*(*movie).handler_buckets.add(bucket));
        let end = usize::from(*(*movie).handler_buckets.add(bucket + 1));
        for i in start..end {
            let idx = usize::from(*(*movie).handler_order.add(i));
            let h = (*movie).handlers.add(idx);
            if handler_matches(h, name, member, cast) {
                return h;
            }
        }
        return ptr::null();
    }
    let f0 = fold_char(*name as u8);
    let f1 = if f0 != 0 {
        fold_char(*name.add(1) as u8)
    } else {
        0
    };
    for i in 0..(*movie).count as usize {
        let h = (*movie).handlers.add(i);
        if fold_char(*(*h).name as u8) != f0
            || (f0 != 0 && fold_char(*(*h).name.add(1) as u8) != f1)
        {
            continue;
        }
        if handler_matches(h, name, member, cast) {
            return h;
        }
    }
    ptr::null()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_find(
    _r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    name: *const c_char,
    member: c_uint,
) -> *const lv_handler_t {
    if movie.is_null() {
        return ptr::null();
    }
    lv_scan(movie, name, member, ptr::null())
}

unsafe fn push_with(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    handler: *const lv_handler_t,
    lead: Option<lv_t>,
    argc: u32,
    args: *const lv_t,
) -> bool {
    let total = argc + u32::from(lead.is_some());
    let extra = if dg_p_d10(&(*r).profile) && total > (*handler).arguments {
        total - (*handler).arguments
    } else {
        0
    };
    let base = if (*r).depth != 0 {
        let caller = &(*r).frames[((*r).depth - 1) as usize];
        caller
            .temps
            .add(caller.temp_count.max(caller.temp_extent) as usize)
    } else {
        (*r).stack.as_mut_ptr()
    };
    let room = (*r)
        .stack
        .as_mut_ptr()
        .add(LV_STACK_SLOTS as usize)
        .offset_from(base) as u32;
    if (*r).depth >= LV_FRAMES
        || total > LV_LOCALS
        || (*handler).locals > LV_LOCALS
        || (*handler).arguments > (*handler).locals
        || (*handler).locals + extra >= room
    {
        lv_script_fail(r, c"native call stack exhausted".as_ptr());
        return false;
    }
    if (*r).depth == 0 {
        (*r).aborted = false;
    }
    let frame = (*r).frames.as_mut_ptr().add((*r).depth as usize);
    (*r).depth += 1;
    ptr::write_bytes(frame, 0, 1);
    (*frame).locals = base;
    let total_locals = (*handler).locals + extra;
    (*frame).temps = base.add(total_locals as usize);
    let rem = room - total_locals;
    (*frame).temp_limit = rem.min(LV_LOCALS);
    ptr::write_bytes((*frame).locals, 0, total_locals as usize);
    (*frame).argc = total.min(255) as u8;
    (*frame).movie = movie;
    (*frame).handler = handler;
    crate::diagnostics::feature(|| format!("handler/{}", crate::diagnostics::handler_id(frame)));
    (*frame).pc = (*handler).entry;
    if (*handler).property_count != 0 {
        (*frame).self_ = script_identity(r, movie, handler);
    }
    let mut n = 0u32;
    if let Some(lead_val) = lead {
        if n < (*handler).arguments {
            *(*frame).locals.add(n as usize) = lead_val;
            n += 1;
        }
    }
    let mut i = 0u32;
    while i < argc && n < (*handler).arguments {
        *(*frame).locals.add(n as usize) = *args.add(i as usize);
        i += 1;
        n += 1;
    }
    let mut k = 0u32;
    while i < argc && k < extra {
        *(*frame).locals.add(((*handler).locals + k) as usize) = *args.add(i as usize);
        i += 1;
        k += 1;
    }
    (*r).result = 0;
    true
}

unsafe fn push(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    handler: *const lv_handler_t,
    argc: u32,
    args: *const lv_t,
) -> bool {
    push_with(r, movie, handler, None, argc, args)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_start(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    name: *const c_char,
    member: c_uint,
    argc: c_uint,
    args: *const lv_t,
) -> bool {
    let handler = lv_find(r, movie, name, member);
    if handler.is_null() {
        return false;
    }
    push(r, movie, handler, argc, args)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_start_cast_args(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    name: *const c_char,
    member: c_uint,
    cast: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> bool {
    if movie.is_null() || argc >= LV_LOCALS - 1 {
        return false;
    }
    let h = lv_scan(movie, name, member, cast);
    if !h.is_null() {
        if dg_p_d10(&(*r).profile) && (*h).arguments != 0 {
            let me = script_identity(r, movie, h);
            if !push_with(r, movie, h, Some(me), argc, args) {
                return false;
            }
            (*r).frames[((*r).depth - 1) as usize].self_ = me;
            return true;
        }
        return push(r, movie, h, argc, args);
    }
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_start_cast(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    name: *const c_char,
    member: c_uint,
    cast: *const c_char,
) -> bool {
    lv_start_cast_args(r, movie, name, member, cast, 0, ptr::null())
}

// ---------------------------------------------------------------------------
// Dynamic data assignments (`do`) & variable slot lookup (`value`)
// ---------------------------------------------------------------------------

unsafe fn global_expression(r: *mut lv_runtime_t, text: *const c_char, index: &mut i32) -> bool {
    const PREFIX: &[u8] = b"the globals[";
    let bytes = c_bytes(text);
    if bytes.len() < PREFIX.len() {
        return false;
    }
    for (i, &p) in PREFIX.iter().enumerate() {
        if fold_char(bytes[i]) != p {
            return false;
        }
    }
    let rest = &bytes[PREFIX.len()..];
    let Some(end_rel) = rest.iter().position(|&b| b == b']') else {
        return false;
    };
    if end_rel + 1 != rest.len() {
        return false;
    }
    let mut start = 0usize;
    let mut end = end_rel;
    if start < end && rest[start] == b'#' {
        start += 1;
    }
    if end.saturating_sub(start) >= 2 && rest[start] == b'"' && rest[end - 1] == b'"' {
        start += 1;
        end -= 1;
    }
    if end <= start || (end - start) >= 128 {
        return false;
    }
    let mut key = [0 as c_char; 128];
    let klen = end - start;
    ptr::copy_nonoverlapping(rest[start..end].as_ptr(), key.as_mut_ptr() as *mut u8, klen);
    key[klen] = 0;
    *index = lv_global_id(r, key.as_ptr());
    if *index < 0 {
        lv_fail(r, c"unknown dynamic global".as_ptr());
    }
    true
}

unsafe fn declared_slot(
    r: *mut lv_runtime_t,
    name: *const c_char,
    value: &mut lv_t,
    write: bool,
) -> bool {
    let f = if (*r).depth != 0 {
        (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize)
    } else {
        ptr::null_mut()
    };
    if !f.is_null() {
        let handler = (*f).handler;
        if !(*handler).local_names.is_null() {
            for i in 0..(*handler).locals as usize {
                if equal_text(name, *(*handler).local_names.add(i)) {
                    if write {
                        *(*f).locals.add(i) = *value;
                    } else {
                        *value = *(*f).locals.add(i);
                    }
                    return true;
                }
            }
        }
        for i in 0..(*handler).property_count as usize {
            if equal_text(name, *(*handler).property_names.add(i)) {
                if write {
                    lv_self_set(r, f, name, *value);
                } else {
                    *value = lv_self_get(r, f, name);
                }
                return true;
            }
        }
    }
    let index = lv_global_id(r, name);
    if index >= 0 {
        if write {
            (*r).globals[index as usize] = *value;
        } else {
            *value = (*r).globals[index as usize];
        }
        return true;
    }
    false
}

unsafe fn data_assignment(r: *mut lv_runtime_t, text: *const c_char) -> bool {
    let bytes = c_bytes(text);
    let Some(eq_pos) = bytes.iter().position(|&b| b == b'=') else {
        return false;
    };
    if eq_pos == 0 || eq_pos >= 160 {
        return false;
    }
    let mut target = [0 as c_char; 160];
    ptr::copy_nonoverlapping(bytes.as_ptr(), target.as_mut_ptr() as *mut u8, eq_pos);
    target[eq_pos] = 0;
    let source = text.add(eq_pos + 1);
    let mut from = -1i32;
    let mut to = -1i32;
    let write_global = global_expression(r, target.as_ptr(), &mut to);
    let read_global = global_expression(r, source, &mut from);
    if !write_global && !read_global {
        return false;
    }
    if (*r).failed {
        return true;
    }
    let mut value: lv_t = 0;
    if read_global {
        value = (*r).globals[from as usize];
    } else if !declared_slot(r, source, &mut value, false) {
        value = lv_literal(r, source);
        if lv_type(value) == LV_VOID && !equal_text_bytes(source, b"void") {
            lv_fail(r, c"dynamic global requires literal data".as_ptr());
            return true;
        }
    }
    if write_global {
        (*r).globals[to as usize] = value;
    } else if !declared_slot(r, target.as_ptr(), &mut value, true) {
        lv_fail(r, c"dynamic data target is not declared".as_ptr());
    }
    true
}

// ---------------------------------------------------------------------------
// Builtin dispatch
// ---------------------------------------------------------------------------

#[inline]
unsafe fn builtin_service(
    r: *mut lv_runtime_t,
    name: *const c_char,
    argc: u32,
    args: *const lv_t,
    result: *mut lv_t,
    yld: *mut bool,
) -> bool {
    match (*r).services.call {
        Some(call_fn) => call_fn(r, name, argc, args, result, yld),
        None => false,
    }
}

unsafe fn builtin_add_at(r: *mut lv_runtime_t, args: *const lv_t) {
    let o = object(r, *args);
    let raw_index = i64::from(lv_integer(r, *args.add(1)));
    if o.is_null() || u32::from((*o).type_) != LV_LIST || raw_index < 1 || raw_index > 65536 {
        lv_fail(r, c"invalid addAt".as_ptr());
        return;
    }
    let index = raw_index as u32;
    let count = (*o).count;
    let target = if index > count + 1 { index } else { count + 1 };
    if resize(r, o, target) {
        let items = (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
        if index <= count {
            ptr::copy(
                items.add((index - 1) as usize),
                items.add(index as usize),
                (count - index + 1) as usize,
            );
        } else {
            for i in count..(index - 1) {
                *items.add(i as usize) = lv_num(0.0);
            }
        }
        *items.add((index - 1) as usize) = *args.add(2);
        (*o).sorted = 0;
    }
}

unsafe fn builtin(
    r: *mut lv_runtime_t,
    name: *const c_char,
    argc: u32,
    args: *const lv_t,
    result: *mut lv_t,
    yld: *mut bool,
) -> bool {
    let ln = local_name_id(r, name);

    macro_rules! arity {
        ($n:expr) => {
            if argc != ($n) {
                lv_fail(r, c"builtin argument count".as_ptr());
                return true;
            }
        };
    }
    macro_rules! arg {
        ($n:expr) => {
            lv_number(r, *args.add($n))
        };
    }

    if ln == LN_NOTHING {
        arity!(0);
        return true;
    }
    if ln == LN_ABORT {
        arity!(0);
        (*r).aborted = true;
        return true;
    }
    if ln == LN_CLEARGLOBALS {
        arity!(0);
        for i in 0..(*r).global_count as usize {
            let ty = lv_type((*r).globals[i]);
            if ty != LV_SCRIPT && ty != LV_INSTANCE {
                (*r).globals[i] = 0;
            }
        }
        return true;
    }
    if ln == LN_LIST || ln == LN_POINT || ln == LN_RECT {
        if ln == LN_POINT {
            arity!(2);
        }
        if ln == LN_RECT && argc == 2 {
            let a0 = *args;
            let a1 = *args.add(1);
            if lv_type(a0) != LV_LIST
                || lv_type(a1) != LV_LIST
                || lv_count(r, a0) != 2
                || lv_count(r, a1) != 2
            {
                lv_fail(r, c"rect requires two points or four coordinates".as_ptr());
                return true;
            }
            let values = [
                lv_at(r, a0, 1),
                lv_at(r, a0, 2),
                lv_at(r, a1, 1),
                lv_at(r, a1, 2),
            ];
            *result = lv_list(r, 4, values.as_ptr(), false);
            if !(*r).failed {
                (*r).objects[lv_id(*result) as usize].geometry = 4;
            }
            return true;
        }
        if ln == LN_RECT {
            arity!(4);
        }
        *result = lv_list(r, argc, args, false);
        if !(*r).failed && ln != LN_LIST {
            (*r).objects[lv_id(*result) as usize].geometry = argc as u8;
        }
        return true;
    }
    if ln == LN_RGB {
        let mut packed = 0u32;
        if argc == 1 && lv_type(*args) == LV_STRING {
            let mut hex = c_bytes(lv_cstr(r, *args));
            if hex.first() == Some(&b'#') {
                hex = &hex[1..];
            }
            if hex.len() != 6 {
                lv_fail(r, c"rgb requires six hexadecimal digits".as_ptr());
                return true;
            }
            for &ch in hex {
                let digit = fold_char(ch);
                let nibble = if digit.is_ascii_digit() {
                    digit - b'0'
                } else if (b'a'..=b'f').contains(&digit) {
                    digit - b'a' + 10
                } else {
                    lv_fail(r, c"rgb requires six hexadecimal digits".as_ptr());
                    return true;
                };
                packed = (packed << 4) | u32::from(nibble);
            }
        } else {
            arity!(3);
            for i in 0..3 {
                let channel = lv_integer(r, *args.add(i));
                if !(0..=255).contains(&channel) {
                    lv_fail(r, c"rgb component outside 0..255".as_ptr());
                    return true;
                }
                packed = (packed << 8) | (channel as u32);
            }
        }
        *result = color_value(r, lv_make(LV_COLOR, packed as i32));
        return true;
    }
    if ln == LN_CASTLIB {
        arity!(1);
        *result = lv_reference(r, name, *args, 0);
        return true;
    }
    if ln == LN_SCRIPT || ln == LN_MEMBER || ln == LN_FIELD {
        if argc < 1 || argc > 2 {
            lv_fail(r, c"reference argument count".as_ptr());
            return true;
        }
        *result = lv_reference(r, name, *args, if argc == 2 { *args.add(1) } else { 0 });
        return true;
    }
    if ln == LN_XTRA {
        return builtin_service(r, name, argc, args, result, yld);
    }
    if ln == LN_DUPLICATE {
        if argc != 0 && lv_type(*args) == LV_MEMBER {
            return builtin_service(r, name, argc, args, result, yld);
        }
        arity!(1);
        let a0 = *args;
        if lv_type(a0) == LV_IMAGE {
            return builtin_service(r, name, argc, args, result, yld);
        }
        if lv_type(a0) != LV_LIST && lv_type(a0) != LV_PROPLIST {
            *result = a0;
            return true;
        }
        let source = object(r, a0);
        if source.is_null() {
            return true;
        }
        let count = (*source).count;
        let items = (*r).heap.as_ptr().add((*source).offset as usize) as *const lv_t;
        let mut flat = true;
        for i in 0..count as usize {
            let it = lv_type(*items.add(i));
            if it == LV_LIST || it == LV_PROPLIST {
                flat = false;
                break;
            }
        }
        if flat {
            let geometry = (*source).geometry;
            let sorted = (*source).sorted;
            let script = (*source).script;
            *result = lv_list(r, count, items, lv_type(a0) == LV_PROPLIST);
            if !(*r).failed {
                let copy = &mut (*r).objects[lv_id(*result) as usize];
                copy.geometry = geometry;
                copy.sorted = sorted;
                copy.script = script;
            }
            return true;
        }
        let copies = DUPLICATE_COPIES.get() as *mut u16;
        ptr::write_bytes(copies, 0, LV_OBJECTS as usize);
        *result = duplicate(r, a0, copies, 0);
        return true;
    }
    if ln == LN_INSIDE || ln == LN_INTERSECT || ln == LN_INTERSECTS || ln == LN_UNION {
        arity!(2);
        let a0 = *args;
        let a1 = *args.add(1);
        if lv_type(a0) != LV_LIST || lv_type(a1) != LV_LIST {
            if ln == LN_INSIDE {
                *result = lv_num(0.0);
                return true;
            }
            return builtin_service(r, name, argc, args, result, yld);
        }
        let left_count = lv_count(r, a0);
        if lv_count(r, a1) != 4 || (left_count != 2 && left_count != 4) {
            if ln == LN_INSIDE {
                *result = lv_num(0.0);
                return true;
            }
            lv_fail(r, c"geometry arguments".as_ptr());
            return true;
        }
        let mut a = [0.0f64; 4];
        let mut b = [0.0f64; 4];
        for i in 0..left_count as usize {
            a[i] = lv_number(r, lv_at(r, a0, (i + 1) as u32));
        }
        for i in 0..4usize {
            b[i] = lv_number(r, lv_at(r, a1, (i + 1) as u32));
        }
        if ln == LN_INSIDE {
            let inside = if left_count == 2 {
                a[0] >= b[0] && a[0] < b[2] && a[1] >= b[1] && a[1] < b[3]
            } else {
                a[0] >= b[0] && a[1] >= b[1] && a[2] <= b[2] && a[3] <= b[3]
            };
            *result = lv_num(f64::from(u8::from(inside)));
        } else if left_count != 4 {
            lv_fail(r, c"rectangle required".as_ptr());
        } else if ln == LN_INTERSECTS {
            *result = lv_num(f64::from(u8::from(
                a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1],
            )));
        } else {
            let join = ln == LN_UNION;
            let mut values = [0 as lv_t; 4];
            for i in 0..4usize {
                values[i] = lv_num(if join == (i < 2) {
                    a[i].min(b[i])
                } else {
                    a[i].max(b[i])
                });
            }
            if !join
                && (lv_numeric(values[2]) < lv_numeric(values[0])
                    || lv_numeric(values[3]) < lv_numeric(values[1]))
            {
                values = [0; 4];
            }
            *result = lv_list(r, 4, values.as_ptr(), false);
            if !(*r).failed {
                (*r).objects[lv_id(*result) as usize].geometry = 4;
            }
        }
        return true;
    }
    if ln == LN_PI {
        arity!(0);
        *result = lv_float(3.141592653589793);
        return true;
    }
    if ln == LN_TEXT_RANGE {
        arity!(4);
        let a3 = *args.add(3);
        let mut nested = false;
        if lv_type(a3) == LV_PROPLIST {
            let cnt = lv_count(r, a3);
            for i in 1..=cnt {
                if equal_text_bytes(lv_cstr(r, lv_at(r, a3, 2 * i - 1)), b"_textRange") {
                    nested = true;
                }
            }
        }
        if lv_type(a3) == LV_MEMBER || lv_type(a3) == LV_FIELD || nested {
            let pairs = [
                lv_symbol(r, c"_textRange".as_ptr()),
                a3,
                lv_symbol(r, c"kind".as_ptr()),
                *args,
                lv_symbol(r, c"first".as_ptr()),
                *args.add(1),
                lv_symbol(r, c"last".as_ptr()),
                *args.add(2),
            ];
            *result = lv_list(r, 8, pairs.as_ptr(), true);
        } else {
            *result = lv_chunk(r, lv_cstr(r, *args), a3, *args.add(1), *args.add(2));
        }
        return true;
    }
    if ln == LN_GETAT {
        arity!(2);
        let a0 = *args;
        let index = lv_integer(r, *args.add(1)) as u32;
        *result = lv_at(
            r,
            a0,
            if lv_type(a0) == LV_PROPLIST {
                index.wrapping_mul(2)
            } else {
                index
            },
        );
        return true;
    }
    if ln == LN_SETAT {
        arity!(3);
        let a0 = *args;
        let index = lv_integer(r, *args.add(1)) as u32;
        if lv_type(a0) == LV_PROPLIST && index > lv_count(r, a0) {
            lv_script_fail(r, c"property list index out of range".as_ptr());
        } else {
            lv_set_at(
                r,
                a0,
                if lv_type(a0) == LV_PROPLIST {
                    index.wrapping_mul(2)
                } else {
                    index
                },
                *args.add(2),
            );
        }
        return true;
    }
    if ln == LN_ADD || ln == LN_APPEND {
        if argc != 0 && lv_type(*args) == LV_XTRA {
            return builtin_service(r, name, argc, args, result, yld);
        }
        if ln == LN_ADD && argc == 3 {
            builtin_add_at(r, args);
            return true;
        }
        arity!(2);
        let a0 = *args;
        let a1 = *args.add(1);
        let o = object(r, a0);
        if !o.is_null() && u32::from((*o).type_) == LV_LIST && (*o).sorted != 0 && ln == LN_ADD {
            let count = (*o).count;
            let mut low = 0u32;
            let mut high = count;
            while low < high {
                let mid = low + (high - low) / 2;
                let cmp = binary_guarded(r, LB_BIN_LT, a1, lv_at(r, a0, mid + 1));
                if lv_truth(r, cmp) {
                    high = mid;
                } else {
                    low = mid + 1;
                }
            }
            let at = low;
            if resize(r, o, count + 1) {
                let items = (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
                ptr::copy(
                    items.add(at as usize),
                    items.add((at + 1) as usize),
                    (count - at) as usize,
                );
                *items.add(at as usize) = a1;
            }
            return true;
        }
        let next = lv_count(r, a0) + 1;
        lv_set_at(r, a0, next, a1);
        // D10 behaviors added to a live scriptInstanceList read their
        // spriteNum immediately, including in an explicit beginSprite call.
        if (*r).profile.version == 1000
            && lv_type(a1) == LV_INSTANCE
            && lv_type(a0) == LV_LIST
            && !(*r).failed
        {
            for i in 1..crate::c_abi::DG_SPRITES {
                if (*r).roots[(crate::c_abi::DG_BEHAVIOR_ROOT + i) as usize] == a0 {
                    lv_set(r, ptr::null_mut(), c"spritenum".as_ptr(), a1, lv_num(f64::from(i)));
                    break;
                }
            }
        }
        return true;
    }
    if ln == LN_SORT {
        arity!(1);
        let a0 = *args;
        let o = object(r, a0);
        if o.is_null() || (u32::from((*o).type_) != LV_LIST && u32::from((*o).type_) != LV_PROPLIST)
        {
            lv_fail(r, c"sort requires a list".as_ptr());
            return true;
        }
        let stride = if u32::from((*o).type_) == LV_PROPLIST {
            2u32
        } else {
            1u32
        };
        let entry_count = ((*o).count / stride) as usize;
        if entry_count <= 16 {
            let mut i = stride;
            while i < (*o).count {
                let mut j = i;
                while j != 0 {
                    let left = lv_at(r, a0, j + 1);
                    let right = lv_at(r, a0, j - stride + 1);
                    let cmp = binary_guarded(r, LB_BIN_LT, left, right);
                    if !lv_truth(r, cmp) {
                        break;
                    }
                    let items = (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
                    for k in 0..stride {
                        let a_idx = (j + k) as usize;
                        let b_idx = (j - stride + k) as usize;
                        let swap = *items.add(a_idx);
                        *items.add(a_idx) = *items.add(b_idx);
                        *items.add(b_idx) = swap;
                    }
                    j -= stride;
                }
                i += stride;
            }
        } else {
            // Bottom-up stable merge sort (preserves exact insertion-sort tie order).
            let stride_us = stride as usize;
            let total_slots = entry_count * stride_us;
            let mut buf = vec![0 as lv_t; total_slots];
            let mut width = 1usize;
            while width < entry_count && !(*r).failed {
                let mut left_start = 0usize;
                while left_start < entry_count && !(*r).failed {
                    let mid = (left_start + width).min(entry_count);
                    let right_end = (left_start + width * 2).min(entry_count);
                    if mid < right_end {
                        let mut li = left_start;
                        let mut ri = mid;
                        let mut out_i = left_start;
                        while li < mid && ri < right_end {
                            let lv = lv_at(r, a0, (li * stride_us + 1) as u32);
                            let rv = lv_at(r, a0, (ri * stride_us + 1) as u32);
                            let cmp = binary_guarded(r, LB_BIN_LT, rv, lv);
                            let take_right = lv_truth(r, cmp);
                            let items =
                                (*r).heap.as_ptr().add((*o).offset as usize) as *const lv_t;
                            let src_entry = if take_right {
                                let e = ri;
                                ri += 1;
                                e
                            } else {
                                let e = li;
                                li += 1;
                                e
                            };
                            for k in 0..stride_us {
                                buf[out_i * stride_us + k] = *items.add(src_entry * stride_us + k);
                            }
                            out_i += 1;
                        }
                        let items = (*r).heap.as_ptr().add((*o).offset as usize) as *const lv_t;
                        while li < mid {
                            for k in 0..stride_us {
                                buf[out_i * stride_us + k] = *items.add(li * stride_us + k);
                            }
                            li += 1;
                            out_i += 1;
                        }
                        while ri < right_end {
                            for k in 0..stride_us {
                                buf[out_i * stride_us + k] = *items.add(ri * stride_us + k);
                            }
                            ri += 1;
                            out_i += 1;
                        }
                        let dst =
                            (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
                        ptr::copy_nonoverlapping(
                            buf.as_ptr().add(left_start * stride_us),
                            dst.add(left_start * stride_us),
                            (right_end - left_start) * stride_us,
                        );
                    }
                    left_start += width * 2;
                }
                width *= 2;
            }
        }
        (*o).sorted = 1;
        return true;
    }
    if ln == LN_ADDAT {
        arity!(3);
        builtin_add_at(r, args);
        return true;
    }
    if ln == LN_ADDPROP {
        arity!(3);
        let a0 = *args;
        let o = object(r, a0);
        if o.is_null() || u32::from((*o).type_) != LV_PROPLIST {
            lv_fail(r, c"addProp requires property list".as_ptr());
        } else {
            let count = (*o).count;
            lv_set_at(r, a0, count + 1, *args.add(1));
            lv_set_at(r, a0, count + 2, *args.add(2));
        }
        return true;
    }
    if ln == LN_GETPROPAT {
        arity!(2);
        let a0 = *args;
        let index = lv_integer(r, *args.add(1)) as u32;
        if lv_type(a0) == LV_GLOBALS_VIEW {
            if index == 0 || index > (*r).global_count {
                lv_fail(r, c"invalid getPropAt".as_ptr());
            } else {
                *result = lv_text(r, *(*r).global_names.add((index - 1) as usize), true);
            }
            return true;
        }
        let prop_like = lv_type(a0) == LV_PROPLIST
            || (dg_p_d10(&(*r).profile) && lv_type(a0) == LV_INSTANCE);
        let o = object(r, a0);
        let pairs = if dg_p_d10(&(*r).profile) {
            if !o.is_null() { (*o).count / 2 } else { 0 }
        } else {
            lv_count(r, a0)
        };
        if !prop_like {
            lv_fail(r, c"invalid getPropAt".as_ptr());
        } else if index == 0 || index > pairs {
            lv_script_fail(r, c"getPropAt index out of range".as_ptr());
        } else {
            *result = lv_at(r, a0, index * 2 - 1);
        }
        return true;
    }
    if ln == LN_FINDPOSNEAR {
        arity!(2);
        let a0 = *args;
        let a1 = *args.add(1);
        let o = object(r, a0);
        if o.is_null() || (u32::from((*o).type_) != LV_LIST && u32::from((*o).type_) != LV_PROPLIST)
        {
            lv_fail(r, c"list search requires list".as_ptr());
            return true;
        }
        let stride = if u32::from((*o).type_) == LV_PROPLIST {
            2u32
        } else {
            1u32
        };
        let count = (*o).count / stride;
        let pos = if (*o).sorted != 0 {
            let mut low = 0u32;
            let mut high = count;
            while low < high {
                let mid = low + (high - low) / 2;
                let item = lv_at(r, a0, (mid + 1) * stride - (stride - 1));
                let cmp = binary_guarded(r, LB_BIN_LT, item, a1);
                if lv_truth(r, cmp) {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            low + 1
        } else {
            let mut i = 1u32;
            while i <= count {
                let item = lv_at(r, a0, i * stride - (stride - 1));
                let cmp = binary_guarded(r, LB_BIN_LT, item, a1);
                if !lv_truth(r, cmp) {
                    break;
                }
                i += 1;
            }
            i
        };
        *result = lv_num(f64::from(pos));
        return true;
    }
    if ln == LN_GETONE
        || ln == LN_GETPOS
        || ln == LN_FINDPOS
        || ln == LN_DELETEONE
        || ln == LN_DELETEPROP
    {
        arity!(2);
        let a0 = *args;
        let a1 = *args.add(1);
        let o = object(r, a0);
        if o.is_null() || (u32::from((*o).type_) != LV_LIST && u32::from((*o).type_) != LV_PROPLIST)
        {
            lv_fail(r, c"list search requires list".as_ptr());
            return true;
        }
        let stride = if u32::from((*o).type_) == LV_PROPLIST {
            2u32
        } else {
            1u32
        };
        let key = stride == 2 && (ln == LN_FINDPOS || ln == LN_DELETEPROP);
        *result = lv_num(0.0);
        if (dg_p_d85(&(*r).profile) || dg_p_d8(&(*r).profile)) && key && ln == LN_FINDPOS {
            *result = 0;
        }
        let pairs = (*o).count / stride;
        for i in 1..=pairs {
            let value = lv_at(r, a0, i * stride - u32::from(key));
            if !property_key(r, value, a1) {
                continue;
            }
            *result = if ln == LN_GETONE && stride == 2 {
                lv_at(r, a0, i * stride - 1)
            } else {
                lv_num(f64::from(i))
            };
            if ln == LN_DELETEONE || ln == LN_DELETEPROP {
                let items = (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
                ptr::copy(
                    items.add((i * stride) as usize),
                    items.add(((i - 1) * stride) as usize),
                    ((*o).count - i * stride) as usize,
                );
                (*o).count -= stride;
            }
            break;
        }
        return true;
    }
    if ln == LN_GETLAST {
        arity!(1);
        let a0 = *args;
        let count = lv_count(r, a0);
        *result = if count != 0 {
            lv_at(
                r,
                a0,
                count * if lv_type(a0) == LV_PROPLIST { 2 } else { 1 },
            )
        } else {
            0
        };
        return true;
    }
    if ln == LN_CLEARPROPS {
        arity!(1);
        let a0 = *args;
        let target = if lv_type(a0) == LV_SCRIPT {
            singleton(r, a0)
        } else {
            a0
        };
        let o = object(r, target);
        if !o.is_null()
            && (u32::from((*o).type_) == LV_INSTANCE || u32::from((*o).type_) == LV_PROPLIST)
        {
            (*o).count = 0;
        } else {
            lv_fail(r, c"clearProps requires property object".as_ptr());
        }
        return true;
    }
    if dg_p_d10(&(*r).profile)
        && ln == LN_DELETEALL
        && argc == 1
        && (lv_type(*args) == LV_LIST || lv_type(*args) == LV_PROPLIST)
    {
        let o = object(r, *args);
        if !o.is_null() {
            (*o).count = 0;
        }
        return true;
    }
    if ln == LN_DELETEAT {
        arity!(2);
        let a0 = *args;
        let o = object(r, a0);
        let i = lv_integer(r, *args.add(1)) as u32;
        let stride = if lv_type(a0) == LV_PROPLIST { 2u32 } else { 1u32 };
        if o.is_null()
            || (u32::from((*o).type_) != LV_LIST && u32::from((*o).type_) != LV_PROPLIST)
            || i < 1
            || i > (*o).count / stride
        {
            lv_fail(r, c"invalid deleteAt".as_ptr());
        } else {
            let v = (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
            ptr::copy(
                v.add((i * stride) as usize),
                v.add(((i - 1) * stride) as usize),
                ((*o).count - i * stride) as usize,
            );
            (*o).count -= stride;
        }
        return true;
    }
    if ln == LN_LENGTH && argc == 1 && (lv_type(*args) == LV_VOID || lv_type(*args) == LV_NUMBER) {
        *result = lv_num(0.0);
        return true;
    }
    if ln == LN_COUNT
        || ln == LN_COUNT_CHARS
        || ln == LN_COUNT_WORDS
        || ln == LN_COUNT_ITEMS
        || ln == LN_COUNT_LINES
        || ln == LN_LENGTH
    {
        arity!(1);
        let kind = if ln == LN_COUNT_WORDS {
            Some(c"word".as_ptr())
        } else if ln == LN_COUNT_ITEMS {
            Some(c"item".as_ptr())
        } else if ln == LN_COUNT_LINES {
            Some(c"line".as_ptr())
        } else {
            None
        };
        let mut subject = *args;
        if dg_p_d85(&(*r).profile)
            && (lv_type(subject) == LV_MEMBER || lv_type(subject) == LV_FIELD)
            && ln != LN_COUNT
        {
            subject = lv_get(r, ptr::null_mut(), c"text".as_ptr(), subject);
        }
        let cnt = match kind {
            Some(k) => lv_chunk_count(r, k, subject),
            None => lv_count(r, subject),
        };
        *result = lv_num(f64::from(cnt));
        return true;
    }
    if ln == LN_GETPROP || ln == LN_GETAPROP || ln == LN_SETAPROP || ln == LN_SETPROP {
        let set = ln == LN_SETAPROP || ln == LN_SETPROP;
        if argc != if set { 3 } else { 2 } {
            lv_fail(r, c"property list arguments".as_ptr());
            return true;
        }
        let a0 = *args;
        if dg_p_d10(&(*r).profile) && lv_type(a0) == LV_SPRITE {
            if let Some(call_fn) = (*r).services.call {
                let mut value: lv_t = 0;
                let mut sprite_yield = false;
                let svc = if set {
                    c"sprite_setaprop".as_ptr()
                } else {
                    c"sprite_getaprop".as_ptr()
                };
                if call_fn(r, svc, argc, args, &mut value, &mut sprite_yield) {
                    if !set {
                        *result = value;
                    }
                    return true;
                }
            }
        }
        if lv_type(a0) == LV_SCRIPT
            || lv_type(a0) == LV_INSTANCE
            || lv_type(a0) == LV_GLOBALS_VIEW
        {
            if set {
                lv_index_set(r, a0, *args.add(1), *args.add(2));
            } else {
                *result = lv_index_get(r, a0, *args.add(1));
            }
            return true;
        }
        let o = object(r, a0);
        if !o.is_null() && u32::from((*o).type_) == LV_LIST {
            let i = lv_integer(r, *args.add(1)) as u32;
            if set {
                lv_set_at(r, a0, i, *args.add(2));
            } else {
                *result = lv_at(r, a0, i);
            }
            return true;
        }
        if o.is_null() || u32::from((*o).type_) != LV_PROPLIST {
            lv_fail(r, c"expected property list".as_ptr());
            return true;
        }
        let count = (*o).count;
        let mut i = 1u32;
        while i < count {
            if property_key(r, lv_at(r, a0, i), *args.add(1)) {
                if set {
                    lv_set_at(r, a0, i + 1, *args.add(2));
                } else {
                    *result = lv_at(r, a0, i + 1);
                }
                return true;
            }
            i += 2;
        }
        if set {
            let n = (*o).count;
            lv_set_at(r, a0, n + 1, *args.add(1));
            lv_set_at(r, a0, n + 2, *args.add(2));
        }
        return true;
    }
    if ln == LN_RANDOM {
        let two_arg_allowed = dg_p_d7_up(&(*r).profile) || dg_p_d10(&(*r).profile);
        if two_arg_allowed {
            if argc < 1 || argc > 2 {
                lv_fail(r, c"builtin argument count".as_ptr());
                return true;
            }
        } else {
            arity!(1);
        }
        let mut x = (*r).random_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        (*r).random_state = x;
        if argc == 2 {
            let a = arg!(0);
            let b = arg!(1);
            if !a.is_finite()
                || !b.is_finite()
                || a < -2147483647.0
                || a > 2147483647.0
                || b < -2147483647.0
                || b > 2147483647.0
            {
                lv_fail(r, c"invalid random bound".as_ptr());
                return true;
            }
            let mut lo = a.trunc() as i64;
            let mut hi = b.trunc() as i64;
            if lo > hi {
                core::mem::swap(&mut lo, &mut hi);
            }
            let span = (hi - lo) as u64 + 1;
            *result = lv_num((lo + (u64::from(x) % span) as i64) as f64);
            return true;
        }
        let mut bound = arg!(0);
        if !bound.is_finite() {
            lv_fail(r, c"invalid random bound".as_ptr());
            return true;
        }
        if dg_p_cap_random16(&(*r).profile) {
            bound = bound.trunc();
            if bound <= 0.0 || bound > 65535.0 {
                bound = 65535.0;
            }
        }
        if bound < 1.0 || bound > 2147483647.0 {
            lv_fail(r, c"invalid random bound".as_ptr());
            return true;
        }
        *result = lv_num(f64::from(1 + (x % (bound as u32))));
        return true;
    }
    if ln == LN_ATAN && argc == 2 {
        *result = lv_float(arg!(0).atan2(arg!(1)));
        return true;
    }
    if ln == LN_INTEGER
        || ln == LN_FLOAT
        || ln == LN_ABS
        || ln == LN_SQRT
        || ln == LN_SIN
        || ln == LN_COS
        || ln == LN_ATAN
        || ln == LN_TAN
        || ln == LN_LOG
        || ln == LN_EXP
    {
        arity!(1);
        let a0 = *args;
        if (ln == LN_INTEGER || ln == LN_FLOAT) && lv_type(a0) == LV_VOID {
            *result = 0;
            return true;
        }
        if lv_type(a0) == LV_LIST && ln == LN_FLOAT {
            let shape = object(r, a0);
            if !shape.is_null() && (*shape).geometry != 0 {
                let count = (*shape).count;
                let mapped = allocate(r, LV_LIST, count);
                if (*r).failed {
                    return true;
                }
                (*r).objects[lv_id(mapped) as usize].geometry =
                    (*r).objects[lv_id(a0) as usize].geometry;
                for i in 1..=count {
                    if (*r).failed {
                        break;
                    }
                    let element = lv_num(lv_number(r, lv_at(r, a0, i)));
                    let element = lv_float(lv_numeric(element));
                    lv_set_at(r, mapped, i, element);
                }
                *result = mapped;
                return true;
            }
        }
        let x = if lv_type(a0) == LV_STRING && (ln == LN_INTEGER || ln == LN_FLOAT) {
            let s = c_bytes(lv_cstr(r, a0));
            match parse_c_double(s) {
                Some((v, _, false)) => v,
                _ => return true,
            }
        } else {
            arg!(0)
        };
        let computed = match ln {
            LN_INTEGER => x.round(),
            LN_ABS => x.abs(),
            LN_SQRT => x.sqrt(),
            LN_SIN => x.sin(),
            LN_COS => x.cos(),
            LN_ATAN => x.atan(),
            LN_TAN => x.tan(),
            LN_LOG => x.ln(),
            LN_EXP => x.exp(),
            _ => x,
        };
        *result = lv_num(computed);
        if ln == LN_FLOAT {
            *result = lv_float(lv_numeric(*result));
        }
        if !lv_numeric(*result).is_finite() {
            lv_script_fail(r, c"invalid math result".as_ptr());
        }
        return true;
    }
    if ln == LN_POWER {
        arity!(2);
        *result = lv_binary(r, c"^".as_ptr(), *args, *args.add(1));
        return true;
    }
    if ln == LN_BITOR || ln == LN_BITAND || ln == LN_BITXOR {
        arity!(2);
        let left = (lv_number(r, *args) as i64) as i32 as u32;
        let right = (lv_number(r, *args.add(1)) as i64) as i32 as u32;
        let out = if ln == LN_BITOR {
            left | right
        } else if ln == LN_BITAND {
            left & right
        } else {
            left ^ right
        };
        *result = lv_num(f64::from(out));
        return true;
    }
    if ln == LN_BITNOT {
        arity!(1);
        let val = !((lv_number(r, *args) as i64) as i32 as u32);
        *result = lv_num(f64::from(val));
        return true;
    }
    if ln == LN_MIN || ln == LN_MAX {
        let is_list = argc == 1 && lv_type(*args) == LV_LIST;
        let count = if is_list { lv_count(r, *args) } else { argc };
        if count == 0 {
            *result = lv_num(0.0);
            return true;
        }
        *result = if is_list { lv_at(r, *args, 1) } else { *args };
        let op_id = if ln == LN_MIN { LB_BIN_LT } else { LB_BIN_GT };
        for i in 1..count {
            let value = if is_list {
                lv_at(r, *args, i + 1)
            } else {
                *args.add(i as usize)
            };
            let cmp = binary_guarded(r, op_id, value, *result);
            if lv_truth(r, cmp) {
                *result = value;
            }
        }
        return true;
    }
    if ln == LN_STRING {
        arity!(1);
        *result = string_value(r, *args);
        return true;
    }
    if ln == LN_NUMTOCHAR {
        arity!(1);
        let s = [lv_integer(r, *args) as u8, 0];
        *result = lv_bytes(r, s.as_ptr() as *const c_void, 1);
        return true;
    }
    if ln == LN_CHARTONUM {
        arity!(1);
        let a0 = *args;
        let c = if string_length(r, a0) != 0 {
            text_next(r, a0, 0).0
        } else {
            0
        };
        let out = match text_scalar_byte(c) {
            Some(byte) => u32::from(byte),
            None => c,
        };
        *result = lv_num(f64::from(out));
        return true;
    }
    if ln == LN_OBJECTP {
        arity!(1);
        let ty = lv_type(*args);
        let is_obj = ty == LV_WINDOW
            || ty == LV_FILE
            || ty == LV_INSTANCE
            || ty == LV_SCRIPT
            || ty == LV_XTRA
            || ty == LV_SOUND
            || (dg_p_d10(&(*r).profile) && (ty == LV_MEMBER || ty == LV_IMAGE))
            || (dg_p_d85(&(*r).profile) && (ty == LV_LIST || ty == LV_PROPLIST));
        *result = lv_num(f64::from(u8::from(is_obj)));
        return true;
    }
    if ln == LN_LISTP || ln == LN_STRINGP || ln == LN_SYMBOLP || ln == LN_FLOATP {
        arity!(1);
        let a0 = *args;
        let ty = lv_type(a0);
        let hit = if ln == LN_LISTP {
            ty == LV_LIST || ty == LV_PROPLIST || ty == LV_BYTES
        } else if ln == LN_STRINGP {
            ty == LV_STRING
        } else if ln == LN_SYMBOLP {
            ty == LV_SYMBOL
        } else {
            ty == LV_NUMBER && lv_is_float(a0)
        };
        *result = lv_num(f64::from(u8::from(hit)));
        return true;
    }
    if ln == LN_ILK {
        if argc != 1 && argc != 2 {
            lv_fail(r, c"ilk argument count".as_ptr());
            return true;
        }
        let a0 = *args;
        let kind: &core::ffi::CStr = match lv_type(a0) {
            LV_NUMBER => {
                if lv_is_float(a0) {
                    c"float"
                } else {
                    c"integer"
                }
            }
            LV_STRING => c"string",
            LV_SYMBOL => c"symbol",
            LV_LIST => {
                let o = object(r, a0);
                if !o.is_null() && (*o).geometry == 2 {
                    c"point"
                } else if !o.is_null() && (*o).geometry == 4 {
                    c"rect"
                } else {
                    c"list"
                }
            }
            LV_PROPLIST => c"proplist",
            LV_BYTES => c"list",
            LV_FILE | LV_INSTANCE | LV_SCRIPT | LV_XTRA => c"object",
            LV_SOUND => c"sound",
            LV_MEMBER | LV_FIELD => c"member",
            LV_IMAGE => c"image",
            _ => c"void",
        };
        if argc == 2 {
            let ty_str = lv_cstr(r, *args.add(1));
            let matched = equal_text(kind.as_ptr(), ty_str)
                || (equal_text_bytes(ty_str, b"number") && lv_type(a0) == LV_NUMBER)
                || (equal_text_bytes(ty_str, b"list")
                    && (lv_type(a0) == LV_LIST || lv_type(a0) == LV_PROPLIST))
                || (equal_text_bytes(ty_str, b"linearlist")
                    && lv_type(a0) == LV_LIST
                    && kind.to_bytes() == b"list");
            *result = lv_num(f64::from(u8::from(matched)));
        } else {
            *result = lv_text(r, kind.as_ptr(), true);
        }
        return true;
    }
    if ln == LN_VOIDP {
        arity!(1);
        *result = lv_num(f64::from(u8::from(lv_type(*args) == LV_VOID)));
        return true;
    }
    if ln == LN_INTEGERP {
        arity!(1);
        let a0 = *args;
        *result = lv_num(f64::from(u8::from(
            lv_type(a0) == LV_NUMBER && !lv_is_float(a0),
        )));
        return true;
    }
    if ln == LN_CHARS {
        arity!(3);
        *result = lv_chunk(r, c"char".as_ptr(), *args, *args.add(1), *args.add(2));
        return true;
    }
    if ln == LN_SET_COLOR_PROP && argc == 3 {
        let owner = *args;
        let prop = lv_cstr(r, *args.add(1));
        let val = *args.add(2);
        if lv_type(owner) == LV_COLOR {
            *result = set_color_property(r, owner, prop, val);
            return true;
        }
        lv_set(r, ptr::null_mut(), prop, owner, val);
        *result = owner;
        return true;
    }
    if ln == LN_HEXSTRING && argc == 1 && lv_type(*args) == LV_COLOR {
        let rgb = lv_id(color_snapshot(r, *args)) as u32;
        let mut hex = [0 as c_char; 10];
        let mut w = CBufWriter::new(c_char_buf_as_u8_mut(hex.as_mut_ptr(), hex.len()));
        let _ = write!(w, "#{rgb:06X}");
        w.finish();
        *result = lv_text(r, hex.as_ptr(), false);
        return true;
    }
    if ln == LN_OFFSET {
        if argc == 3 {
            let a0 = *args;
            if lv_type(a0) != LV_LIST || lv_count(r, a0) != 4 {
                lv_fail(r, c"offset requires rectangle".as_ptr());
                return true;
            }
            let h = arg!(1);
            let v = arg!(2);
            *result = lv_rect(
                r,
                lv_number(r, lv_at(r, a0, 1)) + h,
                lv_number(r, lv_at(r, a0, 2)) + v,
                lv_number(r, lv_at(r, a0, 3)) + h,
                lv_number(r, lv_at(r, a0, 4)) + v,
            );
            return true;
        }
        arity!(2);
        *result = lv_num(f64::from(text_find(r, *args.add(1), *args, false)));
        return true;
    }
    if ln == LN_MAP
        && argc == 3
        && lv_type(*args) == LV_LIST
        && lv_type(*args.add(1)) == LV_LIST
        && lv_type(*args.add(2)) == LV_LIST
        && lv_count(r, *args.add(1)) == 4
        && lv_count(r, *args.add(2)) == 4
    {
        let a0 = *args;
        let a1 = *args.add(1);
        let a2 = *args.add(2);
        let n = lv_count(r, a0);
        if n == 2 || n == 4 {
            let sl = lv_number(r, lv_at(r, a1, 1));
            let st = lv_number(r, lv_at(r, a1, 2));
            let sr = lv_number(r, lv_at(r, a1, 3));
            let sb = lv_number(r, lv_at(r, a1, 4));
            let dl = lv_number(r, lv_at(r, a2, 1));
            let dt = lv_number(r, lv_at(r, a2, 2));
            let dr = lv_number(r, lv_at(r, a2, 3));
            let db = lv_number(r, lv_at(r, a2, 4));
            let sw = sr - sl;
            let sh = sb - st;
            let dw = dr - dl;
            let dh = db - dt;
            let x0 = lv_number(r, lv_at(r, a0, 1));
            let y0 = lv_number(r, lv_at(r, a0, 2));
            let mx0 = if sw != 0.0 { dl + (x0 - sl) * dw / sw } else { dl };
            let my0 = if sh != 0.0 { dt + (y0 - st) * dh / sh } else { dt };
            if n == 2 {
                *result = lv_point(r, (mx0 + 0.5).floor(), (my0 + 0.5).floor());
            } else {
                let x1 = lv_number(r, lv_at(r, a0, 3));
                let y1 = lv_number(r, lv_at(r, a0, 4));
                let mx1 = if sw != 0.0 { dl + (x1 - sl) * dw / sw } else { dl };
                let my1 = if sh != 0.0 { dt + (y1 - st) * dh / sh } else { dt };
                *result = lv_rect(
                    r,
                    (mx0 + 0.5).floor(),
                    (my0 + 0.5).floor(),
                    (mx1 + 0.5).floor(),
                    (my1 + 0.5).floor(),
                );
            }
            return true;
        }
    }
    if ln == LN_VALUE {
        arity!(1);
        let source = if lv_type(*args) == LV_FIELD {
            lv_get(r, ptr::null_mut(), c"text".as_ptr(), *args)
        } else {
            *args
        };
        if lv_type(source) != LV_STRING {
            *result = source;
            return true;
        }
        let mut text = lv_cstr(r, source);
        while c_isspace(*text as u8) {
            text = text.add(1);
        }
        if *text == 0 {
            *result = lv_num(0.0);
            return true;
        }
        let mut end = text;
        let first_ch = *end as u8;
        if first_ch.is_ascii_alphabetic() || first_ch == b'_' {
            while (*end as u8).is_ascii_alphanumeric() || *end as u8 == b'_' {
                end = end.add(1);
            }
        }
        if end != text && *end == 0 {
            let mut val: lv_t = 0;
            if declared_slot(r, text, &mut val, false) {
                *result = val;
                return true;
            }
        }
        let global = lv_global_id(r, text);
        *result = if global >= 0 {
            (*r).globals[global as usize]
        } else {
            lv_literal(r, text)
        };
        return true;
    }
    if ln == LN_DO {
        arity!(1);
        if data_assignment(r, lv_cstr(r, *args)) {
            return true;
        }
        return builtin_service(r, name, argc, args, result, yld);
    }
    if ln == LN_FRAMESTOHMS {
        arity!(4);
        let mut frames = lv_number(r, *args);
        let mut tempo = lv_number(r, *args.add(1));
        if tempo <= 0.0 {
            tempo = 1.0;
        }
        let negative = frames < 0.0;
        let fractional = lv_truth(r, *args.add(3));
        if negative {
            frames = -frames;
        }
        let seconds = frames / tempo;
        let whole = seconds.floor() as i64;
        let part = if fractional {
            ((seconds - whole as f64) * 100.0 + 0.5).floor() as i64 % 100
        } else {
            (frames - whole as f64 * tempo + 0.5).floor() as i64
        };
        let mut text = [0 as c_char; 40];
        let mut w = CBufWriter::new(c_char_buf_as_u8_mut(text.as_mut_ptr(), text.len()));
        let _ = write!(
            w,
            "{}{:02}:{:02}:{:02}.{:02}{}",
            if negative { '-' } else { ' ' },
            whole / 3600,
            (whole / 60) % 60,
            whole % 60,
            part,
            if lv_truth(r, *args.add(2)) { 'd' } else { ' ' },
        );
        w.finish();
        *result = lv_text(r, text.as_ptr(), false);
        return true;
    }
    if ln == LN_HMSTOFRAMES {
        arity!(4);
        let mut text = lv_cstr(r, *args);
        let tempo = lv_number(r, *args.add(1));
        let mut negative = false;
        while *text as u8 == b' ' || *text as u8 == b'-' {
            if *text as u8 == b'-' {
                negative = true;
            }
            text = text.add(1);
        }
        let mut field = [0i64; 4];
        let mut n = 0usize;
        while *text != 0 && n < 4 {
            let ch = *text as u8;
            if ch.is_ascii_digit() {
                field[n] = field[n].wrapping_mul(10).wrapping_add(i64::from(ch - b'0'));
            } else if ch == b':' || ch == b'.' {
                n += 1;
            } else {
                break;
            }
            text = text.add(1);
        }
        let frames = (field[0] * 3600 + field[1] * 60 + field[2]) as f64 * tempo
            + if lv_truth(r, *args.add(3)) {
                field[3] as f64 * tempo / 100.0
            } else {
                field[3] as f64
            };
        let signed = if negative { -frames } else { frames };
        *result = lv_num(f64::from((signed + 0.5).floor() as i32));
        return true;
    }
    if ln == LN_SYMBOL {
        arity!(1);
        let text = c_bytes(lv_cstr(r, *args));
        let mut n = 0usize;
        if text.len() >= 2 {
            while n < text.len() && (text[n].is_ascii_alphanumeric() || text[n] == b'_') {
                n += 1;
            }
        } else {
            n = if text.first() == Some(&b' ') {
                0
            } else {
                text.len()
            };
        }
        let mut sym_name = [0 as c_char; 256];
        if n >= sym_name.len() {
            n = sym_name.len() - 1;
        }
        if n > 0 {
            ptr::copy_nonoverlapping(text.as_ptr(), sym_name.as_mut_ptr() as *mut u8, n);
        }
        sym_name[n] = 0;
        *result = lv_text(r, sym_name.as_ptr(), true);
        return true;
    }

    builtin_service(r, name, argc, args, result, yld)
}

// ---------------------------------------------------------------------------
// Selectors (`do`) & method/handler invocation
// ---------------------------------------------------------------------------

unsafe fn selector_identifier(
    cursor: &mut *const c_char,
    out: *mut c_char,
    capacity: usize,
) -> bool {
    let mut p = *cursor;
    let first = *p as u8;
    if !first.is_ascii_alphabetic() && first != b'_' {
        return false;
    }
    let mut length = 0usize;
    while (*p as u8).is_ascii_alphanumeric() || *p as u8 == b'_' {
        if length + 1 >= capacity {
            return false;
        }
        *out.add(length) = fold_char(*p as u8) as c_char;
        length += 1;
        p = p.add(1);
    }
    *out.add(length) = 0;
    *cursor = p;
    true
}

unsafe fn native_selector(
    r: *mut lv_runtime_t,
    mut source: *const c_char,
    name: *mut c_char,
    capacity: usize,
    receiver: &mut lv_t,
    argc: &mut u32,
    args: *mut lv_t,
) -> bool {
    while c_isspace(*source as u8) {
        source = source.add(1);
    }
    if !selector_identifier(&mut source, name, capacity) {
        return false;
    }
    if *source as u8 == b'.' {
        if !declared_slot(r, name, receiver, false) {
            return false;
        }
        source = source.add(1);
        if !selector_identifier(&mut source, name, capacity) {
            return false;
        }
    }
    if equal_text_bytes(name, b"do") {
        return false;
    }
    while c_isspace(*source as u8) {
        source = source.add(1);
    }
    let parens = *source as u8 == b'(';
    if parens {
        source = source.add(1);
    } else if *source != 0 {
        let ch = *source as u8;
        if !ch.is_ascii_alphanumeric() && !matches!(ch, b'_' | b'#' | b'"' | b'[' | b'+' | b'-' | b'.')
        {
            return false;
        }
    }
    while c_isspace(*source as u8) {
        source = source.add(1);
    }
    *argc = 0;
    if *source == 0 && !parens {
        return true;
    }
    if *source as u8 == b')' && parens {
        source = source.add(1);
        while c_isspace(*source as u8) {
            source = source.add(1);
        }
        return *source == 0;
    }
    loop {
        if *argc == LV_LOCALS {
            return false;
        }
        let start = source;
        let mut paren_depth = 0u32;
        let mut brackets = 0u32;
        let mut quoted = false;
        while *source != 0 {
            let c = *source as u8;
            if c == b'"' {
                quoted = !quoted;
            }
            if !quoted {
                if c == b'[' {
                    brackets += 1;
                } else if c == b']' {
                    if brackets == 0 {
                        return false;
                    }
                    brackets -= 1;
                } else if brackets == 0 && c == b'(' {
                    paren_depth += 1;
                } else if brackets == 0 && c == b')' && paren_depth > 0 {
                    paren_depth -= 1;
                } else if brackets == 0 && paren_depth == 0 && (c == b',' || c == b')') {
                    break;
                }
            }
            source = source.add(1);
        }
        if quoted || brackets != 0 {
            return false;
        }
        let mut end = source;
        while end > start && c_isspace(*end.sub(1) as u8) {
            end = end.sub(1);
        }
        if end <= start {
            return false;
        }
        let arg_len = end.offset_from(start) as usize;
        if arg_len >= 512 {
            return false;
        }
        let mut argument = [0 as c_char; 512];
        ptr::copy_nonoverlapping(start as *const u8, argument.as_mut_ptr() as *mut u8, arg_len);
        argument[arg_len] = 0;
        let mut value: lv_t = 0;
        // A dynamic handler selector can pass a symbol converted to text.
        // Keep this a literal grammar, without evaluating arbitrary expressions.
        let bytes = c_bytes(argument.as_ptr());
        let symbol = bytes.strip_suffix(b")").and_then(|b| {
            let (prefix, name) = b.split_at_checked(8)?;
            (prefix.eq_ignore_ascii_case(b"string(#") && !name.is_empty()
                && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_'))
                .then_some(name)
        });
        if let Some(name) = symbol {
            value = lv_bytes(r, name.as_ptr().cast(), name.len() as u32);
        } else if !declared_slot(r, argument.as_ptr(), &mut value, false) {
            value = lv_literal(r, argument.as_ptr());
            if lv_type(value) == LV_VOID && !equal_text_bytes(argument.as_ptr(), b"void") {
                return false;
            }
        }
        *args.add(*argc as usize) = value;
        *argc += 1;
        if *source as u8 == b',' {
            source = source.add(1);
            while c_isspace(*source as u8) {
                source = source.add(1);
            }
            continue;
        }
        if parens {
            if *source as u8 != b')' {
                return false;
            }
            source = source.add(1);
        }
        while c_isspace(*source as u8) {
            source = source.add(1);
        }
        return *source == 0;
    }
}

#[inline(never)]
unsafe fn invoke_do(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    source: lv_t,
    expression: bool,
    flow: &mut lv_flow_t,
) -> bool {
    let mut target = [0 as c_char; 128];
    let mut receiver: lv_t = 0;
    let mut values = [0 as lv_t; LV_LOCALS as usize];
    let mut count = 0u32;
    if !native_selector(
        r,
        lv_cstr(r, source),
        target.as_mut_ptr(),
        target.len(),
        &mut receiver,
        &mut count,
        values.as_mut_ptr(),
    ) {
        return false;
    }
    *flow = if lv_type(receiver) != LV_VOID {
        if expression {
            lv_invoke_method_expr(r, f, target.as_ptr(), receiver, count, values.as_ptr())
        } else {
            lv_invoke_method(r, f, target.as_ptr(), receiver, count, values.as_ptr())
        }
    } else {
        invoke(r, f, target.as_ptr(), count, values.as_ptr(), expression, false)
    };
    true
}

#[inline(never)]
unsafe fn invoke_file(
    r: *mut lv_runtime_t,
    receiver: lv_t,
    argc: u32,
    args: *const lv_t,
    expression: bool,
) -> lv_flow_t {
    let mut arguments = [0 as lv_t; LV_LOCALS as usize + 1];
    let mut value: lv_t = 0;
    let mut yld = false;
    if argc > LV_LOCALS {
        lv_fail(r, c"file call arguments".as_ptr());
        return LV_RETURN;
    }
    arguments[0] = receiver;
    if argc > 0 {
        ptr::copy_nonoverlapping(args, arguments.as_mut_ptr().add(1), argc as usize);
    }
    let handled = match (*r).services.call {
        Some(call_fn) => call_fn(
            r,
            c"file_method".as_ptr(),
            argc + 1,
            arguments.as_ptr(),
            &mut value,
            &mut yld,
        ),
        None => false,
    };
    if !handled {
        lv_fail(r, c"missing file service".as_ptr());
    }
    (*r).result = value;
    if !expression && lv_type(value) != LV_VOID {
        (*r).the_result = value;
    }
    if yld { LV_YIELD } else { LV_CONTINUE }
}

#[inline(never)]
unsafe fn unimplemented_call(r: *mut lv_runtime_t, name: *const c_char) {
    let mut message = [0 as c_char; 100];
    let mut w = CBufWriter::new(c_char_buf_as_u8_mut(message.as_mut_ptr(), message.len()));
    w.push_bytes(b"unimplemented call: ");
    w.push_bytes(c_bytes(name));
    w.finish();
    lv_script_fail(r, message.as_ptr());
}

// The DirectMedia sprite is the explicit receiver even if the calling
// behavior defines a method of the same name. The local-call fast path
// and the normal name lookup must agree on when to try the host first.
unsafe fn explicit_service(name: *const c_char, argc: u32, args: *const lv_t) -> bool {
    argc != 0 && (matches!(lv_type(*args), LV_XTRA | LV_FILE)
        || (argc == 2 && lv_type(*args) == LV_SPRITE
            && crate::c_helpers::cstr_eq_ci(name, b"setvolume")))
}

unsafe fn invoke(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: u32,
    args: *const lv_t,
    expression: bool,
    pooled: bool,
) -> lv_flow_t {
    crate::diagnostics::feature(|| {
        format!(
            "call/{}/{}",
            crate::diagnostics::handler_id(f),
            crate::diagnostics::name(name)
        )
    });
    let ln = local_name_id(r, name);
    if (*r).aborted {
        return LV_CONTINUE;
    }
    if ln == LN_DO && argc == 1 && lv_type(*args) == LV_STRING {
        let mut flow: lv_flow_t = LV_CONTINUE;
        if invoke_do(r, f, *args, expression, &mut flow) {
            return flow;
        }
    }
    if dg_p_d10(&(*r).profile)
        && ln == LN_CALL
        && argc >= 2
        && (lv_type(*args) == LV_SYMBOL || lv_type(*args) == LV_STRING)
    {
        let target = lv_cstr(r, *args);
        let receivers = *args.add(1);
        let is_list = lv_type(receivers) == LV_LIST;
        let is_prop = lv_type(receivers) == LV_PROPLIST;
        let count = if is_list || is_prop {
            lv_count(r, receivers)
        } else {
            1
        };
        let mut flow: lv_flow_t = LV_CONTINUE;
        for i in (1..=count).rev() {
            let receiver = if is_list {
                lv_at(r, receivers, i)
            } else if is_prop {
                lv_at(r, receivers, i * 2)
            } else {
                receivers
            };
            let mut context = receiver;
            let mut owner: *const lv_movie_t = ptr::null();
            if lv_type(receiver) != LV_INSTANCE && lv_type(receiver) != LV_SCRIPT {
                continue;
            }
            if resolve_method(r, f, &mut context, target, &mut owner).is_null() {
                continue;
            }
            flow = if expression {
                lv_invoke_method_expr(r, f, target, receiver, argc - 2, args.add(2))
            } else {
                lv_invoke_method(r, f, target, receiver, argc - 2, args.add(2))
            };
            if (*r).failed {
                break;
            }
        }
        return flow;
    }
    if argc != 0 && (lv_type(*args) == LV_INSTANCE || lv_type(*args) == LV_SCRIPT) {
        let mut owner: *const lv_movie_t = ptr::null();
        let mut context = *args;
        if ln == LN_NEW || !resolve_method(r, f, &mut context, name, &mut owner).is_null() {
            return if expression {
                lv_invoke_method_expr(r, f, name, *args, argc - 1, args.add(1))
            } else {
                lv_invoke_method(r, f, name, *args, argc - 1, args.add(1))
            };
        }
    }
    let mut is_member_new = false;
    if ln == LN_NEW && (argc == 1 || argc == 2) && lv_type(*args) == LV_SYMBOL {
        let kind = lv_cstr(r, *args);
        if equal_text_bytes(kind, b"bitmap")
            || equal_text_bytes(kind, b"field")
            || equal_text_bytes(kind, b"text")
            || equal_text_bytes(kind, b"font")
            || equal_text_bytes(kind, b"sound")
            || equal_text_bytes(kind, b"vectorshape")
            || equal_text_bytes(kind, b"shape")
        {
            is_member_new = argc == 1
                || lv_type(*args.add(1)) == LV_CASTLIB
                || lv_type(*args.add(1)) == LV_MEMBER;
        }
    }
    if (argc == 1 && lv_type(*args) == LV_CASTLIB && ln == LN_SAVE)
        || (argc == 2 && lv_type(*args.add(1)) == LV_CASTLIB && ln == LN_NEW)
        || is_member_new
    {
        let mut result: lv_t = 0;
        let mut yld = false;
        if !builtin(r, name, argc, args, &mut result, &mut yld) {
            lv_fail(r, c"missing mutable cast service".as_ptr());
        }
        (*r).result = result;
        return if yld { LV_YIELD } else { LV_CONTINUE };
    }
    if ln == LN_NEW
        && argc != 0
        && matches!(
            lv_type(*args),
            LV_STRING | LV_SYMBOL | LV_NUMBER | LV_MEMBER
        )
    {
        let mut script = *args;
        if lv_type(script) != LV_SCRIPT {
            script = lv_reference(r, c"script".as_ptr(), script, 0);
        }
        return if expression {
            lv_invoke_method_expr(r, f, name, script, argc - 1, args.add(1))
        } else {
            lv_invoke_method(r, f, name, script, argc - 1, args.add(1))
        };
    }
    if ln == LN_NEW && argc != 0 && lv_type(*args) == LV_XTRA {
        let mut result: lv_t = 0;
        let mut yld = false;
        if !builtin(r, name, argc, args, &mut result, &mut yld) {
            lv_fail(r, c"missing Xtra constructor service".as_ptr());
        }
        (*r).result = result;
        return if yld { LV_YIELD } else { LV_CONTINUE };
    }
    if explicit_service(name, argc, args) {
        let mut result: lv_t = 0;
        let mut yld = false;
        if builtin(r, name, argc, args, &mut result, &mut yld) {
            (*r).result = result;
            return if yld { LV_YIELD } else { LV_CONTINUE };
        }
    }
    if lv_type((*f).self_) == LV_SCRIPT || lv_type((*f).self_) == LV_INSTANCE {
        let mut owner: *const lv_movie_t = ptr::null();
        let mut context = (*f).self_;
        let method = resolve_method(r, f, &mut context, name, &mut owner);
        if !method.is_null() {
            if push(r, owner, method, argc, args) {
                let child = &mut (*r).frames[((*r).depth - 1) as usize];
                child.self_ = context;
                child.expression = expression;
            }
            return LV_CALL;
        }
    }

    if dg_p_d10(&(*r).profile) {
        if let Some(resolve) = (*r).services.resolve {
            let mut scope = ptr::null();
            let handler = resolve(r, lv_make(LV_WINDOW, 0), name, &mut scope);
            if !handler.is_null() {
                if push(r, scope, handler, argc, args) {
                    (*r).frames[((*r).depth - 1) as usize].expression = expression;
                }
                return LV_CALL;
            }
        }
    }

    let self_void = lv_type((*f).self_) == LV_VOID;
    let mut cache: *mut lv_call_cache_t = ptr::null_mut();
    let mut handler: *const lv_handler_t = ptr::null();
    let mut movie: *const lv_movie_t = (*f).movie;
    let mut skip_lookup = false;

    if pooled && !(*f).handler.is_null() {
        let hash = (((name as usize) >> 2) as u32).wrapping_mul(2654435761)
            ^ ((((*f).handler as usize) >> 4) as u32).wrapping_mul(40503);
        cache = (*r)
            .call_cache
            .as_mut_ptr()
            .add((hash % LV_CALL_SLOTS) as usize);
        if (*cache).valid != 0
            && (*cache).name == name
            && (*cache).caller == (*f).handler
            && (*cache).self_void == u8::from(self_void)
            && (*cache).generation == (*r).call_generation
        {
            if !(*cache).handler.is_null() {
                if push(r, (*cache).owner, (*cache).handler, argc, args) {
                    (*r).frames[((*r).depth - 1) as usize].expression = expression;
                }
                return LV_CALL;
            }
            skip_lookup = true;
        }
    }

    if !skip_lookup {
        if self_void && !(*f).handler.is_null() && !(*f).movie.is_null() {
            let cast = if !(*(*f).handler).cast.is_null() {
                (*(*f).handler).cast
            } else {
                EMPTY_CSTR
            };
            handler = lv_scan((*f).movie, name, u32::from((*(*f).handler).member), cast);
        }
        if handler.is_null() {
            handler = lv_find(r, (*f).movie, name, 0);
        }
        if handler.is_null() && !(*r).current.is_null() && (*r).current != (*f).movie {
            movie = (*r).current;
            handler = lv_find(r, movie, name, 0);
        }
        for i in 0..(*r).shared_count as usize {
            if !handler.is_null() {
                break;
            }
            movie = (*r).shared[i];
            handler = lv_find(r, movie, name, 0);
        }
        if !cache.is_null() {
            (*cache).valid = 1;
            (*cache).name = name;
            (*cache).caller = (*f).handler;
            (*cache).self_void = u8::from(self_void);
            (*cache).generation = (*r).call_generation;
            (*cache).owner = movie;
            (*cache).handler = handler;
        }
        if !handler.is_null() {
            if push(r, movie, handler, argc, args) {
                (*r).frames[((*r).depth - 1) as usize].expression = expression;
            }
            return LV_CALL;
        }
    }

    let mut result: lv_t = 0;
    let mut yld = false;
    if builtin(r, name, argc, args, &mut result, &mut yld) {
        (*r).result = result;
        return if yld { LV_YIELD } else { LV_CONTINUE };
    }
    let mut receiver: lv_t = 0;
    if !(*(*f).handler).local_names.is_null() {
        for i in 0..(*(*f).handler).locals as usize {
            if equal_text(*(*(*f).handler).local_names.add(i), name) {
                receiver = *(*f).locals.add(i);
            }
        }
    }
    let global = lv_global_id(r, name);
    if lv_type(receiver) == LV_VOID && global >= 0 {
        receiver = (*r).globals[global as usize];
    }
    if lv_type(receiver) == LV_FILE {
        return invoke_file(r, receiver, argc, args, expression);
    }
    unimplemented_call(r, name);
    (*r).result = result;
    if yld { LV_YIELD } else { LV_CONTINUE }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_invoke(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> lv_flow_t {
    invoke(r, f, name, argc, args, false, false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_invoke_expr(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> lv_flow_t {
    invoke(r, f, name, argc, args, true, false)
}

unsafe fn resolve_direct_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    receiver: lv_t,
    name: *const c_char,
    movie: *mut *const lv_movie_t,
) -> *const lv_handler_t {
    let mut script = receiver;
    if lv_type(receiver) == LV_INSTANCE {
        let o = object(r, receiver);
        if o.is_null() {
            return ptr::null();
        }
        script = lv_make(LV_SCRIPT, (*o).script);
    }
    if lv_type(script) != LV_SCRIPT && lv_type(script) != LV_MEMBER {
        return ptr::null();
    }
    if let Some(res_fn) = (*r).services.resolve {
        return res_fn(r, script, name, movie);
    }
    let mut candidates: [*const lv_movie_t; LV_SHARED as usize + 2] =
        [ptr::null(); LV_SHARED as usize + 2];
    candidates[0] = if !f.is_null() { (*f).movie } else { ptr::null() };
    candidates[1] = (*r).current;
    let shared_n = ((*r).shared_count as usize).min(LV_SHARED as usize);
    for i in 0..shared_n {
        candidates[i + 2] = (*r).shared[i];
    }
    for &cand in &candidates {
        if cand.is_null() {
            continue;
        }
        for i in 0..(*cand).count as usize {
            let h = (*cand).handlers.add(i);
            if equal_text(name, (*h).name) && lv_id(script_identity(r, cand, h)) == lv_id(script) {
                *movie = cand;
                return h;
            }
        }
    }
    ptr::null()
}

unsafe fn resolve_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    context: &mut lv_t,
    name: *const c_char,
    movie: *mut *const lv_movie_t,
) -> *const lv_handler_t {
    let mut receiver = *context;
    for _ in 0..LV_OBJECTS {
        let handler = resolve_direct_method(r, f, receiver, name, movie);
        if !handler.is_null() {
            *context = receiver;
            return handler;
        }
        if lv_type(receiver) != LV_INSTANCE {
            return ptr::null();
        }
        let index = named_property_index(r, receiver, c"ancestor".as_ptr());
        if index == 0 {
            return ptr::null();
        }
        receiver = lv_at(r, receiver, index);
    }
    lv_fail(r, c"cyclic script ancestor chain".as_ptr());
    ptr::null()
}

unsafe fn push_method(
    r: *mut lv_runtime_t,
    movie: *const lv_movie_t,
    handler: *const lv_handler_t,
    receiver: lv_t,
    argc: u32,
    args: *const lv_t,
    expression: bool,
) -> bool {
    if argc >= LV_LOCALS {
        lv_fail(r, c"method argument budget".as_ptr());
        return false;
    }
    if !push_with(r, movie, handler, Some(receiver), argc, args) {
        return false;
    }
    let child = &mut (*r).frames[((*r).depth - 1) as usize];
    child.self_ = receiver;
    child.expression = expression;
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_start_method(
    r: *mut lv_runtime_t,
    receiver: lv_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> bool {
    let mut movie: *const lv_movie_t = ptr::null();
    let f = if (*r).depth != 0 {
        (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize)
    } else {
        ptr::null_mut()
    };
    let mut context = receiver;
    let handler = resolve_method(r, f, &mut context, name, &mut movie);
    if handler.is_null() || !push_method(r, movie, handler, receiver, argc, args, false) {
        return false;
    }
    (*r).frames[((*r).depth - 1) as usize].self_ = context;
    true
}

#[inline(never)]
unsafe fn method_builtin(
    r: *mut lv_runtime_t,
    name: *const c_char,
    receiver: lv_t,
    argc: u32,
    args: *const lv_t,
    expression: bool,
) -> lv_flow_t {
    let mut arguments = [0 as lv_t; LV_LOCALS as usize + 1];
    let mut result: lv_t = 0;
    if argc > LV_LOCALS {
        lv_fail(r, c"method argument budget".as_ptr());
        return LV_RETURN;
    }
    arguments[0] = receiver;
    if argc > 0 {
        ptr::copy_nonoverlapping(args, arguments.as_mut_ptr().add(1), argc as usize);
    }
    let mut yld = false;
    if builtin(r, name, argc + 1, arguments.as_ptr(), &mut result, &mut yld) {
        (*r).result = result;
        if !expression && lv_type(result) != LV_VOID {
            (*r).the_result = result;
        }
        return if yld { LV_YIELD } else { LV_CONTINUE };
    }
    let mut message = [0 as c_char; 100];
    let mut w = CBufWriter::new(c_char_buf_as_u8_mut(message.as_mut_ptr(), message.len()));
    w.push_bytes(b"unimplemented method: ");
    w.push_bytes(c_bytes(name));
    let _ = write!(w, " (receiver {})", lv_type(receiver));
    w.finish();
    lv_script_fail(r, message.as_ptr());
    LV_RETURN
}

unsafe fn invoke_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    mut receiver: lv_t,
    argc: u32,
    args: *const lv_t,
    expression: bool,
    contiguous: *const lv_t,
) -> lv_flow_t {
    crate::diagnostics::feature(|| {
        format!(
            "method/{}/{}",
            crate::diagnostics::handler_id(f),
            crate::diagnostics::name(name)
        )
    });
    if (*r).aborted {
        return LV_CONTINUE;
    }
    if lv_type(receiver) == LV_SCRIPT && equal_text_bytes(name, b"new") {
        receiver = lv_instance(r, receiver);
        if (*r).failed {
            return LV_RETURN;
        }
    }
    if dg_p_d10(&(*r).profile)
        && lv_type(receiver) == LV_SCRIPT
        && equal_text_bytes(name, b"rawnew")
        && argc == 0
    {
        (*r).result = lv_instance(r, receiver);
        if !expression {
            (*r).the_result = (*r).result;
        }
        return LV_CONTINUE;
    }
    let mut movie: *const lv_movie_t = ptr::null();
    let mut context = receiver;
    let handler = resolve_method(r, f, &mut context, name, &mut movie);
    if !handler.is_null() {
        if !push_method(r, movie, handler, receiver, argc, args, expression) {
            return LV_RETURN;
        }
        (*r).frames[((*r).depth - 1) as usize].self_ = context;
        return LV_CALL;
    }
    if lv_type(receiver) == LV_INSTANCE && equal_text_bytes(name, b"new") {
        (*r).result = receiver;
        return LV_CONTINUE;
    }
    if dg_p_d10(&(*r).profile)
        && equal_text_bytes(name, b"handler")
        && argc == 1
        && (lv_type(*args) == LV_SYMBOL || lv_type(*args) == LV_STRING)
        && (lv_type(receiver) == LV_INSTANCE || lv_type(receiver) == LV_SCRIPT)
    {
        let mut probe_movie: *const lv_movie_t = ptr::null();
        let mut probe_context = receiver;
        let found = !resolve_method(r, f, &mut probe_context, lv_cstr(r, *args), &mut probe_movie)
            .is_null();
        (*r).result = lv_num(f64::from(u8::from(found)));
        if !expression {
            (*r).the_result = (*r).result;
        }
        return LV_CONTINUE;
    }
    if !contiguous.is_null() && *contiguous == receiver {
        let mut result: lv_t = 0;
        let mut yld = false;
        if builtin(r, name, argc + 1, contiguous, &mut result, &mut yld) {
            (*r).result = result;
            if !expression && lv_type(result) != LV_VOID {
                (*r).the_result = result;
            }
            return if yld { LV_YIELD } else { LV_CONTINUE };
        }
    }
    method_builtin(r, name, receiver, argc, args, expression)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_invoke_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    receiver: lv_t,
    argc: c_uint,
    args: *const lv_t,
) -> lv_flow_t {
    invoke_method(r, f, name, receiver, argc, args, false, ptr::null())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_invoke_method_expr(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    receiver: lv_t,
    argc: c_uint,
    args: *const lv_t,
) -> lv_flow_t {
    invoke_method(r, f, name, receiver, argc, args, true, ptr::null())
}

// ---------------------------------------------------------------------------
// Synchronous calls, execution loop, trace
// ---------------------------------------------------------------------------

#[inline]
unsafe fn lv_expression_steps(r: *const lv_runtime_t) -> u32 {
    if dg_p_d85(&(*r).profile) {
        1u32 << 22
    } else {
        65536
    }
}

unsafe fn returned(r: *mut lv_runtime_t, frame: *const lv_frame_t) {
    if !(*frame).expression && (dg_p_d10(&(*r).profile) || lv_type((*r).result) != LV_VOID) {
        (*r).the_result = (*r).result;
    }
    (*r).depth -= 1;
}

unsafe fn abort_run(r: *mut lv_runtime_t) -> bool {
    if !(*r).aborted {
        return false;
    }
    (*r).depth = 0;
    (*r).result = 0;
    true
}

unsafe fn invoke_builtin(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: u32,
    args: *const lv_t,
    expression: bool,
) -> lv_flow_t {
    if (*r).aborted {
        return LV_CONTINUE;
    }
    let mut result: lv_t = 0;
    let mut yld = false;
    if builtin(r, name, argc, args, &mut result, &mut yld) {
        (*r).result = result;
        return if yld { LV_YIELD } else { LV_CONTINUE };
    }
    invoke(r, f, name, argc, args, expression, false)
}

#[inline(always)]
pub(crate) unsafe fn should_collect(r: *const lv_runtime_t) -> bool {
    let allocs = (*r).allocations_since_gc;
    if allocs >= LV_OBJECTS / 2 {
        return true;
    }
    if (*r).object_count > LV_OBJECTS - 64 || (*r).heap_used > (LV_HEAP_BYTES * 7) / 8 {
        return allocs != 0;
    }
    if allocs >= 64
        && ((*r).object_count > LV_OBJECTS - 256 || (*r).heap_used > LV_HEAP_BYTES / 2)
    {
        return true;
    }
    false
}

struct RunBudget<'a> {
    remaining: &'a mut u32,
    count_steps: bool,
    check_gc: bool,
}

unsafe fn step_frame_budgeted(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    budget: Option<RunBudget<'_>>,
) -> lv_flow_t {
    if !(*(*f).handler).code.is_null() {
        lv_vm_run_frame(r, f, budget)
    } else if let Some(step_fn) = (*(*f).handler).step {
        step_fn(r, f)
    } else {
        lv_fail(r, c"missing handler step".as_ptr());
        LV_RETURN
    }
}

unsafe fn atomic_call(r: *mut lv_runtime_t, depth: u32, mut flow: lv_flow_t) -> lv_t {
    abort_run(r);
    if flow == LV_YIELD {
        lv_fail(r, c"yielding expression call".as_ptr());
    }
    let limit = lv_expression_steps(r);
    let mut rem = limit;
    while !(*r).failed && (*r).depth > depth && rem != 0 {
        rem -= 1;
        let child = (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize);
        flow = step_frame_budgeted(
            r,
            child,
            Some(RunBudget {
                remaining: &mut rem,
                count_steps: false,
                check_gc: false,
            }),
        );
        if abort_run(r) {
            break;
        }
        if flow == LV_RETURN {
            returned(r, child);
        } else if flow == LV_YIELD {
            lv_fail(r, c"yielding expression handler".as_ptr());
        }
    }
    if (*r).depth > depth {
        lv_fail(r, c"expression call budget exceeded".as_ptr());
    }
    (*r).atomic_depth -= 1;
    (*r).result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_call_builtin(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> lv_t {
    let depth = (*r).depth;
    (*r).atomic_depth += 1;
    let flow = invoke_builtin(r, f, name, argc, args, true);
    atomic_call(r, depth, flow)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_call(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> lv_t {
    let depth = (*r).depth;
    (*r).atomic_depth += 1;
    let flow = lv_invoke_expr(r, f, name, argc, args);
    atomic_call(r, depth, flow)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_call_pooled(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    argc: c_uint,
    args: *const lv_t,
) -> lv_t {
    let depth = (*r).depth;
    (*r).atomic_depth += 1;
    let flow = invoke(r, f, name, argc, args, true, true);
    atomic_call(r, depth, flow)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_call_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    receiver: lv_t,
    argc: c_uint,
    args: *const lv_t,
) -> lv_t {
    let depth = (*r).depth;
    (*r).atomic_depth += 1;
    let mut flow = lv_invoke_method_expr(r, f, name, receiver, argc, args);
    abort_run(r);
    if flow == LV_YIELD {
        lv_fail(r, c"yielding expression method".as_ptr());
    }
    let limit = lv_expression_steps(r);
    let mut rem = limit;
    while !(*r).failed && (*r).depth > depth && rem != 0 {
        rem -= 1;
        let child = (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize);
        flow = step_frame_budgeted(
            r,
            child,
            Some(RunBudget {
                remaining: &mut rem,
                count_steps: false,
                check_gc: false,
            }),
        );
        if abort_run(r) {
            break;
        }
        if flow == LV_RETURN {
            returned(r, child);
        } else if flow == LV_YIELD {
            lv_fail(r, c"yielding expression method".as_ptr());
        }
    }
    if (*r).depth > depth {
        lv_fail(r, c"expression method budget exceeded".as_ptr());
    }
    (*r).atomic_depth -= 1;
    (*r).result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_dispatch_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    name: *const c_char,
    receiver: lv_t,
    argc: c_uint,
    args: *const lv_t,
) -> lv_t {
    let depth = (*r).depth;
    let mut flow = lv_invoke_method_expr(r, f, name, receiver, argc, args);
    abort_run(r);
    if flow == LV_YIELD {
        lv_fail(r, c"yielding expression method".as_ptr());
    }
    let limit = lv_expression_steps(r);
    let mut rem = limit;
    while !(*r).failed && (*r).depth > depth && rem != 0 {
        rem -= 1;
        let can_gc = (*r).atomic_depth == 0;
        if can_gc {
            if should_collect(r) {
                lv_collect(r);
            }
            (*r).step_serial = (*r).allocation_serial;
        }
        let child = (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize);
        flow = step_frame_budgeted(
            r,
            child,
            Some(RunBudget {
                remaining: &mut rem,
                count_steps: false,
                check_gc: can_gc,
            }),
        );
        if abort_run(r) {
            break;
        }
        if flow == LV_RETURN {
            returned(r, child);
        } else if flow == LV_YIELD {
            lv_fail(r, c"yielding expression method".as_ptr());
        }
    }
    if (*r).depth > depth {
        lv_fail(r, c"expression method budget exceeded".as_ptr());
    }
    (*r).result
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_run(r: *mut lv_runtime_t, mut budget: c_uint) -> bool {
    (*r).yielded = false;
    while !(*r).failed && (*r).depth != 0 && budget != 0 {
        budget -= 1;
        (*r).steps = (*r).steps.wrapping_add(1);
        if should_collect(r) {
            lv_collect(r);
        }
        (*r).step_serial = (*r).allocation_serial;
        let frame = (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize);
        let flow = step_frame_budgeted(
            r,
            frame,
            Some(RunBudget {
                remaining: &mut budget,
                count_steps: true,
                check_gc: true,
            }),
        );
        if abort_run(r) {
            break;
        }
        if flow == LV_RETURN {
            returned(r, frame);
        }
        if flow == LV_YIELD {
            (*r).yielded = true;
            break;
        }
    }
    !(*r).failed
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_trace(r: *mut lv_runtime_t, value: lv_t) {
    if let Some(trace_fn) = (*r).services.trace {
        trace_fn(r, value);
    }
}

// ---------------------------------------------------------------------------
// Compact expression ops (`op_*` and exported `lx_*`)
// ---------------------------------------------------------------------------

#[inline(always)]
unsafe fn lx_frame(r: *mut lv_runtime_t) -> *mut lv_frame_t {
    (*r).frames.as_mut_ptr().add(((*r).depth - 1) as usize)
}

#[inline(always)]
unsafe fn op_name(f: *const lv_frame_t, index: u32) -> *const c_char {
    (*(*(*f).movie).names.add(index as usize)).text
}

#[inline(always)]
unsafe fn op_bind(r: *mut lv_runtime_t, f: *const lv_frame_t, index: u32) -> *const c_char {
    let name = (*(*f).movie).names.add(index as usize);
    (*r).name_id_for = (*name).text;
    (*r).name_id = (*name).name_id;
    (*r).symbol_for = (*name).text;
    (*r).symbol = u32::from((*name).symbol_id);
    (*name).text
}

#[inline(always)]
unsafe fn op_push(r: *mut lv_runtime_t, f: *mut lv_frame_t, value: lv_t) {
    if (*f).temp_count >= (*f).temp_limit {
        if (*f).temp_limit < LV_LOCALS {
            lv_script_fail(r, c"native call stack exhausted".as_ptr());
        } else {
            lv_fail(r, c"native expression stack exceeded".as_ptr());
        }
        return;
    }
    let idx = (*f).temp_count as usize;
    (*f).temp_count += 1;
    *(*f).temps.add(idx) = value;
}

#[inline(always)]
unsafe fn op_pop(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_t {
    if (*f).temp_count == 0 {
        lv_fail(r, c"native expression stack underflow".as_ptr());
        return 0;
    }
    (*f).temp_count -= 1;
    *(*f).temps.add((*f).temp_count as usize)
}

unsafe fn op_args(r: *mut lv_runtime_t, f: *mut lv_frame_t, count: u32) -> *const lv_t {
    if (*f).temp_count < count {
        lv_fail(r, c"native expression stack underflow".as_ptr());
        return &raw const EMPTY_ARG;
    }
    if (*f).temp_count > (*f).temp_extent {
        (*f).temp_extent = (*f).temp_count;
    }
    (*f).temp_count -= count;
    if count != 0 {
        (*f).temps.add((*f).temp_count as usize)
    } else {
        &raw const EMPTY_ARG
    }
}

#[inline(always)]
unsafe fn op_integer(value: i32) -> lv_t {
    lv_make(LV_NUMBER, value)
}

#[inline(always)]
unsafe fn op_num(r: *mut lv_runtime_t, f: *mut lv_frame_t, value: i32) {
    op_push(r, f, op_integer(value));
}

#[inline(always)]
unsafe fn op_numd(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let val = lv_num(*(*(*f).movie).doubles.add(index as usize));
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_dbl(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let val = lv_float(*(*(*f).movie).doubles.add(index as usize));
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_text(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let val = lv_text(r, op_name(f, index), false);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_sym(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let name = (*(*f).movie).names.add(index as usize);
    let val = if u32::from((*name).symbol_id) != LV_NO_SYMBOL {
        lv_make(LV_SYMBOL, i32::from((*name).symbol_id))
    } else {
        lv_text(r, (*name).text, true)
    };
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_void(r: *mut lv_runtime_t, f: *mut lv_frame_t) {
    op_push(r, f, 0);
}

#[inline(always)]
unsafe fn op_local(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    op_push(r, f, *(*f).locals.add(index as usize));
}

#[inline(always)]
unsafe fn op_global(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    op_push(r, f, (*r).globals[index as usize]);
}

#[inline(always)]
unsafe fn op_self(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let val = lv_self_get(r, f, op_bind(r, f, index));
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn self_slot(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    index: u32,
    slot: u32,
) -> *mut lv_t {
    op_bind(r, f, index);
    if lv_type((*f).self_) == LV_VOID {
        (*f).self_ = script_identity(r, (*f).movie, (*f).handler);
    }
    let mut owner = (*f).self_;
    if lv_type(owner) == LV_SCRIPT {
        owner = singleton(r, owner);
    }
    if lv_type(owner) != LV_INSTANCE
        || (*r).symbol == LV_NO_SYMBOL
        || u32::from((*r).name_id) == LN_SCRIPT
    {
        return ptr::null_mut();
    }
    let o = object(r, owner);
    if o.is_null() || slot + 1 >= (*o).count {
        return ptr::null_mut();
    }
    let items = (*r).heap.as_mut_ptr().add((*o).offset as usize) as *mut lv_t;
    if *items.add(slot as usize) != lv_make(LV_SYMBOL, (*r).symbol as i32) {
        return ptr::null_mut();
    }
    items.add((slot + 1) as usize)
}

#[inline(always)]
unsafe fn op_self_slot(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32, slot: u32) {
    let item = self_slot(r, f, index, slot);
    let val = if !item.is_null() {
        *item
    } else {
        lv_self_get(r, f, (*(*(*f).movie).names.add(index as usize)).text)
    };
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_the(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let val = lv_get(r, f, op_bind(r, f, index), 0);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_get(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let owner = op_pop(r, f);
    let val = lv_get(r, f, op_bind(r, f, index), owner);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_unary(r: *mut lv_runtime_t, f: *mut lv_frame_t, op: u32) {
    let value = op_pop(r, f);
    let res = unary_op(r, op, value);
    op_push(r, f, res);
}

#[inline(always)]
unsafe fn binary_fast(r: *mut lv_runtime_t, op: u32, a: lv_t, b: lv_t) -> lv_t {
    if lv_type(a) == LV_NUMBER
        && lv_type(b) == LV_NUMBER
        && op >= LB_BIN_LT
        && op != LB_BIN_WITHIN
        && op != LB_BIN_INTERSECTS
    {
        return numeric_binary(
            r,
            op,
            lv_numeric(a),
            lv_numeric(b),
            !lv_is_float(a) && !lv_is_float(b),
        );
    }
    match op {
        LB_BIN_EQ => lv_num(f64::from(u8::from(same(r, a, b)))),
        LB_BIN_NE => lv_num(f64::from(u8::from(!same(r, a, b)))),
        LB_BIN_AND => lv_num(f64::from(u8::from(lv_truth(r, a) && lv_truth(r, b)))),
        LB_BIN_OR => lv_num(f64::from(u8::from(lv_truth(r, a) || lv_truth(r, b)))),
        _ => binary_guarded(r, op, a, b),
    }
}

#[inline(always)]
unsafe fn op_binary(r: *mut lv_runtime_t, f: *mut lv_frame_t, op: u32) {
    let right = op_pop(r, f);
    let left = op_pop(r, f);
    let res = binary_fast(r, op, left, right);
    op_push(r, f, res);
}

#[inline(always)]
unsafe fn op_index(r: *mut lv_runtime_t, f: *mut lv_frame_t) {
    let index = op_pop(r, f);
    let owner = op_pop(r, f);
    let val = lv_index_get(r, owner, index);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_chunk(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let source = op_pop(r, f);
    let last = op_pop(r, f);
    let first = op_pop(r, f);
    let val = lv_chunk(r, op_name(f, index), source, first, last);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_chunk_count(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let owner = op_pop(r, f);
    let val = lv_num(f64::from(lv_chunk_count(r, op_name(f, index), owner)));
    op_push(r, f, val);
}

unsafe fn store_chunk(
    r: *mut lv_runtime_t,
    owner: lv_t,
    kind: *const c_char,
    first: lv_t,
    last: lv_t,
    value: lv_t,
    mut replaced: lv_t,
) -> lv_t {
    if dg_p_modern(&(*r).profile)
        && (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD)
        && !(*r).failed
    {
        replaced = lv_text_utf8(r, replaced);
        let spliced = match (*r).services.text_splice {
            Some(splice_fn) => splice_fn(r, owner, kind, first, last, value, replaced),
            None => false,
        };
        if !spliced {
            lv_set(r, ptr::null_mut(), c"text".as_ptr(), owner, replaced);
        }
        return owner;
    }
    replaced
}

#[inline(always)]
unsafe fn op_chunk_set(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let last = op_pop(r, f);
    let first = op_pop(r, f);
    let original = op_pop(r, f);
    let value = op_pop(r, f);
    let kind = op_name(f, index);
    let replaced = lv_chunk_set(r, kind, original, first, last, value);
    let stored = store_chunk(r, original, kind, first, last, value, replaced);
    op_push(r, f, stored);
}

#[inline(always)]
unsafe fn op_chunk_delete(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let last = op_pop(r, f);
    let first = op_pop(r, f);
    let original = op_pop(r, f);
    let kind = op_name(f, index);
    let replaced = lv_chunk_delete(r, kind, original, first, last);
    let stored = store_chunk(r, original, kind, first, last, 0, replaced);
    op_push(r, f, stored);
}

#[inline(always)]
unsafe fn op_last_chunk(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let owner = op_pop(r, f);
    let kind = op_name(f, index);
    let count = lv_num(f64::from(lv_chunk_count(r, kind, owner)));
    let val = lv_chunk(r, kind, owner, count, count);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_list(r: *mut lv_runtime_t, f: *mut lv_frame_t, count: u32, props: u32) {
    let items = op_args(r, f, count);
    let val = lv_list(r, count, items, props != 0);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_list_extend(r: *mut lv_runtime_t, f: *mut lv_frame_t, count: u32) {
    let items = op_args(r, f, count);
    if (*f).temp_count == 0 {
        lv_fail(r, c"native expression stack underflow".as_ptr());
        return;
    }
    let obj = object(r, *(*f).temps.add(((*f).temp_count - 1) as usize));
    if obj.is_null() || u32::from((*obj).type_) < LV_LIST {
        lv_fail(r, c"native list extension target".as_ptr());
        return;
    }
    let base = (*obj).count;
    if resize(r, obj, base + count) {
        let dst = (*r)
            .heap
            .as_mut_ptr()
            .add((*obj).offset as usize + (base as usize) * core::mem::size_of::<lv_t>());
        if count > 0 {
            ptr::copy_nonoverlapping(
                items as *const u8,
                dst,
                (count as usize) * core::mem::size_of::<lv_t>(),
            );
        }
    }
}

#[inline(always)]
unsafe fn op_reference(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let library = op_pop(r, f);
    let number = op_pop(r, f);
    let val = lv_reference(r, op_bind(r, f, index), number, library);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_call(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32, argc: u32) {
    let args = op_args(r, f, argc);
    let val = lv_call_pooled(r, f, op_bind(r, f, index), argc, args);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_call_builtin_expr(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32, argc: u32) {
    let args = op_args(r, f, argc);
    let val = lv_call_builtin(r, f, op_bind(r, f, index), argc, args);
    op_push(r, f, val);
}

#[inline(always)]
unsafe fn op_call_builtin(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    index: u32,
    argc: u32,
) -> lv_flow_t {
    let args = op_args(r, f, argc);
    invoke_builtin(r, f, op_bind(r, f, index), argc, args, false)
}

#[inline(always)]
unsafe fn op_result(r: *mut lv_runtime_t, f: *mut lv_frame_t) {
    op_push(r, f, (*r).result);
}

#[inline(always)]
unsafe fn op_trace(r: *mut lv_runtime_t, f: *mut lv_frame_t) {
    let val = op_pop(r, f);
    lv_trace(r, val);
}

#[inline(always)]
unsafe fn op_set_local(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    *(*f).locals.add(index as usize) = op_pop(r, f);
}

#[inline(always)]
unsafe fn op_set_global(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    (*r).globals[index as usize] = op_pop(r, f);
}

#[inline(always)]
unsafe fn op_set_self(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let value = op_pop(r, f);
    lv_self_set(r, f, op_bind(r, f, index), value);
}

#[inline(always)]
unsafe fn op_set_self_slot(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32, slot: u32) {
    let value = op_pop(r, f);
    let item = self_slot(r, f, index, slot);
    if !item.is_null() {
        *item = value;
    } else {
        lv_self_set(r, f, (*(*(*f).movie).names.add(index as usize)).text, value);
    }
}

#[inline(always)]
unsafe fn op_set_the(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let value = op_pop(r, f);
    lv_set(r, f, op_bind(r, f, index), 0, value);
}

#[inline(always)]
unsafe fn op_set(r: *mut lv_runtime_t, f: *mut lv_frame_t, index: u32) {
    let owner = op_pop(r, f);
    let value = op_pop(r, f);
    lv_set(r, f, op_bind(r, f, index), owner, value);
}

#[inline(always)]
unsafe fn op_set_index(r: *mut lv_runtime_t, f: *mut lv_frame_t) {
    let index = op_pop(r, f);
    let owner = op_pop(r, f);
    let value = op_pop(r, f);
    lv_index_set(r, owner, index, value);
}

#[inline(always)]
unsafe fn op_branch(r: *mut lv_runtime_t, f: *mut lv_frame_t, yes: u32, no: u32) -> lv_flow_t {
    let condition = op_pop(r, f);
    (*f).pc = if lv_truth(r, condition) { yes } else { no };
    LV_CONTINUE
}

#[inline(always)]
unsafe fn op_return(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
    (*r).result = op_pop(r, f);
    LV_RETURN
}

#[inline(always)]
unsafe fn op_invoke(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    index: u32,
    argc: u32,
) -> lv_flow_t {
    let args = op_args(r, f, argc);
    invoke(r, f, op_bind(r, f, index), argc, args, false, true)
}

#[inline(always)]
unsafe fn op_invoke_local(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    entry: u32,
    argc: u32,
    own: bool,
    expression: bool,
) -> lv_flow_t {
    let args = op_args(r, f, argc);
    if (*r).aborted {
        return LV_CONTINUE;
    }
    let handler = (*(*f).movie).handlers.add(entry as usize);
    if (argc != 0 && matches!(lv_type(*args), LV_INSTANCE | LV_SCRIPT))
        || explicit_service((*handler).name, argc, args)
    {
        return invoke(r, f, (*handler).name, argc, args, expression, false);
    }
    if push(r, (*f).movie, handler, argc, args) {
        let child = &mut (*r).frames[((*r).depth - 1) as usize];
        if own && lv_type((*f).self_) != LV_VOID {
            child.self_ = (*f).self_;
        }
        child.expression = expression;
    }
    LV_CALL
}

#[inline(always)]
unsafe fn op_invoke_method(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    index: u32,
    argc: u32,
) -> lv_flow_t {
    let args = op_args(r, f, argc + 1);
    invoke_method(
        r,
        f,
        op_bind(r, f, index),
        *args,
        argc,
        args.add(1),
        false,
        args,
    )
}

#[inline(always)]
unsafe fn op_invoke_expr(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    index: u32,
    argc: u32,
) -> lv_flow_t {
    let args = op_args(r, f, argc);
    invoke(r, f, op_bind(r, f, index), argc, args, true, true)
}

#[inline(always)]
unsafe fn op_invoke_method_expr(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    index: u32,
    argc: u32,
) -> lv_flow_t {
    let args = op_args(r, f, argc + 1);
    invoke_method(
        r,
        f,
        op_bind(r, f, index),
        *args,
        argc,
        args.add(1),
        true,
        args,
    )
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_num(r: *mut lv_runtime_t, value: i32) {
    op_num(r, lx_frame(r), value);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_numd(r: *mut lv_runtime_t, index: c_uint) {
    op_numd(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_dbl(r: *mut lv_runtime_t, index: c_uint) {
    op_dbl(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_text(r: *mut lv_runtime_t, index: c_uint) {
    op_text(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_sym(r: *mut lv_runtime_t, index: c_uint) {
    op_sym(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_void(r: *mut lv_runtime_t) {
    op_void(r, lx_frame(r));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_local(r: *mut lv_runtime_t, index: c_uint) {
    op_local(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_global(r: *mut lv_runtime_t, index: c_uint) {
    op_global(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_self(r: *mut lv_runtime_t, index: c_uint) {
    op_self(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_the(r: *mut lv_runtime_t, index: c_uint) {
    op_the(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_get(r: *mut lv_runtime_t, index: c_uint) {
    op_get(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_unary(r: *mut lv_runtime_t, op: c_uint) {
    op_unary(r, lx_frame(r), op);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_binary(r: *mut lv_runtime_t, op: c_uint) {
    op_binary(r, lx_frame(r), op);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_index(r: *mut lv_runtime_t) {
    op_index(r, lx_frame(r));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_chunk(r: *mut lv_runtime_t, index: c_uint) {
    op_chunk(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_chunk_count(r: *mut lv_runtime_t, index: c_uint) {
    op_chunk_count(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_chunk_set(r: *mut lv_runtime_t, index: c_uint) {
    op_chunk_set(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_chunk_delete(r: *mut lv_runtime_t, index: c_uint) {
    op_chunk_delete(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_last_chunk(r: *mut lv_runtime_t, index: c_uint) {
    op_last_chunk(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_list(r: *mut lv_runtime_t, count: c_uint, props: c_uint) {
    op_list(r, lx_frame(r), count, props);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_list_extend(r: *mut lv_runtime_t, count: c_uint) {
    op_list_extend(r, lx_frame(r), count);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_reference(r: *mut lv_runtime_t, index: c_uint) {
    op_reference(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_call(r: *mut lv_runtime_t, index: c_uint, argc: c_uint) {
    op_call(r, lx_frame(r), index, argc);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_result(r: *mut lv_runtime_t) {
    op_result(r, lx_frame(r));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_trace(r: *mut lv_runtime_t) {
    op_trace(r, lx_frame(r));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_set_local(r: *mut lv_runtime_t, index: c_uint) {
    op_set_local(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_set_global(r: *mut lv_runtime_t, index: c_uint) {
    op_set_global(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_set_self(r: *mut lv_runtime_t, index: c_uint) {
    op_set_self(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_set_the(r: *mut lv_runtime_t, index: c_uint) {
    op_set_the(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_set(r: *mut lv_runtime_t, index: c_uint) {
    op_set(r, lx_frame(r), index);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_set_index(r: *mut lv_runtime_t) {
    op_set_index(r, lx_frame(r));
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_branch(r: *mut lv_runtime_t, yes: c_uint, no: c_uint) -> lv_flow_t {
    let f = lx_frame(r);
    let at = (*f).pc;
    let flow = op_branch(r, f, yes, no);
    crate::diagnostics::feature(|| {
        format!(
            "branch/{}/{at}/{}",
            crate::diagnostics::handler_id(f),
            (*f).pc
        )
    });
    flow
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_return(r: *mut lv_runtime_t) -> lv_flow_t {
    op_return(r, lx_frame(r))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_invoke(r: *mut lv_runtime_t, index: c_uint, argc: c_uint) -> lv_flow_t {
    op_invoke(r, lx_frame(r), index, argc)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_invoke_method(
    r: *mut lv_runtime_t,
    index: c_uint,
    argc: c_uint,
) -> lv_flow_t {
    op_invoke_method(r, lx_frame(r), index, argc)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_invoke_expr(
    r: *mut lv_runtime_t,
    index: c_uint,
    argc: c_uint,
) -> lv_flow_t {
    op_invoke_expr(r, lx_frame(r), index, argc)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lx_invoke_method_expr(
    r: *mut lv_runtime_t,
    index: c_uint,
    argc: c_uint,
) -> lv_flow_t {
    op_invoke_method_expr(r, lx_frame(r), index, argc)
}

// ---------------------------------------------------------------------------
// Data literal parser (`lv_literal`)
// ---------------------------------------------------------------------------

unsafe fn spaces(p: &mut *const c_char) {
    while c_isspace(**p as u8) {
        *p = (*p).add(1);
    }
}

unsafe fn starts_with_exact(p: *const c_char, prefix: &[u8]) -> bool {
    for (i, &b) in prefix.iter().enumerate() {
        let ch = *p.add(i) as u8;
        if ch != b {
            return false;
        }
    }
    true
}

// Director serializes embedded quotation marks as string fragments joined
// with & QUOTE &. Keep this grammar data-only, including inside proplists.
unsafe fn literal_string(r: *mut lv_runtime_t, p: &mut *const c_char, valid: &mut bool) -> lv_t {
    let mut bytes = Vec::new();
    loop {
        if **p as u8 == b'"' {
            *p = (*p).add(1);
            while **p != 0 && **p as u8 != b'"' && bytes.len() < LV_TEXT_BYTES as usize {
                bytes.push(**p as u8);
                *p = (*p).add(1);
            }
            if **p as u8 != b'"' {
                *valid = false;
                return 0;
            }
            *p = (*p).add(1);
        } else if b"quote".iter().enumerate().all(|(i, &ch)| fold_char(*(*p).add(i) as u8) == ch) {
            bytes.push(b'"');
            *p = (*p).add(5);
        } else {
            *valid = false;
            return 0;
        }
        if bytes.len() >= LV_TEXT_BYTES as usize {
            *valid = false;
            return 0;
        }
        spaces(p);
        if **p as u8 != b'&' {
            break;
        }
        *p = (*p).add(1);
        spaces(p);
    }
    bytes.push(0);
    lv_text(r, bytes.as_ptr().cast(), false)
}

unsafe fn literal(r: *mut lv_runtime_t, p: &mut *const c_char, depth: u32, valid: &mut bool) -> lv_t {
    spaces(p);
    if depth > 64 {
        *valid = false;
        return 0;
    }
    let (arity, prefix) = if starts_with_exact(*p, b"point(") {
        (2u32, 6)
    } else if starts_with_exact(*p, b"rect(") {
        (4, 5)
    } else if starts_with_exact(*p, b"rgb(") {
        (3, 4)
    } else {
        (0, 0)
    };
    if arity != 0 {
        *p = (*p).add(prefix);
        let mut coordinates = [0 as lv_t; 4];
        for i in 0..arity as usize {
            coordinates[i] = literal(r, p, depth + 1, valid);
            spaces(p);
            let expected = if i + 1 == arity as usize { b')' } else { b',' };
            if !*valid || lv_type(coordinates[i]) != LV_NUMBER || (**p as u8) != expected {
                *valid = false;
                return 0;
            }
            *p = (*p).add(1);
        }
        if arity == 3 {
            let mut rgb = 0u32;
            for &value in &coordinates[..3] {
                let component = lv_numeric(value).trunc();
                if !(0.0..=255.0).contains(&component) {
                    *valid = false;
                    return 0;
                }
                rgb = rgb << 8 | component as u32;
            }
            return color_value(r, lv_make(LV_COLOR, rgb as i32));
        }
        let value = lv_list(r, arity, coordinates.as_ptr(), false);
        if !(*r).failed {
            (*r).objects[lv_id(value) as usize].geometry = arity as u8;
        }
        return value;
    }
    if dg_p_d10(&(*r).profile) && starts_with_exact(*p, b"(member ") {
        *p = (*p).add(8);
        let number = literal(r, p, depth + 1, valid);
        spaces(p);
        if *valid && starts_with_exact(*p, b"of castLib ") {
            *p = (*p).add(11);
            let library = literal(r, p, depth + 1, valid);
            spaces(p);
            if *valid && (**p as u8) == b')' {
                if let Some(ref_fn) = (*r).services.reference {
                    if (lv_type(number) == LV_NUMBER || lv_type(number) == LV_STRING)
                        && (lv_type(library) == LV_NUMBER || lv_type(library) == LV_STRING)
                    {
                        *p = (*p).add(1);
                        let lib_ref = if lv_type(library) == LV_NUMBER {
                            lv_make(LV_CASTLIB, lv_integer(r, library))
                        } else {
                            library
                        };
                        return ref_fn(r, c"member".as_ptr(), number, lib_ref);
                    }
                }
            }
        }
        *valid = false;
        return 0;
    }
    if dg_p_d10(&(*r).profile) {
        const KW: &[u8] = b"member";
        let mut k = 0usize;
        while k < KW.len() && fold_char(*(*p).add(k) as u8) == KW[k] {
            k += 1;
        }
        if k == KW.len() {
            let mut q = (*p).add(k);
            spaces(&mut q);
            if (*q as u8) == b'(' {
                *p = q.add(1);
                let number = literal(r, p, depth + 1, valid);
                spaces(p);
                let mut library: lv_t = 0;
                let mut has_lib = false;
                if *valid && (**p as u8) == b',' {
                    *p = (*p).add(1);
                    library = literal(r, p, depth + 1, valid);
                    spaces(p);
                    has_lib = true;
                }
                if *valid && (**p as u8) == b')' {
                    if let Some(ref_fn) = (*r).services.reference {
                        if (lv_type(number) == LV_NUMBER || lv_type(number) == LV_STRING)
                            && (!has_lib
                                || lv_type(library) == LV_NUMBER
                                || lv_type(library) == LV_STRING)
                        {
                            *p = (*p).add(1);
                            let lib_ref = if has_lib && lv_type(library) == LV_NUMBER {
                                lv_make(LV_CASTLIB, lv_integer(r, library))
                            } else {
                                library
                            };
                            return ref_fn(r, c"member".as_ptr(), number, lib_ref);
                        }
                    }
                }
                *valid = false;
                return 0;
            }
        }
    }
    if (**p as u8) == b'[' {
        *p = (*p).add(1);
        spaces(p);
        let mut props = (**p as u8) == b':';
        if props {
            *p = (*p).add(1);
        }
        let mut list = lv_list(r, 0, ptr::null(), props);
        spaces(p);
        if (**p as u8) == b']' {
            *p = (*p).add(1);
            return list;
        }
        let item_limit: u32 = if dg_p_d10(&(*r).profile) { 65535 } else { 1024 };
        for n in 0..item_limit {
            if !*valid {
                break;
            }
            let mut item = literal(r, p, depth + 1, valid);
            spaces(p);
            if n == 0 && (**p as u8) == b':' {
                list = lv_make(LV_PROPLIST, lv_id(list));
                let obj = object(r, lv_make(LV_LIST, lv_id(list)));
                if !obj.is_null() {
                    (*obj).type_ = LV_PROPLIST as u8;
                }
                props = true;
            }
            let next_idx = lv_count(r, list) * if props { 2 } else { 1 } + 1;
            lv_set_at(r, list, next_idx, item);
            if props {
                if (**p as u8) != b':' {
                    *valid = false;
                    break;
                }
                *p = (*p).add(1);
                item = literal(r, p, depth + 1, valid);
                let o = object(r, list);
                if !o.is_null() {
                    let c = (*o).count;
                    lv_set_at(r, list, c + 1, item);
                }
            }
            spaces(p);
            if (**p as u8) == b']' {
                *p = (*p).add(1);
                return list;
            }
            if (**p as u8) != b',' {
                *valid = false;
                break;
            }
            *p = (*p).add(1);
        }
        *valid = false;
        return 0;
    }
    if **p as u8 == b'"' {
        return literal_string(r, p, valid);
    }
    if **p as u8 == b'#' {
        *p = (*p).add(1);
        let start = *p;
        while (**p as u8).is_ascii_alphanumeric() || **p as u8 == b'_' {
            *p = (*p).add(1);
        }
        let n = (*p).offset_from(start) as usize;
        let mut spelled = [0 as c_char; 128];
        if n == 0 || n >= spelled.len() {
            *valid = false;
            return 0;
        }
        ptr::copy_nonoverlapping(start, spelled.as_mut_ptr(), n);
        return lv_symbol(r, spelled.as_ptr());
    }
    const ATOMS: [&[u8]; 3] = [b"void", b"true", b"false"];
    for (i, &atom) in ATOMS.iter().enumerate() {
        let mut matched = 0usize;
        while matched < atom.len() && *(*p).add(matched) != 0 {
            if fold_char(*(*p).add(matched) as u8) != atom[matched] {
                break;
            }
            matched += 1;
        }
        if matched == atom.len() {
            let next = *(*p).add(atom.len()) as u8;
            if !next.is_ascii_alphanumeric() && next != b'_' {
                *p = (*p).add(atom.len());
                return if i == 0 {
                    0
                } else {
                    lv_num(f64::from(u8::from(i == 1)))
                };
            }
        }
    }
    let start = *p;
    let bytes = c_bytes(start);
    let Some((n, consumed, range_err)) = parse_c_double(bytes) else {
        *valid = false;
        return 0;
    };
    if consumed == 0 || range_err || !n.is_finite() {
        *valid = false;
        return 0;
    }
    for &b in &bytes[..consumed] {
        if !matches!(b, b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E') {
            *valid = false;
        }
    }
    *p = start.add(consumed);
    let mut value = lv_num(n);
    for &b in &bytes[..consumed] {
        if matches!(b, b'.' | b'e' | b'E') {
            value = lv_float(lv_numeric(value));
        }
    }
    value
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_literal(r: *mut lv_runtime_t, mut text: *const c_char) -> lv_t {
    let mut valid = true;
    let value = literal(r, &mut text, 0, &mut valid);
    spaces(&mut text);
    if valid && *text == 0 { value } else { 0 }
}

// ---------------------------------------------------------------------------
// Bytecode interpreter (`lv_vm_run_frame`, `lv_vm_step`) & `lv_param*`
// ---------------------------------------------------------------------------

unsafe fn lv_vm_run_frame(
    r: *mut lv_runtime_t,
    f: *mut lv_frame_t,
    mut budget: Option<RunBudget<'_>>,
) -> lv_flow_t {
    let code = (*(*f).handler).code;
    let code_size = (*(*f).handler).code_size;
    let mut pc = (*f).pc;
    if pc >= code_size {
        lv_fail(r, c"invalid native continuation".as_ptr());
        return LV_RETURN;
    }

    #[inline(always)]
    unsafe fn read_u8(code: *const u8, pc: &mut u32) -> u32 {
        let b = *code.add(*pc as usize);
        *pc += 1;
        u32::from(b)
    }
    #[inline(always)]
    unsafe fn read_i8(code: *const u8, pc: &mut u32) -> i32 {
        let b = *code.add(*pc as usize) as i8;
        *pc += 1;
        i32::from(b)
    }
    #[inline(always)]
    unsafe fn read_u16(code: *const u8, pc: &mut u32) -> u32 {
        let hi = u32::from(*code.add(*pc as usize));
        let lo = u32::from(*code.add((*pc + 1) as usize));
        *pc += 2;
        (hi << 8) | lo
    }
    #[inline(always)]
    unsafe fn read_i32(code: *const u8, pc: &mut u32) -> i32 {
        let b0 = u32::from(*code.add(*pc as usize));
        let b1 = u32::from(*code.add((*pc + 1) as usize));
        let b2 = u32::from(*code.add((*pc + 2) as usize));
        let b3 = u32::from(*code.add((*pc + 3) as usize));
        *pc += 4;
        ((b0 << 24) | (b1 << 16) | (b2 << 8) | b3) as i32
    }

    loop {
        let op = read_u8(code, &mut pc);
        match op {
            LB_LINE => (*f).line = read_u16(code, &mut pc),
            LB_NUM8 => op_num(r, f, read_i8(code, &mut pc)),
            LB_NUM32 => op_num(r, f, read_i32(code, &mut pc)),
            LB_NUMD => op_numd(r, f, read_u16(code, &mut pc)),
            LB_DBL => op_dbl(r, f, read_u16(code, &mut pc)),
            LB_TEXT => op_text(r, f, read_u16(code, &mut pc)),
            LB_SYM => op_sym(r, f, read_u16(code, &mut pc)),
            LB_VOID => op_void(r, f),
            LB_LOCAL => op_local(r, f, read_u8(code, &mut pc)),
            LB_GLOBAL => op_global(r, f, read_u16(code, &mut pc)),
            LB_SELF => op_self(r, f, read_u16(code, &mut pc)),
            LB_THE => op_the(r, f, read_u16(code, &mut pc)),
            LB_GET => op_get(r, f, read_u16(code, &mut pc)),
            LB_UNARY => op_unary(r, f, read_u8(code, &mut pc)),
            LB_BINARY => op_binary(r, f, read_u8(code, &mut pc)),
            LB_INDEX => op_index(r, f),
            LB_CHUNK => op_chunk(r, f, read_u16(code, &mut pc)),
            LB_CHUNK_COUNT => op_chunk_count(r, f, read_u16(code, &mut pc)),
            LB_CHUNK_SET => op_chunk_set(r, f, read_u16(code, &mut pc)),
            LB_CHUNK_DELETE => op_chunk_delete(r, f, read_u16(code, &mut pc)),
            LB_LAST_CHUNK => op_last_chunk(r, f, read_u16(code, &mut pc)),
            LB_LIST => {
                let count = read_u8(code, &mut pc);
                let props = read_u8(code, &mut pc);
                op_list(r, f, count, props);
            }
            LB_LIST_EXTEND => op_list_extend(r, f, read_u8(code, &mut pc)),
            LB_REFERENCE => op_reference(r, f, read_u16(code, &mut pc)),
            LB_CALL => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                op_call(r, f, name, argc);
            }
            LB_RESULT => op_result(r, f),
            LB_TRACE => op_trace(r, f),
            LB_SET_LOCAL => op_set_local(r, f, read_u8(code, &mut pc)),
            LB_SET_GLOBAL => op_set_global(r, f, read_u16(code, &mut pc)),
            LB_SET_SELF => op_set_self(r, f, read_u16(code, &mut pc)),
            LB_SELF_SLOT => {
                let name = read_u16(code, &mut pc);
                let slot = read_u8(code, &mut pc);
                op_self_slot(r, f, name, slot);
            }
            LB_SET_SELF_SLOT => {
                let name = read_u16(code, &mut pc);
                let slot = read_u8(code, &mut pc);
                op_set_self_slot(r, f, name, slot);
            }
            LB_SET_THE => op_set_the(r, f, read_u16(code, &mut pc)),
            LB_SET => op_set(r, f, read_u16(code, &mut pc)),
            LB_SET_INDEX => op_set_index(r, f),
            LB_DECLARE => {
                let idx = read_u16(code, &mut pc);
                lv_self_declare(r, f, op_name(f, idx));
            }
            LB_JUMP => {
                pc = read_u16(code, &mut pc);
                (*f).pc = pc;
                let keep_going = match budget.as_mut() {
                    Some(b)
                        if *b.remaining != 0
                            && !(*r).failed
                            && !(*r).aborted
                            && (!b.check_gc || !should_collect(r))
                            && pc < code_size =>
                    {
                        *b.remaining -= 1;
                        if b.count_steps {
                            (*r).steps = (*r).steps.wrapping_add(1);
                        }
                        if b.check_gc {
                            (*r).step_serial = (*r).allocation_serial;
                        }
                        true
                    }
                    _ => false,
                };
                if !keep_going {
                    return LV_CONTINUE;
                }
            }
            LB_YIELD => {
                (*f).pc = read_u16(code, &mut pc);
                return LV_YIELD;
            }
            LB_BRANCH => {
                let yes = read_u16(code, &mut pc);
                let no = read_u16(code, &mut pc);
                op_branch(r, f, yes, no);
                crate::diagnostics::feature(|| {
                    format!(
                        "branch/{}/{}/{}",
                        crate::diagnostics::handler_id(f),
                        pc - 5,
                        (*f).pc
                    )
                });
                pc = (*f).pc;
                let keep_going = match budget.as_mut() {
                    Some(b)
                        if *b.remaining != 0
                            && !(*r).failed
                            && !(*r).aborted
                            && (!b.check_gc || !should_collect(r))
                            && pc < code_size =>
                    {
                        *b.remaining -= 1;
                        if b.count_steps {
                            (*r).steps = (*r).steps.wrapping_add(1);
                        }
                        if b.check_gc {
                            (*r).step_serial = (*r).allocation_serial;
                        }
                        true
                    }
                    _ => false,
                };
                if !keep_going {
                    return LV_CONTINUE;
                }
            }
            LB_RETURN => return op_return(r, f),
            LB_RETURN_VOID => {
                (*r).result = 0;
                return LV_RETURN;
            }
            LB_INVOKE => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_invoke(r, f, name, argc);
            }
            LB_INVOKE_METHOD => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_invoke_method(r, f, name, argc);
            }
            LB_INVOKE_EXPR => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_invoke_expr(r, f, name, argc);
            }
            LB_CALL_BUILTIN_EXPR => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                op_call_builtin_expr(r, f, name, argc);
            }
            LB_CALL_BUILTIN => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_call_builtin(r, f, name, argc);
            }
            LB_INVOKE_LOCAL => {
                let entry = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                let own = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_invoke_local(r, f, entry, argc, own != 0, false);
            }
            LB_INVOKE_LOCAL_EXPR => {
                let entry = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                let own = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_invoke_local(r, f, entry, argc, own != 0, true);
            }
            LB_INVOKE_METHOD_EXPR => {
                let name = read_u16(code, &mut pc);
                let argc = read_u8(code, &mut pc);
                (*f).pc = read_u16(code, &mut pc);
                return op_invoke_method_expr(r, f, name, argc);
            }
            _ => {
                lv_fail(r, c"invalid bytecode".as_ptr());
                return LV_RETURN;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_vm_step(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
    lv_vm_run_frame(r, f, None)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_param(r: *mut lv_runtime_t, n: c_uint) -> lv_t {
    if (*r).depth == 0 || n == 0 {
        return 0;
    }
    let f = &(*r).frames[((*r).depth - 1) as usize];
    if n > u32::from(f.argc) {
        return 0;
    }
    if n <= (*f.handler).arguments {
        return *f.locals.add((n - 1) as usize);
    }
    *f.locals
        .add(((*f.handler).locals + (n - 1 - (*f.handler).arguments)) as usize)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lv_param_count(r: *const lv_runtime_t) -> c_uint {
    if (*r).depth != 0 {
        u32::from((*r).frames[((*r).depth - 1) as usize].argc)
    } else {
        0
    }
}
