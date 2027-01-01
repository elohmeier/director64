//! Persistent per-game save storage, read-only installation files, virtual
//! folder listings, and legacy flash-image migration.
//!
//! Replaces `runtime/storage/saves.c`, reading per-game configuration from
//! `crate::profile::active_profile()` instead of compile-time `game_profile.h`
//! macros.
//!
//! The save image holds two ping-pong generations (`save_slot_bytes` each,
//! 64 KiB by default, up to 16 MiB); a write commits a whole new generation to
//! the slot not in use and reads it back, so a failed write leaves the previous
//! generation intact. A generation is a 32-byte header (`"D64S"`, version 1,
//! generation, used bytes, CRC-32 with the CRC field as zero, entry count) and
//! its entries: a 1-byte name length, the lowercase name, a u32 length, and the
//! payload bytes, all integers big-endian.

use core::cell::UnsafeCell;
use core::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::Mutex;

use crate::c_abi::{
    SAVE_BLANK, SAVE_CORRUPT, SAVE_IO_ERROR, SAVE_VALID, save_backend_t, save_status_t,
};
use crate::c_helpers::cstr_bytes;
use crate::profile::active_profile;

const MIN_SLOT: usize = 65_536;
const MAX_SLOT: usize = 16 * 1024 * 1024;
const LEGACY_SLOT: usize = 65_536;
const HEADER: usize = 32;
const NAME: usize = 64;
const MAGIC: &[u8; 4] = b"D64S";

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0u32;
    while i < 256 {
        let mut c = i;
        let mut b = 0;
        while b < 8 {
            c = (c >> 1) ^ (0xedb8_8320u32 & 0u32.wrapping_sub(c & 1));
            b += 1;
        }
        table[i as usize] = c;
        i += 1;
    }
    table
};

struct SyncBuf<const N: usize>(UnsafeCell<[u8; N]>);
unsafe impl<const N: usize> Sync for SyncBuf<N> {}

impl<const N: usize> SyncBuf<N> {
    const fn new() -> Self {
        Self(UnsafeCell::new([0u8; N]))
    }

    /// SAFETY: Caller must serialize mutations (e.g. hold `STORE` or a lock).
    unsafe fn write_bytes(&self, bytes: &[u8]) -> *const c_char {
        let buf = unsafe { &mut *self.0.get() };
        let n = bytes.len().min(N - 1);
        buf[..n].copy_from_slice(&bytes[..n]);
        buf[n] = 0;
        buf.as_ptr().cast::<c_char>()
    }

    /// SAFETY: Caller must hold `STORE` lock.
    unsafe fn write_child(&self, name: &[u8], is_dir: bool) -> *const c_char {
        let buf = unsafe { &mut *self.0.get() };
        let max_name = N - 1 - usize::from(is_dir);
        let n = name.len().min(max_name);
        buf[..n].copy_from_slice(&name[..n]);
        if is_dir {
            buf[n] = b'\\';
            buf[n + 1] = 0;
        } else {
            buf[n] = 0;
        }
        buf.as_ptr().cast::<c_char>()
    }
}

struct Store {
    backend: save_backend_t,
    status: save_status_t,
    slot: i32,
    generation: u32,
    used: u32,
    count: u32,
    data: Vec<u8>,
}

// SAFETY: Access to `Store` is serialized by `STORE` mutex; `backend.context`
// is an opaque host pointer managed by the single-threaded runtime/host.
unsafe impl Send for Store {}

impl Store {
    const fn new() -> Self {
        Self {
            backend: save_backend_t {
                read: None,
                write: None,
                context: core::ptr::null_mut(),
            },
            status: SAVE_BLANK,
            slot: -1,
            generation: 0,
            used: 0,
            count: 0,
            data: Vec::new(),
        }
    }

    fn reset(&mut self, backend: save_backend_t) {
        self.backend = backend;
        self.status = SAVE_BLANK;
        self.slot = -1;
        self.generation = 0;
        self.used = 0;
        self.count = 0;
        self.data.clear();
    }

    fn save_name_at(&self, index: u32) -> Option<&[u8]> {
        let mut at = 0usize;
        for i in 0..self.count {
            if at >= self.data.len() {
                return None;
            }
            let len = usize::from(self.data[at]);
            if at + 1 + len + 4 > self.data.len() {
                return None;
            }
            if i == index {
                return Some(&self.data[at + 1..at + 1 + len]);
            }
            let val_len = get32(&self.data[at + 1 + len..]) as usize;
            at = at.checked_add(1 + len + 4)?.checked_add(val_len)?;
        }
        None
    }

    fn change_file(
        &mut self,
        name: &[u8],
        replacement: Option<&[u8]>,
        data: &[u8],
        remove: bool,
        rename: bool,
    ) -> bool {
        let Some((canon_buf, canon_len)) = save_name(name) else {
            return false;
        };
        let canonical = &canon_buf[..canon_len];
        let mut target_buf = [0u8; NAME];
        let target_len: usize;
        if let Some(repl) = replacement {
            let Some((tb, tl)) = save_name(repl) else {
                return false;
            };
            target_buf = tb;
            target_len = tl;
        } else {
            target_buf[..canon_len].copy_from_slice(canonical);
            target_len = canon_len;
        }
        if self.status != SAVE_VALID && self.status != SAVE_BLANK {
            return false;
        }

        let old = find(&self.data, self.count, canonical);
        if remove && old.is_none() {
            return true;
        }

        let payload: &[u8];
        if rename {
            let Some(old_at) = old else {
                return false;
            };
            if canonical == &target_buf[..target_len] {
                return true;
            }
            let n = usize::from(self.data[old_at]);
            let len = get32(&self.data[old_at + 1 + n..]) as usize;
            let start = old_at + 1 + n + 4;
            if start + len > self.data.len() {
                return false;
            }
            payload = &self.data[start..start + len];
        } else {
            payload = data;
        }

        let target = &target_buf[..target_len];
        let replaced = if rename {
            find(&self.data, self.count, target)
        } else {
            old
        };

        // Exhaustion must not make an existing generation unreadable.
        if self.generation == u32::MAX {
            return false;
        }

        let (Some(write_fn), Some(read_fn)) = (self.backend.write, self.backend.read) else {
            return false;
        };

        let slot_size = slot_bytes();
        let data_cap = slot_size - HEADER;
        let mut block = vec![0u8; slot_size];
        let mut check = vec![0u8; slot_size];

        // Build one new generation, retaining every unrelated entry unchanged.
        let mut used = 0usize;
        let mut count = 0u32;
        let mut at = 0usize;
        for _ in 0..self.count {
            if at >= self.data.len() {
                return false;
            }
            let n = usize::from(self.data[at]);
            if at + 1 + n + 4 > self.data.len() {
                return false;
            }
            let val_len = get32(&self.data[at + 1 + n..]) as usize;
            let size = 1 + n + 4 + val_len;
            if at + size > self.data.len() {
                return false;
            }
            if Some(at) != old && Some(at) != replaced {
                if used + size > data_cap {
                    return false;
                }
                block[HEADER + used..HEADER + used + size]
                    .copy_from_slice(&self.data[at..at + size]);
                used += size;
                count += 1;
            }
            at += size;
        }

        let entry_size = 1usize
            .saturating_add(target.len())
            .saturating_add(4)
            .saturating_add(payload.len());
        let fits = remove || (payload.len() <= data_cap && used.saturating_add(entry_size) <= data_cap);
        if fits {
            if !remove {
                let entry = &mut block[HEADER + used..HEADER + used + entry_size];
                entry[0] = target.len() as u8;
                entry[1..1 + target.len()].copy_from_slice(target);
                put32(&mut entry[1 + target.len()..], payload.len() as u32);
                if !payload.is_empty() {
                    entry[1 + target.len() + 4..].copy_from_slice(payload);
                }
                used += entry_size;
                count += 1;
            }
            block[0..4].copy_from_slice(MAGIC);
            put32(&mut block[4..8], 1);
            put32(&mut block[8..12], self.generation + 1);
            put32(&mut block[12..16], used as u32);
            put32(&mut block[20..24], count);
            let checksum = crc_size(&block, slot_size);
            put32(&mut block[16..20], checksum);
        }

        let next_slot = if self.slot == 0 { 1 } else { 0 };
        let offset = (next_slot as usize) * slot_size;
        let ok = fits
            && unsafe {
                write_fn(
                    self.backend.context,
                    offset,
                    block.as_ptr().cast::<c_void>(),
                    slot_size,
                )
            }
            && unsafe {
                read_fn(
                    self.backend.context,
                    offset,
                    check.as_mut_ptr().cast::<c_void>(),
                    slot_size,
                )
            }
            && block == check;

        if ok {
            self.data.resize(data_cap, 0);
            self.data.copy_from_slice(&block[HEADER..slot_size]);
            self.slot = next_slot;
            self.generation += 1;
            self.used = used as u32;
            self.count = count;
            self.status = SAVE_VALID;
        }
        ok
    }

    fn nth_file(&self, path: &[u8], n: c_int) -> *const c_char {
        if path.len() >= 256 {
            return c"".as_ptr();
        }
        let mut lower = [0u8; 256];
        for (i, &b) in path.iter().enumerate() {
            lower[i] = if b == b'/' { b'\\' } else { b.to_ascii_lowercase() };
        }
        let lower = &lower[..path.len()];

        let profile = active_profile();
        let mut folder: Option<&[u8]> = None;
        for &(raw_key, _) in profile.folders {
            let key = strip_nul(raw_key);
            if key == b"*" {
                folder = Some(key);
                break;
            }
            if key.is_empty() {
                continue;
            }
            let mut start = 0usize;
            while start + key.len() <= lower.len() {
                let Some(rel) = lower[start..].windows(key.len()).position(|w| w == key) else {
                    break;
                };
                let pos = start + rel;
                let left_ok = pos == 0 || matches!(lower[pos - 1], b'\\' | b':');
                let right_ok =
                    pos + key.len() == lower.len() || lower[pos + key.len()] == b'\\';
                if left_ok && right_ok {
                    folder = Some(key);
                    break;
                }
                start = pos + 1;
            }
            if folder.is_some() {
                break;
            }
        }

        let mut index: c_int = 0;
        if let Some(folder_key) = folder {
            for &(raw_key, raw_val) in profile.folders {
                if strip_nul(raw_key) == folder_key {
                    index += 1;
                    if index == n {
                        return static_cstr_ptr(raw_val);
                    }
                }
            }
        }

        if profile.save_paths {
            // Enumerate each immediate saved child once, including inferred parents.
            let Some((req_buf, req_len)) = build_dir_request(path) else {
                return c"".as_ptr();
            };
            let Some((prefix_buf, plen)) = save_name(&req_buf[..req_len]) else {
                return c"".as_ptr();
            };
            let prefix = &prefix_buf[..plen];

            for i in 0..self.count {
                let Some(saved) = self.save_name_at(i) else {
                    break;
                };
                if !saved.starts_with(prefix) || saved.len() <= plen {
                    continue;
                }
                let rest = &saved[plen..];
                let size = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
                let is_dir = rest.get(size) == Some(&b'/');
                let name_part = &rest[..size];

                let mut duplicate = false;
                for j in 0..i {
                    let Some(prior) = self.save_name_at(j) else {
                        break;
                    };
                    if prior.starts_with(prefix) && prior[plen..].starts_with(name_part) {
                        let prior_rest = &prior[plen..];
                        let same_kind = if is_dir {
                            prior_rest.get(size) == Some(&b'/')
                        } else {
                            prior_rest.len() == size
                        };
                        if same_kind {
                            duplicate = true;
                            break;
                        }
                    }
                }
                if !duplicate {
                    index += 1;
                    if index == n {
                        // SAFETY: Caller holds `STORE` lock.
                        return unsafe { NTH_CHILD_BUF.write_child(name_part, is_dir) };
                    }
                }
            }
        }

        c"".as_ptr()
    }
}

static STORE: Mutex<Store> = Mutex::new(Store::new());
static SAVE_NAME_BUF: SyncBuf<NAME> = SyncBuf::new();
static NTH_CHILD_BUF: SyncBuf<NAME> = SyncBuf::new();
static FALLBACK_LOCK: Mutex<()> = Mutex::new(());
static FALLBACK_STR_BUF: SyncBuf<256> = SyncBuf::new();

#[inline]
fn slot_bytes() -> usize {
    let s = active_profile().save_slot_bytes as usize;
    debug_assert!((MIN_SLOT..=MAX_SLOT).contains(&s));
    if s == 0 {
        MIN_SLOT
    } else {
        s.clamp(MIN_SLOT, MAX_SLOT)
    }
}

#[inline]
fn get32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}

#[inline]
fn put32(p: &mut [u8], v: u32) {
    p[..4].copy_from_slice(&v.to_be_bytes());
}

#[inline]
fn strip_nul(s: &[u8]) -> &[u8] {
    match s.iter().position(|&b| b == 0) {
        Some(pos) => &s[..pos],
        None => s,
    }
}

fn static_cstr_ptr(bytes: &'static [u8]) -> *const c_char {
    if bytes.ends_with(&[0]) {
        bytes.as_ptr().cast::<c_char>()
    } else if bytes.is_empty() {
        c"".as_ptr()
    } else {
        let _guard = FALLBACK_LOCK.lock().unwrap();
        // SAFETY: Protected by `FALLBACK_LOCK`.
        unsafe { FALLBACK_STR_BUF.write_bytes(bytes) }
    }
}

fn crc_size(p: &[u8], size: usize) -> u32 {
    let mut c = u32::MAX;
    for (i, &byte) in p[..size].iter().enumerate() {
        let v = if (16..20).contains(&i) { 0 } else { byte };
        c = (c >> 8) ^ CRC32_TABLE[((c ^ u32::from(v)) & 0xff) as usize];
    }
    c ^ u32::MAX
}

// A name against one pattern, without case: `?` any character, `#` a digit,
// `*` any run.
fn glob(mut pattern: &[u8], mut name: &[u8]) -> bool {
    while let Some((&p, rest_pat)) = pattern.split_first() {
        if p == b'*' {
            for i in 0..=name.len() {
                if glob(rest_pat, &name[i..]) {
                    return true;
                }
            }
            return false;
        }
        let Some((&c, rest_name)) = name.split_first() else {
            return false;
        };
        let ok = if p == b'#' {
            c.is_ascii_digit()
        } else {
            p == b'?' || p.to_ascii_lowercase() == c.to_ascii_lowercase()
        };
        if !ok {
            return false;
        }
        pattern = rest_pat;
        name = rest_name;
    }
    name.is_empty()
}

// Whether `name` matches an entry's alternatives (`"a|b"`). A literal match
// names the file by the entry's first spelling; a wildcard one by its own.
fn matches_entry(entry: &[u8], name: &[u8], canonical: Option<&mut ([u8; NAME], usize)>) -> bool {
    for alt in entry.split(|&b| b == b'|') {
        if glob(alt, name) {
            if let Some((out_buf, out_len)) = canonical {
                let literal = !entry.iter().any(|&b| matches!(b, b'?' | b'#' | b'*'));
                let source = if literal {
                    entry.split(|&b| b == b'|').next().unwrap_or(&[])
                } else {
                    name
                };
                if source.len() >= NAME {
                    return false;
                }
                for (i, &b) in source.iter().enumerate() {
                    out_buf[i] = b.to_ascii_lowercase();
                }
                out_buf[source.len()] = 0;
                *out_len = source.len();
            }
            return true;
        }
    }
    false
}

fn save_name(mut name: &[u8]) -> Option<([u8; NAME], usize)> {
    // Paths are virtual. Legacy profiles retain their historical basename
    // saves; games with per-player folders opt into scoped names. Never accept
    // parent traversal, and fold Windows/Mac separators consistently.
    if name.len() >= 2 && name[1] == b':' {
        name = &name[2..];
    }
    while name
        .first()
        .is_some_and(|&b| matches!(b, b'/' | b'\\' | b':'))
    {
        name = &name[1..];
    }
    if name.len() >= 256 {
        return None;
    }
    let mut normalized = [0u8; 256];
    let used = name.len();
    for (i, &b) in name.iter().enumerate() {
        normalized[i] = if b == b'\\' || b == b':' {
            b'/'
        } else {
            b.to_ascii_lowercase()
        };
    }

    let mut pos = 0usize;
    while pos < used {
        let seg_end = normalized[pos..used]
            .iter()
            .position(|&b| b == b'/')
            .map_or(used, |i| pos + i);
        let seg = &normalized[pos..seg_end];
        if seg.is_empty() || seg == b"." || seg == b".." {
            return None;
        }
        pos = if seg_end < used { seg_end + 1 } else { seg_end };
    }

    let profile = active_profile();
    let target: &[u8] = if profile.save_paths {
        if used > 0 && normalized[used - 1] == b'/' && used < NAME {
            let mut canonical = [0u8; NAME];
            canonical[..used].copy_from_slice(&normalized[..used]);
            // Persistent empty-directory entry, never a host folder.
            return Some((canonical, used));
        }
        &normalized[..used]
    } else {
        match normalized[..used].iter().rposition(|&b| b == b'/') {
            Some(idx) => &normalized[idx + 1..used],
            None => &normalized[..used],
        }
    };

    if target.len() >= NAME {
        return None;
    }

    let mut canonical = ([0u8; NAME], 0usize);
    for &entry in profile.saves {
        let entry_bytes = strip_nul(entry);
        if matches_entry(entry_bytes, target, Some(&mut canonical)) {
            return Some(canonical);
        }
    }
    None
}

fn build_dir_request(path: &[u8]) -> Option<([u8; 256], usize)> {
    let needs_slash = !path
        .last()
        .is_some_and(|&b| matches!(b, b'/' | b'\\' | b':'));
    let total = path.len() + usize::from(needs_slash);
    if total >= 256 {
        return None;
    }
    let mut buf = [0u8; 256];
    buf[..path.len()].copy_from_slice(path);
    if needs_slash {
        buf[path.len()] = b'/';
    }
    Some((buf, total))
}

fn basename(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|&b| matches!(b, b'/' | b'\\' | b':')) {
        Some(idx) => &name[idx + 1..],
        None => name,
    }
}

// The entry of `name` in `data`: its name byte's offset, or `None`.
fn find(data: &[u8], count: u32, name: &[u8]) -> Option<usize> {
    let mut at = 0usize;
    for _ in 0..count {
        if at >= data.len() {
            return None;
        }
        let len = usize::from(data[at]);
        if at + 1 + len + 4 > data.len() {
            return None;
        }
        if len == name.len() && &data[at + 1..at + 1 + len] == name {
            return Some(at);
        }
        let val_len = get32(&data[at + 1 + len..]) as usize;
        at = at.checked_add(1 + len + 4)?.checked_add(val_len)?;
    }
    None
}

fn valid_size(p: &[u8], slot_size: usize) -> bool {
    if p.len() < slot_size || slot_size < HEADER {
        return false;
    }
    if &p[0..4] != MAGIC || get32(&p[4..8]) != 1 {
        return false;
    }
    let used = get32(&p[12..16]) as usize;
    if used > slot_size - HEADER || get32(&p[16..20]) != crc_size(p, slot_size) {
        return false;
    }
    let count = get32(&p[20..24]);
    let mut at = 0usize;
    for _ in 0..count {
        if at + 1 > used {
            return false;
        }
        let n = usize::from(p[HEADER + at]);
        if n == 0 || n >= NAME || at + 1 + n + 4 > used {
            return false;
        }
        let length = get32(&p[HEADER + at + 1 + n..]) as usize;
        if length > used - (at + 1 + n + 4) {
            return false;
        }
        at += 1 + n + 4 + length;
    }
    at == used
}

/// Expand a legacy 2x64 KiB save image into a larger slot image without
/// interpreting or rewriting file contents. Only CRC-valid old generations
/// become new generations; an unreadable legacy image fails without touching
/// `out` or `data`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_save_import(
    out: *mut u8,
    capacity: usize,
    data: *const u8,
    length: usize,
) -> bool {
    let slot = slot_bytes();
    if out.is_null() || data.is_null() || capacity != 2 * slot {
        return false;
    }
    if length == capacity {
        unsafe { core::ptr::copy(data, out, length) };
        return true;
    }
    if slot == LEGACY_SLOT || length != 2 * LEGACY_SLOT {
        return false;
    }
    let src = unsafe { core::slice::from_raw_parts(data, length) };
    let usable = [
        valid_size(&src[..LEGACY_SLOT], LEGACY_SLOT),
        valid_size(&src[LEGACY_SLOT..2 * LEGACY_SLOT], LEGACY_SLOT),
    ];
    let erased = src.iter().all(|&b| b == 255);
    if !usable[0] && !usable[1] && !erased {
        return false;
    }
    let mut expanded = vec![255u8; capacity];
    for i in 0..2 {
        if usable[i] {
            let dst_slot = &mut expanded[i * slot..(i + 1) * slot];
            dst_slot.fill(0);
            let src_slot = &src[i * LEGACY_SLOT..(i + 1) * LEGACY_SLOT];
            let copy_len = HEADER + get32(&src_slot[12..16]) as usize;
            dst_slot[..copy_len].copy_from_slice(&src_slot[..copy_len]);
            let checksum = crc_size(dst_slot, slot);
            put32(&mut dst_slot[16..20], checksum);
        }
    }
    unsafe { core::ptr::copy_nonoverlapping(expanded.as_ptr(), out, capacity) };
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_save_load(backend: save_backend_t) -> save_status_t {
    let mut store = STORE.lock().unwrap();
    store.reset(backend);
    if active_profile().saves.is_empty() {
        store.status = SAVE_BLANK;
        return SAVE_BLANK;
    }
    store.status = SAVE_IO_ERROR;
    let (Some(read_fn), Some(_write_fn)) = (backend.read, backend.write) else {
        return store.status;
    };
    let slot_size = slot_bytes();
    let mut block = vec![0u8; slot_size];
    let mut blank = true;
    for slot in 0..2i32 {
        let ok = unsafe {
            read_fn(
                backend.context,
                (slot as usize) * slot_size,
                block.as_mut_ptr().cast::<c_void>(),
                slot_size,
            )
        };
        if !ok {
            return store.status;
        }
        // A slot of another format (erased, or an older layout) counts as
        // blank; a damaged generation of this one does not.
        blank &= &block[..4] != MAGIC;
        if valid_size(&block, slot_size)
            && (store.slot < 0 || get32(&block[8..12]) > store.generation)
        {
            store.slot = slot;
            store.generation = get32(&block[8..12]);
            store.used = get32(&block[12..16]);
            store.count = get32(&block[20..24]);
            store.data.resize(slot_size - HEADER, 0);
            store.data.copy_from_slice(&block[HEADER..slot_size]);
        }
    }
    store.status = if store.slot >= 0 {
        SAVE_VALID
    } else if blank {
        SAVE_BLANK
    } else {
        SAVE_CORRUPT
    };
    store.status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_save_status() -> save_status_t {
    STORE.lock().unwrap().status
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_save_generation() -> c_uint {
    STORE.lock().unwrap().generation
}

/// The nth saved file's name (from 0), or NULL past the last.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_save_name(n: c_uint) -> *const c_char {
    let store = STORE.lock().unwrap();
    match store.save_name_at(n) {
        // SAFETY: Holding `STORE` lock serializes `SAVE_NAME_BUF` writes.
        Some(bytes) => unsafe { SAVE_NAME_BUF.write_bytes(bytes) },
        None => core::ptr::null(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_file_exists(name: *const c_char) -> bool {
    if name.is_null() {
        return false;
    }
    let name_bytes = unsafe { cstr_bytes(name) };
    let store = STORE.lock().unwrap();
    if let Some((canon_buf, canon_len)) = save_name(name_bytes) {
        if (store.status == SAVE_VALID || store.status == SAVE_BLANK)
            && find(&store.data, store.count, &canon_buf[..canon_len]).is_some()
        {
            return true;
        }
    }
    let base = basename(name_bytes);
    for &(entry, _) in active_profile().files {
        let entry_bytes = strip_nul(entry);
        if matches_entry(entry_bytes, base, None) {
            return true;
        }
    }
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_read_file(
    name: *const c_char,
    out: *mut c_char,
    cap: c_uint,
    length: *mut c_uint,
) -> bool {
    if name.is_null() || out.is_null() || length.is_null() {
        return false;
    }
    let name_bytes = unsafe { cstr_bytes(name) };
    let store = STORE.lock().unwrap();
    if let Some((canon_buf, canon_len)) = save_name(name_bytes) {
        if store.status == SAVE_VALID || store.status == SAVE_BLANK {
            if let Some(at) = find(&store.data, store.count, &canon_buf[..canon_len]) {
                let n = usize::from(store.data[at]);
                let size = get32(&store.data[at + 1 + n..]);
                if size < cap {
                    let start = at + 1 + n + 4;
                    let sz = size as usize;
                    if start + sz <= store.data.len() {
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                store.data.as_ptr().add(start),
                                out.cast::<u8>(),
                                sz,
                            );
                            *out.add(sz) = 0;
                            *length = size;
                        }
                        return true;
                    }
                }
            }
        }
    }

    let base = basename(name_bytes);
    for &(entry, content) in active_profile().files {
        let entry_bytes = strip_nul(entry);
        if matches_entry(entry_bytes, base, None) {
            let content_bytes = strip_nul(content);
            if content_bytes.len() >= cap as usize {
                return false;
            }
            unsafe {
                core::ptr::copy_nonoverlapping(
                    content_bytes.as_ptr(),
                    out.cast::<u8>(),
                    content_bytes.len(),
                );
                *out.add(content_bytes.len()) = 0;
                *length = content_bytes.len() as c_uint;
            }
            return true;
        }
    }
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_write_file(
    name: *const c_char,
    data: *const c_char,
    length: c_uint,
) -> bool {
    if name.is_null() {
        return false;
    }
    let bytes = if length == 0 {
        &[]
    } else if data.is_null() {
        return false;
    } else {
        unsafe { core::slice::from_raw_parts(data.cast::<u8>(), length as usize) }
    };
    let name_bytes = unsafe { cstr_bytes(name) };
    STORE
        .lock()
        .unwrap()
        .change_file(name_bytes, None, bytes, false, false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_remove_file(name: *const c_char) -> bool {
    if name.is_null() {
        return false;
    }
    let name_bytes = unsafe { cstr_bytes(name) };
    STORE
        .lock()
        .unwrap()
        .change_file(name_bytes, None, &[], true, false)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_rename_file(old: *const c_char, name: *const c_char) -> bool {
    if old.is_null() || name.is_null() {
        return false;
    }
    let old_bytes = unsafe { cstr_bytes(old) };
    let new_bytes = unsafe { cstr_bytes(name) };
    STORE
        .lock()
        .unwrap()
        .change_file(old_bytes, Some(new_bytes), &[], false, true)
}

/// The nth file (from 1) a folder listing shows: the `[player]` folders entry
/// whose name is one of the path's components (`"*"` any path) lists them.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_nth_file(
    _ctx: *mut c_void,
    path: *const c_char,
    n: c_int,
) -> *const c_char {
    if path.is_null() {
        return c"".as_ptr();
    }
    let path_bytes = unsafe { cstr_bytes(path) };
    STORE.lock().unwrap().nth_file(path_bytes, n)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_directory(
    _ctx: *mut c_void,
    path: *const c_char,
    create: bool,
) -> bool {
    if path.is_null() {
        return false;
    }
    let bytes = unsafe { cstr_bytes(path) };
    if bytes.is_empty() {
        return false;
    }
    if bytes.len() >= 2
        && bytes[1] == b':'
        && !matches!(bytes[0], b'C' | b'c' | b'D' | b'd')
    {
        return false;
    }

    let mut store = STORE.lock().unwrap();
    let first = store.nth_file(bytes, 1);
    if !first.is_null() && unsafe { *first } != 0 {
        return true;
    }
    let n = bytes.len();
    if n >= 2
        && bytes[1] == b':'
        && (n == 2 || (n == 3 && matches!(bytes[2], b'/' | b'\\')))
    {
        return true;
    }
    if active_profile().save_paths {
        let Some((req_buf, req_len)) = build_dir_request(bytes) else {
            return false;
        };
        let requested = &req_buf[..req_len];
        let Some((canon_buf, canon_len)) = save_name(requested) else {
            return false;
        };
        if find(&store.data, store.count, &canon_buf[..canon_len]).is_some() {
            return true;
        }
        return create && store.change_file(requested, None, &[], false, false);
    }
    false
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_long_date(_ctx: *mut c_void) -> *const c_char {
    match active_profile().long_date {
        Some(bytes) => static_cstr_ptr(bytes),
        None => c"".as_ptr(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ffi::CStr;
    use std::sync::MutexGuard;

    use crate::profile::{GameProfile, KeyFieldProfile, set_active_profile};

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    struct ProfileGuard<'a> {
        _lock: MutexGuard<'a, ()>,
    }

    impl<'a> ProfileGuard<'a> {
        fn new(profile: &'static GameProfile) -> Self {
            let lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            set_active_profile(Some(profile));
            Self { _lock: lock }
        }
    }

    impl Drop for ProfileGuard<'_> {
        fn drop(&mut self) {
            set_active_profile(None);
        }
    }

    struct MemImage {
        buf: Vec<u8>,
        fail_writes: bool,
        partial_on_fail: bool,
    }

    impl MemImage {
        fn new(size: usize, fill: u8) -> Self {
            Self {
                buf: vec![fill; size],
                fail_writes: false,
                partial_on_fail: false,
            }
        }

        fn backend(&mut self) -> save_backend_t {
            save_backend_t {
                read: Some(mem_read),
                write: Some(mem_write),
                context: (self as *mut Self).cast::<c_void>(),
            }
        }
    }

    unsafe extern "C" fn mem_read(
        ctx: *mut c_void,
        at: usize,
        out: *mut c_void,
        n: usize,
    ) -> bool {
        let img = unsafe { &*(ctx as *const MemImage) };
        if at > img.buf.len() || n > img.buf.len() - at {
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(img.buf.as_ptr().add(at), out.cast::<u8>(), n);
        }
        true
    }

    unsafe extern "C" fn mem_write(
        ctx: *mut c_void,
        at: usize,
        data: *const c_void,
        n: usize,
    ) -> bool {
        let img = unsafe { &mut *(ctx as *mut MemImage) };
        if at > img.buf.len() || n > img.buf.len() - at {
            return false;
        }
        if img.fail_writes {
            if img.partial_on_fail {
                let partial = n.min(16);
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        data.cast::<u8>(),
                        img.buf.as_mut_ptr().add(at),
                        partial,
                    );
                }
            }
            return false;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(data.cast::<u8>(), img.buf.as_mut_ptr().add(at), n);
        }
        true
    }

    fn cstr_to_bytes<'a>(p: *const c_char) -> &'a [u8] {
        assert!(!p.is_null());
        unsafe { CStr::from_ptr(p).to_bytes() }
    }

    const fn default_profile() -> GameProfile {
        GameProfile {
            entry_movie: b"\0",
            abi: [0u8; 16],
            save_slot_bytes: 65_536,
            save_paths: false,
            saves: &[],
            files: &[],
            folders: &[],
            movie_folders: &[],
            stream_root: None,
            movie_paths: &[],
            movie_sizes: &[],
            stream_names: &[],
            absent_streams: &[],
            system_win_4_bit_assets: &[],
            long_date: None,
            movie_path: None,
            data_folder: None,
            right_mouse_movie: None,
            pad_arrows_movie: None,
            key_field: KeyFieldProfile::None,
            stream_paths: false,
            media_root: None,
            color_depth: 0,
            stage_width: 640,
            stage_height: 480,
            source_cursor_mask: 0,
            image_budget: 192 * 1024 * 1024,
        }
    }

    // Matches tests/native/saves_profile/game_profile.h
    static SAVES_PROFILE: GameProfile = GameProfile {
        saves: &[b"vakt#.txt\0", b"data.cxt|data.cst\0", b"*.usr\0"],
        files: &[
            (b"pf3.ini|projector.ini\0", b"[Settings]\r\n\0"),
            (b"mulle.ico\0", b"\0"),
        ],
        folders: &[
            (b"p3media\0", b"intro.dxr\0"),
            (b"*\0", b"a.p3\0"),
            (b"*\0", b"b.p3\0"),
        ],
        long_date: Some(b"Sunday, December 24, 2000\0"),
        ..default_profile()
    };

    // Matches tests/native/scoped_saves_profile/game_profile.h
    static SCOPED_SAVES_PROFILE: GameProfile = GameProfile {
        save_paths: true,
        saves: &[b"*.ini\0"],
        folders: &[(b"d:\\setup\0", b"GAME.ICO\0")],
        ..default_profile()
    };

    // Matches tests/native/large_saves_profile/game_profile.h
    static LARGE_SAVES_PROFILE: GameProfile = GameProfile {
        save_slot_bytes: 16_777_216,
        saves: &[
            b"*.usr\0",
            b"images.cst|images\0",
            b"temp.cst|temp\0",
            b"library.cst|library\0",
        ],
        ..default_profile()
    };

    fn bitwise_crc_ref(p: &[u8], size: usize) -> u32 {
        let mut c = u32::MAX;
        for (i, &byte) in p[..size].iter().enumerate() {
            c ^= if (16..20).contains(&i) {
                0
            } else {
                u32::from(byte)
            };
            for _ in 0..8 {
                c = (c >> 1) ^ (0xedb8_8320u32 & 0u32.wrapping_sub(c & 1));
            }
        }
        c ^ u32::MAX
    }

    fn build_legacy_generation(p: &mut [u8], generation: u32, value: u8) {
        p[..LEGACY_SLOT].fill(0);
        p[0..4].copy_from_slice(MAGIC);
        put32(&mut p[4..8], 1);
        put32(&mut p[8..12], generation);
        let name = b"settings.usr";
        let n = name.len();
        put32(&mut p[12..16], (1 + n + 4 + 3) as u32);
        put32(&mut p[20..24], 1);
        p[32] = n as u8;
        p[33..33 + n].copy_from_slice(name);
        put32(&mut p[33 + n..37 + n], 3);
        p[37 + n] = 1;
        p[38 + n] = 0;
        p[39 + n] = value;
        let checksum = bitwise_crc_ref(p, LEGACY_SLOT);
        put32(&mut p[16..20], checksum);
    }

    #[test]
    fn crc32_matches_bitwise_reference() {
        let mut buf = vec![0u8; 256];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i.wrapping_mul(73).wrapping_add(19)) as u8;
        }
        assert_eq!(crc_size(&buf, buf.len()), bitwise_crc_ref(&buf, buf.len()));
        // Changing bytes 16..20 (the embedded CRC field) must not change CRC.
        let before = crc_size(&buf, buf.len());
        buf[16..20].copy_from_slice(&[0xde, 0xad, 0xbe, 0xef]);
        assert_eq!(crc_size(&buf, buf.len()), before);
        assert_eq!(crc_size(&buf, buf.len()), bitwise_crc_ref(&buf, buf.len()));
    }

    #[test]
    fn saves_patterns_aliases_readonly_listings_generations() {
        let _guard = ProfileGuard::new(&SAVES_PROFILE);
        let mut img = MemImage::new(131_072, 255);
        let backend = img.backend();
        let mut text = [0 as c_char; 256];
        let mut n: c_uint = 0;

        unsafe {
            assert_eq!(game_save_load(backend), SAVE_BLANK);
            assert_eq!(game_save_status(), SAVE_BLANK);
            assert!(!game_read_file(
                c"vakt1.txt".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));
            assert!(game_write_file(c"VAKT1.TXT".as_ptr(), c"one".as_ptr(), 3));
            assert_eq!(game_save_generation(), 1);
            assert!(game_write_file(c"data.cst".as_ptr(), c"car".as_ptr(), 3));
            assert!(game_write_file(
                c"Löwenzahn 7.usr".as_ptr(),
                c"prefs".as_ptr(),
                5,
            ));
            assert!(!game_write_file(c"other.txt".as_ptr(), c"x".as_ptr(), 1));

            assert!(game_read_file(
                c"vakt1.txt".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));
            assert_eq!(n, 3);
            assert_eq!(cstr_to_bytes(text.as_ptr()), b"one");

            assert!(game_read_file(
                c"DATA.CXT".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));
            assert_eq!(cstr_to_bytes(text.as_ptr()), b"car");

            assert_eq!(cstr_to_bytes(game_save_name(0)), b"vakt1.txt");
            assert_eq!(cstr_to_bytes(game_save_name(1)), b"data.cxt");
            assert_eq!(cstr_to_bytes(game_save_name(2)), "löwenzahn 7.usr".as_bytes());
            assert!(game_save_name(3).is_null());

            assert!(game_write_file(c"vakt1.txt".as_ptr(), c"first".as_ptr(), 5));
            assert_eq!(game_save_generation(), 4);

            // Reloading finds the newest generation; a failed write keeps it.
            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert_eq!(game_save_generation(), 4);

            img.fail_writes = true;
            assert!(!game_write_file(c"vakt2.txt".as_ptr(), c"lost".as_ptr(), 4));
            img.fail_writes = false;

            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert_eq!(game_save_generation(), 4);
            assert!(game_read_file(
                c"vakt1.txt".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));
            assert_eq!(cstr_to_bytes(text.as_ptr()), b"first");
            assert!(!game_read_file(
                c"vakt2.txt".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));

            // Read-only files answer what the installation had.
            assert!(game_read_file(
                c"Projector.INI".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));
            assert_eq!(n, 12);
            assert!(game_read_file(
                c"mulle.ico".as_ptr(),
                text.as_mut_ptr(),
                text.len() as c_uint,
                &mut n,
            ));
            assert_eq!(n, 0);
            assert!(game_file_exists(c"Projector.INI".as_ptr()));
            assert!(game_file_exists(c"mulle.ico".as_ptr()));
            assert!(!game_file_exists(c"not-registered.exe".as_ptr()));
            assert!(!game_write_file(c"pf3.ini".as_ptr(), c"x".as_ptr(), 1));

            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\P3MEDIA\\".as_ptr(), 1)),
                b"intro.dxr"
            );
            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\SAVES".as_ptr(), 2)),
                b"b.p3"
            );
            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\SAVES".as_ptr(), 3)),
                b""
            );
            assert_eq!(
                cstr_to_bytes(game_long_date(core::ptr::null_mut())),
                b"Sunday, December 24, 2000"
            );

            // A damaged image is corrupt, not blank.
            img.buf[40] ^= 1;
            img.buf[65_536 + 40] ^= 1;
            assert_eq!(game_save_load(backend), SAVE_CORRUPT);
            assert!(!game_write_file(c"vakt1.txt".as_ptr(), c"x".as_ptr(), 1));

            // An image of another format starts over.
            img.buf.fill(0x46);
            assert_eq!(game_save_load(backend), SAVE_BLANK);
            assert!(game_write_file(c"vakt1.txt".as_ptr(), c"x".as_ptr(), 1));
        }
    }

    #[test]
    fn scoped_saves_empty_folders_profiles_listings_traversal_reload() {
        let _guard = ProfileGuard::new(&SCOPED_SAVES_PROFILE);
        let mut img = MemImage::new(131_072, 255);
        let backend = img.backend();

        unsafe {
            assert_eq!(game_save_load(backend), SAVE_BLANK);
            assert!(!game_directory(core::ptr::null_mut(), c"Z:\\setup".as_ptr(), false));
            assert!(game_directory(core::ptr::null_mut(), c"D:\\setup".as_ptr(), false));
            assert!(!game_directory(core::ptr::null_mut(), c"C:\\Spieler".as_ptr(), false));
            assert!(game_directory(core::ptr::null_mut(), c"C:\\Spieler\\".as_ptr(), true));
            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\Spieler\\".as_ptr(), 1)),
                b""
            );
            assert!(game_directory(
                core::ptr::null_mut(),
                c"C:\\Spieler\\ANNA".as_ptr(),
                true,
            ));
            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\Spieler".as_ptr(), 1)),
                b"anna\\"
            );
            assert!(game_write_file(
                c"C:\\Spieler\\Anna\\settings.ini".as_ptr(),
                c"one".as_ptr(),
                3,
            ));
            assert!(game_write_file(
                c"C:/Spieler/Ben/settings.ini".as_ptr(),
                c"two".as_ptr(),
                3,
            ));
            assert!(!game_write_file(
                c"C:/Spieler/../escape.ini".as_ptr(),
                c"no".as_ptr(),
                2,
            ));
            assert!(!game_write_file(
                c"C:/Spieler/Ben/other.exe".as_ptr(),
                c"no".as_ptr(),
                2,
            ));
            assert_eq!(game_save_load(backend), SAVE_VALID);

            let mut data = [0 as c_char; 16];
            let mut n: c_uint = 0;
            assert!(game_read_file(
                c"C:/SPIELER/ANNA/settings.ini".as_ptr(),
                data.as_mut_ptr(),
                data.len() as c_uint,
                &mut n,
            ));
            assert_eq!(cstr_to_bytes(data.as_ptr()), b"one");
            assert!(game_read_file(
                c"C:/SPIELER/BEN/settings.ini".as_ptr(),
                data.as_mut_ptr(),
                data.len() as c_uint,
                &mut n,
            ));
            assert_eq!(cstr_to_bytes(data.as_ptr()), b"two");

            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\Spieler".as_ptr(), 1)),
                b"anna\\"
            );
            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\Spieler".as_ptr(), 2)),
                b"ben\\"
            );
            assert_eq!(
                cstr_to_bytes(game_nth_file(core::ptr::null_mut(), c"C:\\Spieler".as_ptr(), 3)),
                b""
            );
            assert_eq!(
                cstr_to_bytes(game_nth_file(
                    core::ptr::null_mut(),
                    c"C:\\Spieler\\Ben".as_ptr(),
                    1,
                )),
                b"settings.ini"
            );
        }
    }

    #[test]
    fn large_saves_16mib_legacy_import_rename_delete_failures() {
        let _guard = ProfileGuard::new(&LARGE_SAVES_PROFILE);
        let slot = LARGE_SAVES_PROFILE.save_slot_bytes as usize;
        let mut img = MemImage::new(2 * slot, 0xa7);
        img.partial_on_fail = true;
        let backend = img.backend();

        let mut legacy = vec![0u8; 2 * LEGACY_SLOT];
        build_legacy_generation(&mut legacy[..LEGACY_SLOT], 5, 2);
        build_legacy_generation(&mut legacy[LEGACY_SLOT..], 6, 3);
        let original = legacy.clone();

        unsafe {
            assert!(game_save_import(
                img.buf.as_mut_ptr(),
                img.buf.len(),
                legacy.as_ptr(),
                legacy.len(),
            ));
            assert_eq!(legacy, original);
            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert_eq!(game_save_generation(), 6);

            let mut length: c_uint = 0;
            let mut prefs = [0 as c_char; 16];
            assert!(game_read_file(
                c"settings.usr".as_ptr(),
                prefs.as_mut_ptr(),
                prefs.len() as c_uint,
                &mut length,
            ));
            assert_eq!(length, 3);
            assert_eq!(prefs[0] as u8, 1);
            assert_eq!(prefs[1] as u8, 0);
            assert_eq!(prefs[2] as u8, 3);
            assert!(game_file_exists(c"settings.usr".as_ptr()));
            assert!(!game_file_exists(c"images".as_ptr()));

            let size: usize = 1024 * 1024;
            let data: Vec<u8> = (0usize..size).map(|i| (i.wrapping_mul(73)) as u8).collect();
            let mut readback = vec![0u8; size + 1];

            assert!(game_write_file(c"images".as_ptr(), c"old".as_ptr(), 3));
            assert!(game_write_file(
                c"temp.cst".as_ptr(),
                data.as_ptr().cast::<c_char>(),
                size as c_uint,
            ));
            assert!(game_file_exists(c"TEMP".as_ptr()));
            assert!(game_file_exists(c"images.cst".as_ptr()));

            img.fail_writes = true;
            assert!(!game_rename_file(c"temp".as_ptr(), c"images".as_ptr()));
            img.fail_writes = false;

            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert!(game_read_file(
                c"images".as_ptr(),
                prefs.as_mut_ptr(),
                prefs.len() as c_uint,
                &mut length,
            ));
            assert_eq!(cstr_to_bytes(prefs.as_ptr()), b"old");
            assert!(game_file_exists(c"temp".as_ptr()));

            assert!(game_rename_file(c"temp".as_ptr(), c"images".as_ptr()));
            assert!(!game_file_exists(c"temp.cst".as_ptr()));
            assert!(game_file_exists(c"images".as_ptr()));

            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert!(game_read_file(
                c"images".as_ptr(),
                readback.as_mut_ptr().cast::<c_char>(),
                (size + 1) as c_uint,
                &mut length,
            ));
            assert_eq!(length as usize, size);
            assert_eq!(&readback[..size], &data[..]);

            assert!(!game_rename_file(c"images".as_ptr(), c"other.exe".as_ptr()));
            assert!(!game_rename_file(
                c"missing.usr".as_ptr(),
                c"settings.usr".as_ptr(),
            ));
            assert!(game_remove_file(c"missing.usr".as_ptr()));

            img.fail_writes = true;
            assert!(!game_remove_file(c"images".as_ptr()));
            img.fail_writes = false;
            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert!(game_file_exists(c"images".as_ptr()));

            assert!(game_remove_file(c"images.cst".as_ptr()));
            assert!(!game_file_exists(c"images".as_ptr()));
            assert!(game_file_exists(c"settings.usr".as_ptr()));

            // Legacy image with one corrupt generation imports the surviving one.
            legacy[LEGACY_SLOT + 40] ^= 1;
            assert!(game_save_import(
                img.buf.as_mut_ptr(),
                img.buf.len(),
                legacy.as_ptr(),
                legacy.len(),
            ));
            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert_eq!(game_save_generation(), 5);
            assert!(game_read_file(
                c"settings.usr".as_ptr(),
                prefs.as_mut_ptr(),
                prefs.len() as c_uint,
                &mut length,
            ));
            assert_eq!(prefs[2] as u8, 2);

            // Both legacy generations corrupt: fail without touching destination.
            legacy[LEGACY_SLOT + 40] ^= 1;
            legacy[40] ^= 1;
            legacy[LEGACY_SLOT + 40] ^= 1;
            img.buf.fill(0xa7);
            assert!(!game_save_import(
                img.buf.as_mut_ptr(),
                img.buf.len(),
                legacy.as_ptr(),
                legacy.len(),
            ));
            assert!(img.buf.iter().all(|&b| b == 0xa7));

            // Fully erased legacy image imports cleanly as blank.
            legacy.fill(255);
            assert!(game_save_import(
                img.buf.as_mut_ptr(),
                img.buf.len(),
                legacy.as_ptr(),
                legacy.len(),
            ));
            assert_eq!(game_save_load(backend), SAVE_BLANK);
            assert!(!game_save_import(
                img.buf.as_mut_ptr(),
                img.buf.len(),
                legacy.as_ptr(),
                legacy.len() - 1,
            ));

            // Generation u32::MAX refuses further writes/deletes while staying readable.
            build_legacy_generation(&mut legacy[..LEGACY_SLOT], u32::MAX, 9);
            assert!(game_save_import(
                img.buf.as_mut_ptr(),
                img.buf.len(),
                legacy.as_ptr(),
                legacy.len(),
            ));
            assert_eq!(game_save_load(backend), SAVE_VALID);
            assert_eq!(game_save_generation(), u32::MAX);
            assert!(!game_write_file(c"settings.usr".as_ptr(), c"new".as_ptr(), 3));
            assert!(!game_remove_file(c"settings.usr".as_ptr()));
            assert!(game_file_exists(c"settings.usr".as_ptr()));
            assert!(game_read_file(
                c"settings.usr".as_ptr(),
                prefs.as_mut_ptr(),
                prefs.len() as c_uint,
                &mut length,
            ));
            assert_eq!(prefs[2] as u8, 9);
        }
    }

    #[test]
    fn empty_profile_null_backend_and_same_size_import() {
        static EMPTY_PROFILE: GameProfile = default_profile();
        let _guard = ProfileGuard::new(&EMPTY_PROFILE);
        let null_backend = save_backend_t {
            read: None,
            write: None,
            context: core::ptr::null_mut(),
        };
        unsafe {
            assert_eq!(game_save_load(null_backend), SAVE_BLANK);
            assert_eq!(CStr::from_ptr(game_long_date(core::ptr::null_mut())), c"");

            // Same-size import supports in-place (overlapping) copy.
            let mut buf = vec![0x5au8; 2 * 65_536];
            assert!(game_save_import(
                buf.as_mut_ptr(),
                buf.len(),
                buf.as_ptr(),
                buf.len(),
            ));
            assert!(buf.iter().all(|&b| b == 0x5a));
            assert!(!game_save_import(
                buf.as_mut_ptr(),
                buf.len() - 1,
                buf.as_ptr(),
                buf.len(),
            ));
        }

        // Null backend with non-empty saves reports SAVE_IO_ERROR.
        set_active_profile(Some(&SAVES_PROFILE));
        unsafe {
            assert_eq!(game_save_load(null_backend), SAVE_IO_ERROR);
            assert_eq!(game_save_status(), SAVE_IO_ERROR);
        }
    }
}
