//! Opt-in worker-local diagnostics. Neither pointers nor host handles enter the trace.
use crate::c_abi::lv_frame;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, VecDeque},
    ffi::{CStr, CString, c_char},
    fmt::Write,
};

const EVENTS: usize = 8192;
const FEATURES: usize = 65536;
const INPUTS: usize = 200000;
#[derive(Default)]
struct Log {
    seed: Option<u32>,
    initial: Vec<u8>,
    inputs: Vec<(String, u32)>,
    events: VecDeque<String>,
    features: BTreeSet<String>,
    dropped: usize,
    incomplete: bool,
    tick: u32,
    result: CString,
}

thread_local! {
    static MODE: Cell<u8> = const { Cell::new(0) };
    static LOG: RefCell<Log> = RefCell::default();
}

#[inline]
pub fn recording() -> bool {
    MODE.get() == 3
}

pub fn configure(mode: u8) {
    LOG.with_borrow_mut(|log| *log = Log::default());
    MODE.set(mode);
}

fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.encode_utf16() {
        if (32..127).contains(&c) && c != 34 && c != 92 {
            out.push(c as u8 as char);
        } else {
            let _ = write!(out, "\\u{c:04x}");
        }
    }
    out.push('"');
    out
}

pub fn boot(seed: u32, flash: &[u8]) {
    if recording() {
        LOG.with_borrow_mut(|l| {
            if let Some(old) = l.seed {
                l.incomplete |= old != seed;
                l.push("reboot".into(), false);
            } else {
                l.seed = Some(seed);
                l.initial = flash.to_vec();
            }
        });
    }
}
impl Log {
    fn push(&mut self, input: String, repeat: bool) {
        if repeat
            && let Some((last, n)) = self.inputs.last_mut()
            && *last == input
            && *n < 100000
        {
            *n += 1;
        } else if self.inputs.len() >= INPUTS {
            self.incomplete = true;
        } else {
            self.inputs.push((input, if repeat { 1 } else { 0 }));
        }
    }
    fn event(&mut self, s: String) {
        if self.events.len() == EVENTS {
            self.events.pop_front();
            self.dropped += 1;
        }
        self.events.push_back(format!("{} {s}", self.tick));
    }
}
pub fn input(s: String, repeat: bool) {
    LOG.with_borrow_mut(|l| l.push(s, repeat));
}
pub fn incomplete() {
    if recording() {
        LOG.with_borrow_mut(|l| l.incomplete = true);
    }
}
#[inline]
pub fn tick(t: u32) {
    if MODE.get() >= 2 {
        LOG.with_borrow_mut(|l| l.tick = t);
    }
}
#[inline]
pub fn event(f: impl FnOnce() -> String) {
    if MODE.get() >= 2 {
        LOG.with_borrow_mut(|l| l.event(f()));
    }
}
pub unsafe fn name(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}
pub unsafe fn handler_id(f: *const lv_frame) -> String {
    unsafe {
        if f.is_null() || (*f).handler.is_null() {
            return String::from("-");
        }
        let h = &*(*f).handler;
        let movie = if (*f).movie.is_null() {
            String::new()
        } else {
            name((*(*f).movie).name)
        };
        format!(
            "{movie}/{}/{}/{}/{}",
            name(h.cast),
            h.member,
            name(h.kind),
            name(h.name)
        )
    }
}
#[inline]
pub fn coverage(f: impl FnOnce() -> String) {
    if matches!(MODE.get(), 1 | 2) {
        feature(f);
    }
}

#[inline]
pub fn feature(f: impl FnOnce() -> String) {
    let mode = MODE.get();
    if mode == 0 {
        return;
    }
    LOG.with_borrow_mut(|l| {
        let s = f();
        if mode >= 2 {
            l.event(s.clone());
        }
        if mode != 3 {
            if l.features.len() < FEATURES {
                l.features.insert(s);
            } else if !l.features.contains(&s) {
                l.incomplete = true;
            }
        }
    });
}
fn strings<'a>(items: impl Iterator<Item = &'a String>) -> String {
    items.map(|s| quote(s)).collect::<Vec<_>>().join(",")
}
pub fn export() -> *const c_char {
    LOG.with_borrow_mut(|l| {
        let mut out = format!(
            "{{\"events\":[{}],\"features\":[{}],\"dropped\":{},\"incomplete\":{}",
            strings(l.events.iter()),
            strings(l.features.iter()),
            l.dropped,
            l.incomplete
        );
        if let Some(seed) = l.seed {
            let _ = write!(
                out,
                ",\"seed\":{seed},\"flash_bytes\":{},\"flash\":[",
                l.initial.len()
            );
            let mut first = true;
            for (i, chunk) in l.initial.chunks(256).enumerate() {
                if chunk.iter().all(|&b| b == 255) {
                    continue;
                }
                if !first {
                    out.push(',');
                }
                first = false;
                let _ = write!(out, "[{},\"", i * 256);
                for b in chunk {
                    let _ = write!(out, "{b:02x}");
                }
                out.push_str("\"]");
            }
            out.push_str("],\"commands\":[");
            for (i, (cmd, n)) in l.inputs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if *n > 0 {
                    out.push_str(&quote(&format!("step {n} {cmd}")));
                } else {
                    out.push_str(&quote(cmd));
                }
            }
            out.push(']');
        } else {
            l.features.clear();
            l.events.clear();
            l.dropped = 0;
        }
        out.push_str("}\n");
        l.result = CString::new(out).unwrap();
        l.result.as_ptr()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_repeatable() {
        configure(3);
        boot(42, &[0, 255]);
        for _ in 0..3 {
            input("4 5 1".into(), true);
        }
        input("text 3 \"ö".into(), false);
        for i in 0..=EVENTS {
            event(|| i.to_string());
        }
        for _ in 0..2 {
            let json = unsafe { CStr::from_ptr(export()) }.to_str().unwrap();
            assert!(json.contains(r#""dropped":1"#));
            assert!(json.contains(r#""flash":[[0,"00ff"]]"#));
            assert!(json.contains(r#"["step 3 4 5 1","text 3 \u0022\u00f6"]"#));
        }
        configure(1);
        for _ in 0..2 {
            feature(|| "handler/demo".into());
        }
        assert!(
            unsafe { CStr::from_ptr(export()) }
                .to_str()
                .unwrap()
                .contains(r#""features":["handler/demo"]"#)
        );
        assert!(
            !unsafe { CStr::from_ptr(export()) }
                .to_str()
                .unwrap()
                .contains("demo")
        );
        configure(0);
    }
}
