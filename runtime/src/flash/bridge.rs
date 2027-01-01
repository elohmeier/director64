//! Director/Flash value bridge and `lingo:` URL dispatcher.
//!
//! Lingo identifiers are case-insensitive; names explicitly supplied in
//! `getVariable`/`setVariable` strings retain ActionScript's versioned
//! spelling rules. MX2004 Scripting Reference, `getVariable`: the default
//! result is a string; `FALSE` preserves its type.
//!
//! Replaces `runtime/flash/flash_bridge.c`.

use core::ffi::{c_char, c_uint};

use crate::c_abi::{
    DG_SPRITES, LV_AVM_BOOLEAN, LV_AVM_NULL, LV_COLOR, LV_LIST, LV_PROPLIST, LV_SPRITE, LV_SYMBOL,
    LV_VOID, dg_avm1_callable, dg_avm1_external_key, dg_avm1_flags, dg_avm1_get, dg_avm1_globals,
    dg_avm1_invoke, dg_avm1_null, dg_avm1_object, dg_avm1_own_set, dg_avm1_owns, dg_avm1_set,
    dg_avm1_string, dg_avm1_t, dg_avm1_values, dg_error, dg_flash_named, dg_flash_object,
    dg_flash_object_instance, dg_flash_root, dg_flash_sync, dg_flash_target, dg_flash_vm,
    dg_flash_vm_for_object, dg_member, dg_runtime_t, lv_at, lv_count, lv_cstr, lv_fail, lv_get,
    lv_global_id, lv_literal, lv_num, lv_reference, lv_root_span_t, lv_runtime_t, lv_set, lv_t,
    lv_text, lv_truth,
};
use crate::c_helpers::{cstr_bytes, cstr_eq, cstr_eq_ci, lv_id, lv_type, write_c_buf};

#[inline]
fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

fn write_u32_c_buf(dst: &mut [c_char], mut n: u32) {
    let mut tmp = [0u8; 16];
    let mut i = tmp.len();
    loop {
        i -= 1;
        tmp[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    write_c_buf(dst, &tmp[i..]);
}

unsafe fn d10_avm_from_lingo(vm: *mut dg_avm1_t, value: lv_t, depth: u32) -> lv_t {
    unsafe {
        let r = dg_avm1_values(vm);
        if depth >= 32 {
            lv_fail(r, c"Flash argument nesting exceeds 32 levels".as_ptr());
            return 0;
        }
        let kind = lv_type(value);
        if kind == LV_VOID {
            return dg_avm1_null();
        }
        if kind == LV_COLOR {
            return lv_num(f64::from(lv_id(crate::lingo::color_snapshot(r, value)) as u32));
        }
        if kind == LV_SYMBOL {
            return lv_text(r, lv_cstr(r, value), false);
        }
        if kind != LV_LIST && kind != LV_PROPLIST {
            return value;
        }
        if dg_avm1_owns(vm, value) {
            return value;
        }
        let ctor_name = if kind == LV_LIST {
            c"Array".as_ptr()
        } else {
            c"Object".as_ptr()
        };
        let constructor = dg_avm1_get(vm, dg_avm1_globals(vm), ctor_name);
        let object = dg_avm1_object(vm, dg_avm1_get(vm, constructor, c"prototype".as_ptr()));
        if kind == LV_LIST {
            dg_avm1_own_set(vm, object, c"length".as_ptr(), lv_num(0.0));
        }
        let held = [value, object];
        let mut span = lv_root_span_t {
            next: (*r).external_roots,
            values: held.as_ptr(),
            count: 2,
        };
        (*r).external_roots = &mut span;
        let count = lv_count(r, value);
        for i in 0..count {
            if (*r).failed {
                break;
            }
            let mut key = [0 as c_char; 1024];
            let item = if kind == LV_LIST {
                write_u32_c_buf(&mut key, i);
                lv_at(r, value, i + 1)
            } else {
                let name = lv_cstr(r, lv_at(r, value, i * 2 + 1));
                let name_bytes = cstr_bytes(name);
                if name_bytes.len() >= key.len() {
                    lv_fail(
                        r,
                        c"Flash argument property name exceeds 1023 bytes".as_ptr(),
                    );
                    break;
                }
                write_c_buf(&mut key, name_bytes);
                lv_at(r, value, i * 2 + 2)
            };
            let converted = d10_avm_from_lingo(vm, item, depth + 1);
            dg_avm1_set(vm, object, key.as_ptr(), converted);
        }
        if kind == LV_LIST {
            dg_avm1_own_set(vm, object, c"length".as_ptr(), lv_num(f64::from(count)));
            dg_avm1_flags(vm, object, c"length".as_ptr(), 1, 0);
        }
        (*r).external_roots = span.next;
        object
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_d10_avm_to_lingo(value: lv_t) -> lv_t {
    unsafe {
        if lv_type(value) == LV_AVM_BOOLEAN {
            return lv_num(if lv_id(value) != 0 { 1.0 } else { 0.0 });
        }
        if lv_type(value) == LV_AVM_NULL {
            return 0;
        }
        value
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_d10_avm_receiver(
    d: *mut dg_runtime_t,
    receiver: lv_t,
    object: *mut lv_t,
) -> *mut dg_avm1_t {
    unsafe {
        if lv_type(receiver) == LV_PROPLIST {
            let vm = dg_flash_vm_for_object(d, receiver);
            if !vm.is_null() {
                *object = receiver;
                return vm;
            }
        }
        if lv_type(receiver) == LV_SPRITE {
            let id = lv_id(receiver);
            if id > 0 && (id as u32) < DG_SPRITES {
                let m = dg_member(d, (*d).sprites[id as usize].value.member);
                if !m.is_null() && (*m).source_xtra == 1 && (*m).flash_clip_count != 0 {
                    dg_flash_sync(d);
                    let root = dg_flash_root(d, id as c_uint);
                    if !root.is_null() {
                        *object = dg_flash_object(root);
                        return dg_flash_vm(root);
                    }
                }
            }
        }
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_d10_avm_property(
    d: *mut dg_runtime_t,
    vm: *mut dg_avm1_t,
    object: lv_t,
    name: *const c_char,
) -> lv_t {
    unsafe {
        let instance = dg_flash_object_instance(d, object);
        let child = dg_flash_named(instance, name, true);
        if !child.is_null() {
            return dg_flash_object(child);
        }
        let mut key = [0 as c_char; 1024];
        dg_avm1_external_key(vm, object, name, key.as_mut_ptr(), key.len() as c_uint);
        const ALIASES: [&[u8]; 11] = [
            b"htmlText",
            b"textHeight",
            b"textWidth",
            b"maxChars",
            b"wordWrap",
            b"autoSize",
            b"multiline",
            b"backgroundColor",
            b"borderColor",
            b"embedFonts",
            b"selectable",
        ];
        for alias in ALIASES {
            if cstr_eq_ci(name, alias) {
                write_c_buf(&mut key, alias);
                break;
            }
        }
        dg_avm1_get(vm, object, key.as_ptr())
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_d10_avm_property_get(
    r: *mut lv_runtime_t,
    object: lv_t,
    name: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let vm = dg_flash_vm_for_object(d, object);
        if vm.is_null() {
            return false;
        }
        *out = dg_d10_avm_to_lingo(dg_d10_avm_property(d, vm, object, name));
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_d10_avm_property_set(
    r: *mut lv_runtime_t,
    object: lv_t,
    name: *const c_char,
    value: lv_t,
) -> bool {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let vm = dg_flash_vm_for_object(d, object);
        if vm.is_null() {
            return false;
        }
        let mut key = [0 as c_char; 1024];
        dg_avm1_external_key(vm, object, name, key.as_mut_ptr(), key.len() as c_uint);
        if cstr_eq_ci(name, b"htmlText") {
            write_c_buf(&mut key, b"htmlText");
        }
        let converted = d10_avm_from_lingo(vm, value, 0);
        dg_avm1_set(vm, object, key.as_ptr(), converted);
        true
    }
}

unsafe fn d10_avm_path(
    _d: *mut dg_runtime_t,
    vm: *mut dg_avm1_t,
    root: lv_t,
    path: *const c_char,
    owner: *mut lv_t,
    key: &mut [c_char; 1024],
) -> bool {
    unsafe {
        *owner = root;
        let bytes = cstr_bytes(path);
        let len = bytes.len();
        if len >= 1024 {
            lv_fail(
                dg_avm1_values(vm),
                c"Flash variable path exceeds 1023 bytes".as_ptr(),
            );
            return false;
        }
        let mut buf = [0u8; 1024];
        buf[..len].copy_from_slice(bytes);
        let mut start = 0usize;
        while start < len && buf[start] == b'/' {
            start += 1;
        }
        loop {
            let end = buf[start..len]
                .iter()
                .position(|&ch| ch == b'.' || ch == b'/' || ch == b':')
                .map(|off| start + off);
            if let Some(pos) = end {
                buf[pos] = 0;
            }
            if buf[start] == 0 {
                lv_fail(
                    dg_avm1_values(vm),
                    c"Flash variable path has empty component".as_ptr(),
                );
                return false;
            }
            let Some(pos) = end else {
                write_c_buf(key, &buf[start..len]);
                return true;
            };
            let comp = &buf[start..pos];
            if comp == b"_root" || comp == b"_level0" {
                *owner = root;
            } else if comp != b"this" {
                *owner = dg_avm1_get(vm, *owner, buf.as_ptr().add(start) as *const c_char);
            }
            if lv_type(*owner) != LV_PROPLIST {
                return false;
            }
            start = pos + 1;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_d10_avm_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if argc == 0 {
            return false;
        }
        let mut object: lv_t = 0;
        let vm = dg_d10_avm_receiver(d, *a, &mut object);
        if vm.is_null() {
            return false;
        }
        let r = (*d).values;
        if (cstr_eq_ci(name, b"getVariable") || cstr_eq_ci(name, b"setVariable")) && argc >= 2 {
            let mut owner: lv_t = 0;
            let mut key = [0 as c_char; 1024];
            if !d10_avm_path(d, vm, object, lv_cstr(r, *a.add(1)), &mut owner, &mut key) {
                *out = 0;
                return true;
            }
            if cstr_eq_ci(name, b"setVariable") {
                if argc < 3 {
                    lv_fail(r, c"Flash setVariable requires a value".as_ptr());
                    return true;
                }
                let converted = d10_avm_from_lingo(vm, *a.add(2), 0);
                dg_avm1_set(vm, owner, key.as_ptr(), converted);
                *out = 0;
            } else {
                let value = dg_avm1_get(vm, owner, key.as_ptr());
                *out = if argc < 3 || lv_truth(r, *a.add(2)) {
                    dg_avm1_string(vm, value)
                } else {
                    dg_d10_avm_to_lingo(value)
                };
            }
            return true;
        }
        if (cstr_eq_ci(name, b"setFlashProperty") || cstr_eq_ci(name, b"getFlashProperty"))
            && argc >= 3
        {
            let instance = dg_flash_object_instance(d, object);
            let target = dg_flash_target(instance, lv_cstr(r, *a.add(1)));
            if target == 0 {
                *out = 0;
                return true;
            }
            let prop_bytes = cstr_bytes(lv_cstr(r, *a.add(2)));
            let mut key = [0 as c_char; 128];
            let mut pos = 0usize;
            if prop_bytes.first() != Some(&b'_') {
                key[pos] = b'_' as c_char;
                pos += 1;
            }
            for &b in prop_bytes {
                if pos + 1 >= key.len() {
                    break;
                }
                key[pos] = b.to_ascii_lowercase() as c_char;
                pos += 1;
            }
            key[pos] = 0;
            if cstr_eq(key.as_ptr(), b"_posx") {
                write_c_buf(&mut key, b"_x");
            } else if cstr_eq(key.as_ptr(), b"_posy") {
                write_c_buf(&mut key, b"_y");
            }
            if cstr_eq_ci(name, b"setFlashProperty") {
                if argc < 4 {
                    lv_fail(r, c"Flash setFlashProperty requires a value".as_ptr());
                    return true;
                }
                let converted = d10_avm_from_lingo(vm, *a.add(3), 0);
                dg_avm1_set(vm, target, key.as_ptr(), converted);
                *out = 0;
            } else {
                *out = dg_d10_avm_to_lingo(dg_avm1_get(vm, target, key.as_ptr()));
            }
            return true;
        }
        let function = dg_d10_avm_property(d, vm, object, name);
        if !dg_avm1_callable(vm, function) {
            return false;
        }
        if argc > 65 {
            lv_fail(r, c"Flash call exceeds 64 arguments".as_ptr());
            return true;
        }
        let mut converted: [lv_t; 64] = [0; 64];
        let converted_ptr = core::ptr::addr_of_mut!(converted) as *mut lv_t;
        let mut span = lv_root_span_t {
            next: (*r).external_roots,
            values: converted_ptr as *const lv_t,
            count: argc - 1,
        };
        (*r).external_roots = &mut span;
        for i in 1..argc {
            if (*r).failed {
                break;
            }
            let val = d10_avm_from_lingo(vm, *a.add(i as usize), 0);
            converted_ptr.add((i - 1) as usize).write(val);
        }
        let mut result: lv_t = 0;
        if !(*r).failed {
            dg_avm1_invoke(
                vm,
                function,
                object,
                argc - 1,
                converted_ptr as *const lv_t,
                65536,
                &mut result,
            );
        }
        (*r).external_roots = span.next;
        *out = dg_d10_avm_to_lingo(result);
        true
    }
}

unsafe fn flash_lingo_space(mut p: *const c_char) -> *const c_char {
    unsafe {
        while is_c_space(*p as u8) {
            p = p.add(1);
        }
        p
    }
}

unsafe fn flash_lingo_name(source: &mut *const c_char, out: &mut [c_char]) -> bool {
    unsafe {
        let mut p = flash_lingo_space(*source);
        let first = *p as u8;
        if !first.is_ascii_alphabetic() && first != b'_' {
            return false;
        }
        let mut n = 0usize;
        loop {
            let b = *p as u8;
            if !b.is_ascii_alphanumeric() && b != b'_' {
                break;
            }
            if n + 1 == out.len() {
                return false;
            }
            out[n] = b.to_ascii_lowercase() as c_char;
            n += 1;
            p = p.add(1);
        }
        out[n] = 0;
        *source = flash_lingo_space(p);
        true
    }
}

unsafe fn flash_lingo_literal(
    r: *mut lv_runtime_t,
    source: &mut *const c_char,
    value: &mut lv_t,
    argument: bool,
) -> bool {
    unsafe {
        let mut p = flash_lingo_space(*source);
        let start = p;
        let mut quote = false;
        let mut bracket: u32 = 0;
        while *p != 0 {
            let ch = *p as u8;
            if ch == b'"' {
                quote = !quote;
            } else if !quote {
                if ch == b'[' {
                    bracket += 1;
                } else if ch == b']' {
                    if bracket == 0 {
                        return false;
                    }
                    bracket -= 1;
                } else if bracket == 0 && argument && (ch == b',' || ch == b')') {
                    break;
                }
            }
            p = p.add(1);
        }
        let len = p.offset_from(start) as usize;
        if quote || bracket != 0 || len == 0 || len >= 1024 {
            return false;
        }
        let mut text = [0 as c_char; 1024];
        core::ptr::copy_nonoverlapping(start, text.as_mut_ptr(), len);
        text[len] = 0;
        *value = lv_literal(r, text.as_ptr());
        if *value == 0 && !cstr_eq_ci(text.as_ptr(), b"void") {
            return false;
        }
        *source = flash_lingo_space(p);
        true
    }
}

unsafe fn try_flash_lingo_url(r: *mut lv_runtime_t, expr: *const c_char) -> bool {
    unsafe {
        let mut p = flash_lingo_space(expr);
        let mut name = [0 as c_char; 128];
        let mut property = [0 as c_char; 128];
        if !flash_lingo_name(&mut p, &mut name) {
            return false;
        }
        if *p as u8 == b'(' {
            // Public reference constructors use the ordinary Director services.
            let name_bytes = cstr_bytes(name.as_ptr());
            if !matches!(
                name_bytes,
                b"sound" | b"sprite" | b"member" | b"field" | b"castlib"
            ) {
                return false;
            }
            let mut first: lv_t = 0;
            let mut second: lv_t = 0;
            p = p.add(1);
            if !flash_lingo_literal(r, &mut p, &mut first, true) {
                return false;
            }
            if *p as u8 == b',' {
                p = p.add(1);
                if !flash_lingo_literal(r, &mut p, &mut second, true) {
                    return false;
                }
            }
            if *p as u8 != b')' {
                return false;
            }
            p = p.add(1);
            let mut owner = lv_reference(r, name.as_ptr(), first, second);
            p = flash_lingo_space(p);
            if *p as u8 != b'.' {
                return false;
            }
            p = p.add(1);
            if !flash_lingo_name(&mut p, &mut property) {
                return false;
            }
            while *p as u8 == b'.' {
                owner = lv_get(r, core::ptr::null_mut(), property.as_ptr(), owner);
                p = p.add(1);
                if !flash_lingo_name(&mut p, &mut property) {
                    return false;
                }
            }
            if *p as u8 != b'=' {
                return false;
            }
            p = p.add(1);
            let mut value: lv_t = 0;
            if !flash_lingo_literal(r, &mut p, &mut value, false) || *p != 0 {
                return false;
            }
            lv_set(r, core::ptr::null_mut(), property.as_ptr(), owner, value);
            true
        } else {
            let global = lv_global_id(r, name.as_ptr());
            if global < 0 {
                return false;
            }
            if *p as u8 != b'=' {
                return false;
            }
            p = p.add(1);
            let mut value: lv_t = 0;
            if !flash_lingo_literal(r, &mut p, &mut value, false) || *p != 0 {
                return false;
            }
            (*r).globals[global as usize] = value;
            true
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_lingo_url(d: *mut dg_runtime_t, url: *const c_char) -> bool {
    unsafe {
        if !cstr_bytes(url).starts_with(b"lingo:") {
            return false;
        }
        let r = (*d).values;
        if try_flash_lingo_url(r, url.add(6)) {
            return true;
        }
        if let Some(trace) = (*d).platform.trace {
            trace((*d).context, url);
        }
        dg_error(
            d,
            c"unsupported Flash Lingo expression".as_ptr(),
            url.add(6),
        );
        true
    }
}
