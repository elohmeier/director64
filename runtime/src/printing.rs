//! Löwenzahn printing service: document selection, service forwarding, and pause/dismissal.
//!
//! Replaces `runtime/session/printing.c`.

use core::ffi::c_char;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use crate::c_abi::{
    INPUT_B, input_sample_t, lv_cstr, lv_fail, lv_number, lv_runtime_t, lv_script_fail, lv_t,
    print_document_t,
};
use crate::c_helpers::cstr_eq;

type CallFn = unsafe extern "C" fn(
    *mut lv_runtime_t,
    *const c_char,
    u32,
    *const lv_t,
    *mut lv_t,
    *mut bool,
) -> bool;

static SOURCE_CALL: Mutex<Option<CallFn>> = Mutex::new(None);
static SELECTED: AtomicU32 = AtomicU32::new(0);
static OPENING: AtomicBool = AtomicBool::new(false);
static CLOSING: AtomicBool = AtomicBool::new(false);

const EMPTY_DOC: print_document_t = print_document_t {
    title: c"".as_ptr(),
    url: c"".as_ptr(),
    modules: 0,
    bits: [0u8; 301],
};

struct SyncDocs([print_document_t; 16]);
unsafe impl Sync for SyncDocs {}

static DEFAULT_DOCS: SyncDocs = SyncDocs([EMPTY_DOC; 16]);

unsafe extern "C" fn print_call(
    r: *mut lv_runtime_t,
    name: *const c_char,
    argc: u32,
    args: *const lv_t,
    out: *mut lv_t,
    yield_flag: *mut bool,
) -> bool {
    unsafe {
        if !cstr_eq(name, b"director64_print") {
            let prev = *SOURCE_CALL.lock().unwrap();
            return match prev {
                Some(f) => f(r, name, argc, args, out, yield_flag),
                None => false,
            };
        }
        if argc != 2 {
            lv_fail(r, c"invalid print request".as_ptr());
            return true;
        }
        if SELECTED.load(Ordering::Relaxed) != 0 || CLOSING.load(Ordering::Relaxed) {
            lv_script_fail(r, c"print already in progress".as_ptr());
            return true;
        }
        let a = core::slice::from_raw_parts(args, 2);
        let book = lv_cstr(r, a[0]);
        let chapter = lv_number(r, a[1]);
        let is_bas = cstr_eq(book, b"BAS");
        let is_rez = cstr_eq(book, b"REZ");
        if (!is_bas && !is_rez)
            || !chapter.is_finite()
            || !(1.0..=8.0).contains(&chapter)
            || chapter.floor() != chapter
        {
            lv_script_fail(r, c"unknown print document".as_ptr());
            return true;
        }
        let id = (if is_bas { 0u32 } else { 8u32 }) + chapter as u32;
        SELECTED.store(id, Ordering::Relaxed);
        OPENING.store(true, Ordering::Relaxed);
        *out = 0;
        *yield_flag = false;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_print_init(r: *mut lv_runtime_t) {
    unsafe {
        SELECTED.store(0, Ordering::Relaxed);
        OPENING.store(false, Ordering::Relaxed);
        CLOSING.store(false, Ordering::Relaxed);
        let cur = (*r).services.call;
        if cur.map(|f| f as usize) != Some(print_call as *const () as usize) {
            *SOURCE_CALL.lock().unwrap() = cur;
        }
        (*r).services.call = Some(print_call);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn game_print_id() -> u32 {
    SELECTED.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "C" fn game_print_document() -> *const print_document_t {
    let sel = SELECTED.load(Ordering::Relaxed);
    if sel != 0 && sel <= 16 {
        &DEFAULT_DOCS.0[(sel - 1) as usize]
    } else {
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn game_print_paused() -> bool {
    SELECTED.load(Ordering::Relaxed) != 0 || CLOSING.load(Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_print_input(sample: *const input_sample_t) -> bool {
    if !game_print_paused() {
        return false;
    }
    let s = unsafe { &*sample };
    if !s.connected {
        return true;
    }
    let neutral = s.buttons == 0
        && s.stick_x > -20
        && s.stick_x < 20
        && s.stick_y > -20
        && s.stick_y < 20;
    if CLOSING.load(Ordering::Relaxed) {
        if neutral {
            CLOSING.store(false, Ordering::Relaxed);
        }
    } else if OPENING.load(Ordering::Relaxed) {
        if neutral {
            OPENING.store(false, Ordering::Relaxed);
        }
    } else if (u32::from(s.buttons) & INPUT_B) != 0 {
        SELECTED.store(0, Ordering::Relaxed);
        CLOSING.store(true, Ordering::Relaxed);
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_print_module(
    doc: *const print_document_t,
    x: u32,
    y: u32,
) -> bool {
    if doc.is_null() {
        return false;
    }
    let d = unsafe { &*doc };
    if x >= d.modules || y >= d.modules {
        return false;
    }
    let bit = (y * d.modules + x) as usize;
    let byte = bit / 8;
    byte < d.bits.len() && (d.bits[byte] & (1u8 << (7 - (bit % 8)))) != 0
}
