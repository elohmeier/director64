//! Small JSON tokenizer for the Android player's own files: pack indexes,
//! package manifests, and video/sound headers.
//!
//! Replaces `platforms/android/jni/json.h` and `platforms/android/jni/json.c`.
//! Tokens point into the original text; nothing is copied until a string is read.
//! Also provides [`json_quote`] / [`json_quote_into`] matching `runtime/session/json_text.h`.

use core::ffi::{CStr, c_char, c_uint, c_void};
use core::ptr;
use core::slice;

pub type json_type_t = c_uint;

pub const JSON_OBJECT: json_type_t = 1;
pub const JSON_ARRAY: json_type_t = 2;
pub const JSON_STRING: json_type_t = 3;
pub const JSON_PRIMITIVE: json_type_t = 4;

const JSON_DEPTH: usize = 64;

#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct json_token_t {
    pub r#type: json_type_t,
    pub start: usize,
    pub end: usize,
    /// Members of an object (keys and values both count) or items of an array.
    pub size: c_uint,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct json_t {
    pub text: *const c_char,
    pub tokens: *mut json_token_t,
    pub count: c_uint,
}

impl json_t {
    pub const fn empty() -> Self {
        Self {
            text: ptr::null(),
            tokens: ptr::null_mut(),
            count: 0,
        }
    }
}

impl Default for json_t {
    fn default() -> Self {
        Self::empty()
    }
}

#[inline]
fn skip_space(s: &[u8], mut at: usize) -> usize {
    while at < s.len() && matches!(s[at], b' ' | b'\n' | b'\r' | b'\t') {
        at += 1;
    }
    at
}

/// One pass over `s`, storing tokens when `out` is `Some`; returns the token
/// count, or `None` when the text is malformed JSON.
fn tokenize(s: &[u8], mut out: Option<&mut [json_token_t]>) -> Option<usize> {
    let mut stack = [0usize; JSON_DEPTH];
    let mut depth = 0usize;
    let mut count = 0usize;

    let mut at = skip_space(s, 0);
    while at < s.len() {
        let c = s[at];
        if c == b',' || c == b':' {
            at = skip_space(s, at + 1);
            continue;
        }
        if c == b'}' || c == b']' {
            if depth == 0 {
                return None;
            }
            depth -= 1;
            if let Some(tokens) = out.as_deref_mut() {
                tokens[stack[depth]].end = at + 1;
            }
            at = skip_space(s, at + 1);
            continue;
        }

        let mut token = json_token_t {
            r#type: 0,
            start: at,
            end: 0,
            size: 0,
        };

        if c == b'{' || c == b'[' {
            token.r#type = if c == b'{' { JSON_OBJECT } else { JSON_ARRAY };
            at += 1;
        } else if c == b'"' {
            token.r#type = JSON_STRING;
            at += 1;
            token.start = at;
            while at < s.len() && s[at] != b'"' {
                at += if s[at] == b'\\' { 2 } else { 1 };
            }
            if at >= s.len() {
                return None;
            }
            token.end = at;
            at += 1;
        } else {
            token.r#type = JSON_PRIMITIVE;
            while at < s.len()
                && !matches!(
                    s[at],
                    b' ' | b'\t' | b'\r' | b'\n' | b',' | b':' | b']' | b'}'
                )
            {
                at += 1;
            }
            token.end = at;
        }

        if let Some(tokens) = out.as_deref_mut() {
            if depth > 0 {
                tokens[stack[depth - 1]].size += 1;
            }
            tokens[count] = token;
        }

        if token.r#type == JSON_OBJECT || token.r#type == JSON_ARRAY {
            if depth == JSON_DEPTH {
                return None;
            }
            stack[depth] = count;
            depth += 1;
        }
        count += 1;
        at = skip_space(s, at);
    }

    if depth != 0 { None } else { Some(count) }
}

#[inline]
fn hex_nibble(c: u8) -> u32 {
    match c {
        b'0'..=b'9' => (c - b'0') as u32,
        b'a'..=b'f' => (c - b'a' + 10) as u32,
        b'A'..=b'F' => (c - b'A' + 10) as u32,
        _ => 0,
    }
}

fn unescape_into_buf(raw: &[u8], out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let cap = out.len();
    let mut n = 0usize;
    let mut at = 0usize;
    while at < raw.len() {
        let c = raw[at];
        let mut utf8 = [c, 0, 0, 0];
        let mut bytes = 1usize;
        if c == b'\\' && at + 1 < raw.len() {
            at += 1;
            let e = raw[at];
            utf8[0] = match e {
                b'n' => b'\n',
                b't' => b'\t',
                b'r' => b'\r',
                b'b' => 0x08,
                b'f' => 0x0c,
                _ => e,
            };
            if e == b'u' && at + 4 < raw.len() {
                let code = (hex_nibble(raw[at + 1]) << 12)
                    | (hex_nibble(raw[at + 2]) << 8)
                    | (hex_nibble(raw[at + 3]) << 4)
                    | hex_nibble(raw[at + 4]);
                at += 4;
                if code < 0x80 {
                    utf8[0] = code as u8;
                } else if code < 0x800 {
                    utf8[0] = (0xc0 | (code >> 6)) as u8;
                    utf8[1] = (0x80 | (code & 63)) as u8;
                    bytes = 2;
                } else {
                    utf8[0] = (0xe0 | (code >> 12)) as u8;
                    utf8[1] = (0x80 | ((code >> 6) & 63)) as u8;
                    utf8[2] = (0x80 | (code & 63)) as u8;
                    bytes = 3;
                }
            }
        }
        if n + bytes >= cap {
            break;
        }
        out[n..n + bytes].copy_from_slice(&utf8[..bytes]);
        n += bytes;
        at += 1;
    }
    out[n] = 0;
    n
}

fn unescape_into_vec(raw: &[u8], out: &mut Vec<u8>) {
    out.clear();
    out.reserve(raw.len());
    let mut at = 0usize;
    while at < raw.len() {
        let c = raw[at];
        if c == b'\\' && at + 1 < raw.len() {
            at += 1;
            let e = raw[at];
            if e == b'u' && at + 4 < raw.len() {
                let code = (hex_nibble(raw[at + 1]) << 12)
                    | (hex_nibble(raw[at + 2]) << 8)
                    | (hex_nibble(raw[at + 3]) << 4)
                    | hex_nibble(raw[at + 4]);
                at += 4;
                if code < 0x80 {
                    out.push(code as u8);
                } else if code < 0x800 {
                    out.push((0xc0 | (code >> 6)) as u8);
                    out.push((0x80 | (code & 63)) as u8);
                } else {
                    out.push((0xe0 | (code >> 12)) as u8);
                    out.push((0x80 | ((code >> 6) & 63)) as u8);
                    out.push((0x80 | (code & 63)) as u8);
                }
            } else {
                out.push(match e {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    _ => e,
                });
            }
        } else {
            out.push(c);
        }
        at += 1;
    }
}

fn next_token(tokens: &[json_token_t], mut index: usize) -> usize {
    let mut remaining = 1usize;
    while remaining > 0 && index < tokens.len() {
        let t = &tokens[index];
        index += 1;
        remaining -= 1;
        if t.r#type == JSON_OBJECT || t.r#type == JSON_ARRAY {
            remaining += t.size as usize;
        }
    }
    index
}

fn parse_number_bytes(raw: &[u8]) -> f64 {
    if raw.len() >= 40 {
        return 0.0;
    }
    let mut buf = [0u8; 40];
    buf[..raw.len()].copy_from_slice(raw);
    buf[raw.len()] = 0;
    unsafe { libc::strtod(buf.as_ptr().cast::<c_char>(), ptr::null_mut()) }
}

/// Safe Rust wrapper around the lightweight JSON token stream.
#[derive(Debug, Clone)]
pub struct JsonDoc<'a> {
    text: &'a [u8],
    tokens: Vec<json_token_t>,
}

impl<'a> JsonDoc<'a> {
    /// Parse `text`; returns `None` on empty or malformed JSON.
    pub fn parse(text: &'a [u8]) -> Option<Self> {
        let count = tokenize(text, None)?;
        if count == 0 || count > u32::MAX as usize {
            return None;
        }
        let mut tokens = vec![json_token_t::default(); count];
        tokenize(text, Some(&mut tokens))?;
        Some(Self { text, tokens })
    }

    pub fn text(&self) -> &'a [u8] {
        self.text
    }

    pub fn tokens(&self) -> &[json_token_t] {
        &self.tokens
    }

    pub fn token(&self, index: usize) -> Option<&json_token_t> {
        self.tokens.get(index)
    }

    pub fn count(&self) -> usize {
        self.tokens.len()
    }

    /// The token index after `index` and everything nested inside it.
    pub fn next(&self, index: usize) -> usize {
        next_token(&self.tokens, index)
    }

    /// The value token index of `key` in the object at `index`.
    pub fn get(&self, index: usize, key: &str) -> Option<usize> {
        let obj = self.tokens.get(index)?;
        if obj.r#type != JSON_OBJECT {
            return None;
        }
        let members = obj.size as usize;
        let mut at = index + 1;
        let mut i = 0usize;
        while i < members && at < self.tokens.len() {
            let value = at + 1;
            if self.equals(at, key) {
                return (value < self.tokens.len()).then_some(value);
            }
            at = self.next(value);
            i += 2;
        }
        None
    }

    /// Item `n` of the array at `index`.
    pub fn item(&self, index: usize, n: usize) -> Option<usize> {
        let arr = self.tokens.get(index)?;
        if arr.r#type != JSON_ARRAY || n >= arr.size as usize {
            return None;
        }
        let mut at = index + 1;
        for _ in 0..n {
            at = self.next(at);
        }
        (at < self.tokens.len()).then_some(at)
    }

    /// Numeric value of a primitive token, or `0.0` when not a primitive/number.
    pub fn number(&self, index: usize) -> f64 {
        let Some(t) = self.tokens.get(index) else {
            return 0.0;
        };
        if t.r#type != JSON_PRIMITIVE {
            return 0.0;
        }
        parse_number_bytes(&self.text[t.start..t.end])
    }

    /// Exact unsigned 32-bit decimal integer (no sign, fraction, or overflow).
    pub fn uint32(&self, index: usize) -> Option<u32> {
        let t = self.tokens.get(index)?;
        if t.r#type != JSON_PRIMITIVE || t.start == t.end {
            return None;
        }
        let mut value = 0u64;
        for &b in &self.text[t.start..t.end] {
            if !b.is_ascii_digit() {
                return None;
            }
            value = value * 10 + u64::from(b - b'0');
            if value > u64::from(u32::MAX) {
                return None;
            }
        }
        Some(value as u32)
    }

    /// Unescape the string token at `index` into `out` (raw UTF-8 bytes, no NUL).
    pub fn string_bytes(&self, index: usize, out: &mut Vec<u8>) -> bool {
        let Some(t) = self.tokens.get(index) else {
            return false;
        };
        if t.r#type != JSON_STRING {
            return false;
        }
        unescape_into_vec(&self.text[t.start..t.end], out);
        true
    }

    /// Unescaped UTF-8 string value of the string token at `index`.
    pub fn string(&self, index: usize) -> Option<String> {
        let mut bytes = Vec::new();
        if !self.string_bytes(index, &mut bytes) {
            return None;
        }
        String::from_utf8(bytes).ok()
    }

    /// Compare the string token at `index` against `expected` (handling escapes).
    pub fn equals(&self, index: usize, expected: &str) -> bool {
        let Some(t) = self.tokens.get(index) else {
            return false;
        };
        if t.r#type != JSON_STRING {
            return false;
        }
        let raw = &self.text[t.start..t.end];
        if raw.contains(&b'\\') {
            let mut buf = Vec::new();
            unescape_into_vec(raw, &mut buf);
            buf.as_slice() == expected.as_bytes()
        } else {
            raw == expected.as_bytes()
        }
    }
}

// ---- JSON string quoting (runtime/session/json_text.h) ----

const CP1252_HIGH: [u16; 32] = [
    0x20ac, 0x0081, 0x201a, 0x0192, 0x201e, 0x2026, 0x2020, 0x2021, 0x02c6, 0x2030, 0x0160,
    0x2039, 0x0152, 0x008d, 0x017d, 0x008f, 0x0090, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022,
    0x2013, 0x2014, 0x02dc, 0x2122, 0x0161, 0x203a, 0x0153, 0x009d, 0x017e, 0x0178,
];

fn json_utf8_span(p: &[u8]) -> usize {
    if p.is_empty() {
        return 0;
    }
    let first = p[0];
    let n = match first {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 0,
    };
    if n == 0 || n > p.len() {
        return 0;
    }
    let mut scalar = u32::from(first) & ((1u32 << (7 - n)) - 1);
    for &b in &p[1..n] {
        if (b & 0xc0) != 0x80 {
            return 0;
        }
        scalar = (scalar << 6) | u32::from(b & 63);
    }
    let min = match n {
        2 => 0x80,
        3 => 0x800,
        _ => 0x10000,
    };
    if scalar < min || scalar > 0x10ffff || (0xd800..=0xdfff).contains(&scalar) {
        return 0;
    }
    n
}

/// Quote arbitrary bytes as a JSON string literal into `out`.
///
/// Valid UTF-8 remains UTF-8; isolated legacy bytes use their Windows-1252
/// scalar (`\uXXXX`), and explicit lengths preserve binary NULs as `\u0000`.
pub fn json_quote_into(bytes: &[u8], out: &mut Vec<u8>) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let mut at = 0usize;
    while at < bytes.len() {
        let c = bytes[at];
        let span = if c >= 128 {
            json_utf8_span(&bytes[at..])
        } else {
            0
        };
        if span > 0 {
            out.extend_from_slice(&bytes[at..at + span]);
            at += span;
            continue;
        }
        at += 1;
        if c == b'"' || c == b'\\' {
            out.push(b'\\');
            out.push(c);
        } else if c < 32 || c >= 127 {
            let scalar = if (128..160).contains(&c) {
                CP1252_HIGH[(c - 128) as usize]
            } else {
                u16::from(c)
            };
            out.extend_from_slice(&[
                b'\\',
                b'u',
                DIGITS[((scalar >> 12) & 15) as usize],
                DIGITS[((scalar >> 8) & 15) as usize],
                DIGITS[((scalar >> 4) & 15) as usize],
                DIGITS[(scalar & 15) as usize],
            ]);
        } else {
            out.push(c);
        }
    }
    out.push(b'"');
}

/// Quote arbitrary bytes as a JSON string literal.
pub fn json_quote(bytes: &[u8]) -> String {
    let mut out = Vec::with_capacity(bytes.len() + 2);
    json_quote_into(bytes, &mut out);
    // SAFETY: `json_quote_into` emits only ASCII bytes and validated UTF-8 spans.
    unsafe { String::from_utf8_unchecked(out) }
}

// ---- C ABI exports (platforms/android/jni/json.h) ----

/// Parses `length` bytes of text; returns `false` on malformed input.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_parse(
    json: *mut json_t,
    text: *const c_char,
    length: usize,
) -> bool {
    if json.is_null() {
        return false;
    }
    unsafe {
        *json = json_t::empty();
    }
    if text.is_null() || length == 0 {
        return false;
    }
    let bytes = unsafe { slice::from_raw_parts(text.cast::<u8>(), length) };
    let Some(count) = tokenize(bytes, None) else {
        return false;
    };
    if count == 0 || count > u32::MAX as usize {
        return false;
    }
    let tokens = unsafe { libc::calloc(count, core::mem::size_of::<json_token_t>()) }
        .cast::<json_token_t>();
    if tokens.is_null() {
        return false;
    }
    let token_slice = unsafe { slice::from_raw_parts_mut(tokens, count) };
    let _ = tokenize(bytes, Some(token_slice));
    unsafe {
        (*json).text = text;
        (*json).tokens = tokens;
        (*json).count = count as c_uint;
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_free(json: *mut json_t) {
    if json.is_null() {
        return;
    }
    unsafe {
        libc::free((*json).tokens.cast::<c_void>());
        *json = json_t::empty();
    }
}

/// The token after `index` and everything nested in it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_next(json: *const json_t, index: c_uint) -> c_uint {
    if json.is_null() {
        return index;
    }
    let (tokens, count) = unsafe { ((*json).tokens, (*json).count as usize) };
    if tokens.is_null() || count == 0 {
        return index;
    }
    let slice = unsafe { slice::from_raw_parts(tokens, count) };
    next_token(slice, index as usize) as c_uint
}

/// The value of `key` in the object at `index`, or `0` when absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_get(
    json: *const json_t,
    index: c_uint,
    key: *const c_char,
) -> c_uint {
    if json.is_null() || key.is_null() {
        return 0;
    }
    let (tokens_ptr, count) = unsafe { ((*json).tokens, (*json).count) };
    if tokens_ptr.is_null() || index >= count {
        return 0;
    }
    let tokens = unsafe { slice::from_raw_parts(tokens_ptr, count as usize) };
    if tokens[index as usize].r#type != JSON_OBJECT {
        return 0;
    }
    let members = tokens[index as usize].size;
    let mut at = index + 1;
    let mut i = 0u32;
    while i < members && at < count {
        let value = at + 1;
        if unsafe { json_equals(json, at, key) } {
            return if value < count { value } else { 0 };
        }
        at = unsafe { json_next(json, value) };
        i += 2;
    }
    0
}

/// Item `n` of the array at `index`, or `0`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_item(json: *const json_t, index: c_uint, n: c_uint) -> c_uint {
    if json.is_null() {
        return 0;
    }
    let (tokens_ptr, count) = unsafe { ((*json).tokens, (*json).count) };
    if tokens_ptr.is_null() || index >= count {
        return 0;
    }
    let tokens = unsafe { slice::from_raw_parts(tokens_ptr, count as usize) };
    if tokens[index as usize].r#type != JSON_ARRAY || n >= tokens[index as usize].size {
        return 0;
    }
    let mut at = index + 1;
    for _ in 0..n {
        at = unsafe { json_next(json, at) };
    }
    at
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_number(json: *const json_t, index: c_uint) -> f64 {
    if json.is_null() || index == 0 {
        return 0.0;
    }
    let (text, tokens_ptr, count) = unsafe { ((*json).text, (*json).tokens, (*json).count) };
    if text.is_null() || tokens_ptr.is_null() || index >= count {
        return 0.0;
    }
    let t = unsafe { &*tokens_ptr.add(index as usize) };
    if t.r#type != JSON_PRIMITIVE {
        return 0.0;
    }
    let raw = unsafe { slice::from_raw_parts(text.cast::<u8>().add(t.start), t.end - t.start) };
    parse_number_bytes(raw)
}

/// The string's unescaped UTF-8, truncated to `cap - 1` bytes; returns its length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_string(
    json: *const json_t,
    index: c_uint,
    out: *mut c_char,
    cap: usize,
) -> usize {
    if cap == 0 || out.is_null() {
        return 0;
    }
    unsafe {
        *out = 0;
    }
    if json.is_null() || index == 0 {
        return 0;
    }
    let (text, tokens_ptr, count) = unsafe { ((*json).text, (*json).tokens, (*json).count) };
    if text.is_null() || tokens_ptr.is_null() || index >= count {
        return 0;
    }
    let t = unsafe { &*tokens_ptr.add(index as usize) };
    if t.r#type != JSON_STRING {
        return 0;
    }
    let raw = unsafe { slice::from_raw_parts(text.cast::<u8>().add(t.start), t.end - t.start) };
    let dst = unsafe { slice::from_raw_parts_mut(out.cast::<u8>(), cap) };
    unescape_into_buf(raw, dst)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn json_equals(
    json: *const json_t,
    index: c_uint,
    text: *const c_char,
) -> bool {
    if json.is_null() || text.is_null() {
        return false;
    }
    let (src, tokens_ptr, count) = unsafe { ((*json).text, (*json).tokens, (*json).count) };
    if src.is_null() || tokens_ptr.is_null() || index >= count {
        return false;
    }
    let t = unsafe { &*tokens_ptr.add(index as usize) };
    if t.r#type != JSON_STRING {
        return false;
    }
    let expected = unsafe { CStr::from_ptr(text) }.to_bytes();
    let raw = unsafe { slice::from_raw_parts(src.cast::<u8>().add(t.start), t.end - t.start) };
    if raw.contains(&b'\\') {
        let mut buf = [0u8; 256];
        let n = unescape_into_buf(raw, &mut buf);
        &buf[..n] == expected
    } else {
        raw == expected
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn json_text_quoting_matches_native_contract() {
        // Exact assertions from tests/native/test_json_text.c
        let german = "M\u{00fc}ller Stra\u{00df}e \u{20ac} \u{1f697}";
        assert_eq!(json_quote(german.as_bytes()), format!("\"{german}\""));

        let legacy: &[u8] = &[0xe4, b'|', 0xdf, b'|', 0x80];
        assert_eq!(json_quote(legacy), "\"\\u00e4|\\u00df|\\u20ac\"");

        let valid_pair: &[u8] = &[0xdf, 0x80];
        assert_eq!(json_quote(valid_pair), "\"\u{07c0}\"");

        let binary: &[u8] = &[b'A', 0, 0xff, b'"', b'\\', b'\n', 0x81];
        assert_eq!(
            json_quote(binary),
            "\"A\\u0000\\u00ff\\\"\\\\\\u000a\\u0081\""
        );

        let truncated: &[u8] = &[0xc3];
        assert_eq!(json_quote(truncated), "\"\\u00c3\"");

        let overlong: &[u8] = &[0xc0, 0xaf];
        assert_eq!(json_quote(overlong), "\"\\u00c0\\u00af\"");

        assert_eq!(json_quote(&[]), "\"\"");
    }

    #[test]
    fn parse_object_array_numbers_and_escapes() {
        let text = concat!(
            r#"{"version":1,"blob":"audio","codec":"avc1.42001e","#,
            r#""width":640,"height":480,"ratio":-1.5e2,"#,
            r#""escaped":"a\nb\tc\r\"\\\/\b\f\u0041\u00e4\u20ac","#,
            r#""k\u0065y":"found","#,
            r#""frames":[[0,1,16,256],[33333,0,272,128]]}"#
        );

        // Safe Rust API
        let doc = JsonDoc::parse(text.as_bytes()).expect("valid JSON");
        assert_eq!(doc.token(0).unwrap().r#type, JSON_OBJECT);
        assert_eq!(doc.get(0, "version").and_then(|i| doc.uint32(i)), Some(1));
        assert!(doc.equals(doc.get(0, "blob").unwrap(), "audio"));
        assert_eq!(doc.string(doc.get(0, "codec").unwrap()).as_deref(), Some("avc1.42001e"));
        assert_eq!(doc.number(doc.get(0, "width").unwrap()), 640.0);
        assert_eq!(doc.number(doc.get(0, "height").unwrap()), 480.0);
        assert_eq!(doc.number(doc.get(0, "ratio").unwrap()), -150.0);
        assert_eq!(
            doc.string(doc.get(0, "escaped").unwrap()).as_deref(),
            Some("a\nb\tc\r\"\\/\x08\x0cA\u{00e4}\u{20ac}")
        );
        assert_eq!(doc.string(doc.get(0, "key").unwrap()).as_deref(), Some("found"));
        assert_eq!(doc.get(0, "missing"), None);

        let frames = doc.get(0, "frames").unwrap();
        assert_eq!(doc.token(frames).unwrap().r#type, JSON_ARRAY);
        assert_eq!(doc.token(frames).unwrap().size, 2);
        let f0 = doc.item(frames, 0).unwrap();
        let f1 = doc.item(frames, 1).unwrap();
        assert_eq!(doc.item(frames, 2), None);
        assert_eq!(doc.number(doc.item(f0, 2).unwrap()), 16.0);
        assert_eq!(doc.number(doc.item(f1, 0).unwrap()), 33333.0);
        assert_eq!(doc.number(doc.item(f1, 3).unwrap()), 128.0);

        // C ABI parity
        unsafe {
            let mut j = json_t::empty();
            assert!(json_parse(&mut j, text.as_ptr().cast(), text.len()));
            assert_eq!(j.count as usize, doc.count());

            let k_width = CString::new("width").unwrap();
            let k_key = CString::new("key").unwrap();
            let k_escaped = CString::new("escaped").unwrap();
            let k_missing = CString::new("missing").unwrap();
            let k_frames = CString::new("frames").unwrap();

            assert_eq!(json_number(&j, json_get(&j, 0, k_width.as_ptr())), 640.0);
            assert_eq!(json_get(&j, 0, k_missing.as_ptr()), 0);
            assert_eq!(json_number(&j, 0), 0.0);

            let mut out = [0 as c_char; 64];
            let n = json_string(&j, json_get(&j, 0, k_key.as_ptr()), out.as_mut_ptr(), out.len());
            assert_eq!(n, 5);
            assert_eq!(CStr::from_ptr(out.as_ptr()).to_str().unwrap(), "found");

            // Truncation never splits a multi-byte UTF-8 sequence.
            let esc_idx = json_get(&j, 0, k_escaped.as_ptr());
            let mut tiny = [0 as c_char; 14];
            let tn = json_string(&j, esc_idx, tiny.as_mut_ptr(), tiny.len());
            let s = CStr::from_ptr(tiny.as_ptr()).to_str().unwrap();
            assert_eq!(s.len(), tn);
            assert!(tn < tiny.len());
            assert!(s.starts_with("a\nb\tc\r\"\\/\x08\x0cA"));

            let f_idx = json_get(&j, 0, k_frames.as_ptr());
            let item1 = json_item(&j, f_idx, 1);
            assert_eq!(json_number(&j, json_item(&j, item1, 0)), 33333.0);

            json_free(&mut j);
            assert!(j.tokens.is_null());
            assert_eq!(j.count, 0);
        }
    }

    #[test]
    fn rejects_malformed_and_excessive_depth() {
        for bad in ["", "   ", "{", "}", "[1, 2", "\"unterminated", "\"trail\\"] {
            assert!(JsonDoc::parse(bad.as_bytes()).is_none(), "should reject {bad:?}");
        }
        // Depth 64 succeeds, depth 65 fails.
        let ok_depth = format!("{}{}", "[".repeat(64), "]".repeat(64));
        assert!(JsonDoc::parse(ok_depth.as_bytes()).is_some());
        let too_deep = format!("{}{}", "[".repeat(65), "]".repeat(65));
        assert!(JsonDoc::parse(too_deep.as_bytes()).is_none());
    }

    #[test]
    fn uint32_strict_validation() {
        let doc = JsonDoc::parse(br#"[0, 1, 4294967295, 4294967296, -1, 1.5, true, "1"]"#).unwrap();
        assert_eq!(doc.uint32(doc.item(0, 0).unwrap()), Some(0));
        assert_eq!(doc.uint32(doc.item(0, 1).unwrap()), Some(1));
        assert_eq!(doc.uint32(doc.item(0, 2).unwrap()), Some(u32::MAX));
        assert_eq!(doc.uint32(doc.item(0, 3).unwrap()), None);
        assert_eq!(doc.uint32(doc.item(0, 4).unwrap()), None);
        assert_eq!(doc.uint32(doc.item(0, 5).unwrap()), None);
        assert_eq!(doc.uint32(doc.item(0, 6).unwrap()), None);
        assert_eq!(doc.uint32(doc.item(0, 7).unwrap()), None);
    }

    #[test]
    fn quoted_strings_round_trip_through_parser() {
        let input = "M\u{00fc}ller \"quotes\" \\slash\nline2\u{20ac}";
        let json_text = format!("{{\"v\":{}}}", json_quote(input.as_bytes()));
        let doc = JsonDoc::parse(json_text.as_bytes()).unwrap();
        assert_eq!(doc.string(doc.get(0, "v").unwrap()).as_deref(), Some(input));
    }
}
