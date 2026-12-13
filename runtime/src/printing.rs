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

struct OverrideDocs(*const print_document_t, usize);
unsafe impl Send for OverrideDocs {}

static DEFAULT_DOCS: SyncDocs = SyncDocs([EMPTY_DOC; 16]);
static OVERRIDE_DOCS: Mutex<Option<OverrideDocs>> = Mutex::new(None);

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_print_set_documents(docs: *const print_document_t, count: u32) {
    let mut guard = OVERRIDE_DOCS.lock().unwrap();
    if docs.is_null() || count == 0 {
        *guard = None;
    } else {
        *guard = Some(OverrideDocs(docs, count as usize));
    }
}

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
    let sel = SELECTED.load(Ordering::Relaxed) as usize;
    if sel == 0 {
        return core::ptr::null();
    }
    if let Some(OverrideDocs(ptr, count)) = *OVERRIDE_DOCS.lock().unwrap() {
        if sel <= count {
            return unsafe { ptr.add(sel - 1) };
        }
        return core::ptr::null();
    }
    if sel <= 16 {
        &DEFAULT_DOCS.0[sel - 1]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::c_abi::{INPUT_A, lv_init_profile, lv_num, lv_services_t, lv_text};
    use crate::c_helpers::lv_numeric;
    use core::ffi::CStr;
    use core::sync::atomic::AtomicU32;

    static FORWARDED: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn fallback(
        _r: *mut lv_runtime_t,
        _name: *const c_char,
        _argc: u32,
        _a: *const lv_t,
        out: *mut lv_t,
        _yield_flag: *mut bool,
    ) -> bool {
        FORWARDED.fetch_add(1, Ordering::Relaxed);
        unsafe { *out = lv_num(99.0) };
        true
    }

    #[test]
    fn printing_document_selection_forwarding_and_pause_dismissal() {
        unsafe {
            let urls: [std::ffi::CString; 16] = core::array::from_fn(|i| {
                std::ffi::CString::new(format!("http://example.test/{}.pdf", i + 1)).unwrap()
            });
            let titles: [std::ffi::CString; 16] = core::array::from_fn(|i| {
                std::ffi::CString::new(format!("Document {}", i + 1)).unwrap()
            });
            let docs: [print_document_t; 16] = core::array::from_fn(|i| {
                let mut bits = [0u8; 301];
                bits[0] = 128;
                print_document_t {
                    title: titles[i].as_ptr(),
                    url: urls[i].as_ptr(),
                    modules: 21,
                    bits,
                }
            });
            game_print_set_documents(docs.as_ptr(), 16);
            FORWARDED.store(0, Ordering::Relaxed);

            let mut values = Box::<lv_runtime_t>::new(core::mem::zeroed());
            let mut init = |v: &mut lv_runtime_t| {
                let mut services: lv_services_t = core::mem::zeroed();
                services.call = Some(fallback);
                let mut prof: crate::c_abi::dg_profile_t = core::mem::zeroed();
                prof.version = 500;
                lv_init_profile(v, prof, services, core::ptr::null_mut(), core::ptr::null(), 0, 42);
                game_print_init(v);
            };
            let request = |v: &mut lv_runtime_t, book: &CStr, chapter: f64| {
                let args = [lv_text(v, book.as_ptr(), false), lv_num(chapter)];
                let mut out: lv_t = 0;
                let mut yield_flag = false;
                let call = v.services.call.unwrap();
                assert!(call(v, c"director64_print".as_ptr(), 2, args.as_ptr(), &mut out, &mut yield_flag));
                assert!(!yield_flag);
            };

            init(&mut values);
            game_print_init(&mut *values);
            let mut out: lv_t = 0;
            let mut yield_flag = false;
            assert!(values.services.call.unwrap()(
                &mut *values,
                c"unrelated".as_ptr(),
                0,
                core::ptr::null(),
                &mut out,
                &mut yield_flag
            ));
            assert_eq!(FORWARDED.load(Ordering::Relaxed), 1);
            assert_eq!(lv_numeric(out), 99.0);

            let neutral = input_sample_t { connected: true, ..core::mem::zeroed() };
            let b = input_sample_t { connected: true, buttons: INPUT_B as u16, ..core::mem::zeroed() };
            let a = input_sample_t { connected: true, buttons: INPUT_A as u16, ..core::mem::zeroed() };
            let disconnected: input_sample_t = core::mem::zeroed();

            for id in 1u32..=16 {
                let book = if id <= 8 { c"BAS" } else { c"REZ" };
                request(&mut values, book, ((id - 1) % 8 + 1) as f64);
                assert!(!values.failed && game_print_id() == id && game_print_paused());
                let doc = game_print_document();
                let url = CStr::from_ptr((*doc).url).to_str().unwrap();
                assert_eq!(url, format!("http://example.test/{id}.pdf"));
                assert!(game_print_module(doc, 0, 0));
                assert!(!game_print_module(doc, 1, 0));
                assert!(!game_print_module(doc, 49, 0));
                assert!(game_print_input(&b) && game_print_id() == id);
                assert!(game_print_input(&neutral));
                for _ in 0..1000 {
                    assert!(game_print_input(&a));
                }
                assert_eq!(game_print_id(), id);
                assert!(game_print_input(&disconnected) && game_print_id() == id);
                assert!(game_print_input(&b) && game_print_id() == 0 && game_print_paused());
                assert!(game_print_input(&b) && game_print_paused());
                assert!(game_print_input(&a) && game_print_paused());
                assert!(game_print_input(&neutral) && !game_print_paused());
                assert!(!game_print_input(&neutral));
            }
            for invalid in [0.0, 9.0, 1.5, f64::NAN, f64::INFINITY] {
                init(&mut values);
                request(&mut values, c"BAS", invalid);
                assert!(values.failed && !game_print_paused());
            }
            init(&mut values);
            request(&mut values, c"OTHER", 1.0);
            assert!(values.failed && !game_print_paused());
            game_print_set_documents(core::ptr::null(), 0);
        }
    }
}
