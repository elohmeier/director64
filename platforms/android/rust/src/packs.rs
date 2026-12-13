//! Game asset pack loader for the Android TV host.
//!
//! Replaces `platforms/android/jni/packs.h` and `platforms/android/jni/packs.c`.
//! Each `<kind>.json` is `{version: 1, blob: kind, entries: {name: [offset, length, ...]}}`.
//! Streams may share blob `"audio"`; names may alias a single stored payload.
//! The `.bin` blobs ship uncompressed in the APK under `assets/game/`, so blobs
//! map in place and media extractors read streams through the APK file descriptor.
//! Deflated `D64Z` payloads are inflated via `miniz_oxide` (zero `libz` dependency).

use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
use core::ptr;
use core::slice;
use core::sync::atomic::{AtomicPtr, Ordering};
use std::ffi::CString;
use std::path::Path;

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

use crate::json::{JSON_ARRAY, JSON_OBJECT, JSON_STRING, JsonDoc};

pub const AASSET_MODE_UNKNOWN: c_int = 0;
pub const AASSET_MODE_RANDOM: c_int = 1;
pub const AASSET_MODE_STREAMING: c_int = 2;
pub const AASSET_MODE_BUFFER: c_int = 3;

#[cfg(target_os = "android")]
#[repr(C)]
pub struct AAssetManager {
    _private: [u8; 0],
}

#[cfg(target_os = "android")]
#[repr(C)]
pub struct AAsset {
    _private: [u8; 0],
}

#[cfg(target_os = "android")]
#[link(name = "android")]
unsafe extern "C" {
    pub fn AAssetManager_open(
        mgr: *mut AAssetManager,
        filename: *const c_char,
        mode: c_int,
    ) -> *mut AAsset;
    pub fn AAsset_getLength64(asset: *mut AAsset) -> i64;
    pub fn AAsset_read(asset: *mut AAsset, buf: *mut c_void, count: usize) -> c_int;
    pub fn AAsset_close(asset: *mut AAsset);
    pub fn AAsset_openFileDescriptor64(
        asset: *mut AAsset,
        out_start: *mut i64,
        out_length: *mut i64,
    ) -> c_int;
    pub fn AAsset_getBuffer(asset: *mut AAsset) -> *const c_void;
}

// ---- Host directory-backed AAssetManager for non-Android builds & tests ----

#[cfg(not(target_os = "android"))]
mod host_assets {
    use super::*;
    use core::sync::atomic::AtomicUsize;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    /// Synthetic prefix matching `tests/native/android_pack_tool.c`: blobs live
    /// at a nonzero offset inside the APK file descriptor.
    const SYNTHETIC_APK_PREFIX: &[u8] = b"synthetic APK prefix\0";

    static OPEN_ASSETS: AtomicUsize = AtomicUsize::new(0);

    #[repr(C)]
    pub struct AAssetManager {
        pub root: *const c_char,
    }

    pub struct AAsset {
        file: *mut libc::FILE,
        data: Vec<u8>,
        cursor: usize,
        compressed: bool,
    }

    /// Safe RAII wrapper owning a host root path and a stable `AAssetManager`.
    pub struct HostAssetManager {
        _root: CString,
        inner: Box<AAssetManager>,
    }

    impl HostAssetManager {
        pub fn new(root: impl AsRef<Path>) -> Result<Self, std::ffi::NulError> {
            let root_c = CString::new(root.as_ref().as_os_str().as_bytes())?;
            let inner = Box::new(AAssetManager {
                root: root_c.as_ptr(),
            });
            Ok(Self {
                _root: root_c,
                inner,
            })
        }

        pub fn as_mut_ptr(&mut self) -> *mut AAssetManager {
            self.inner.as_mut() as *mut AAssetManager
        }
    }

    /// Number of currently open host `AAsset` handles (for leak assertions).
    pub fn host_open_assets() -> usize {
        OPEN_ASSETS.load(Ordering::SeqCst)
    }

    pub unsafe fn open(
        manager: *mut AAssetManager,
        path: *const c_char,
        _mode: c_int,
    ) -> *mut AAsset {
        if manager.is_null() || path.is_null() {
            return ptr::null_mut();
        }
        let root_ptr = unsafe { (*manager).root };
        if root_ptr.is_null() {
            return ptr::null_mut();
        }
        let root = Path::new(OsStr::from_bytes(
            unsafe { CStr::from_ptr(root_ptr) }.to_bytes(),
        ));
        let rel = Path::new(OsStr::from_bytes(
            unsafe { CStr::from_ptr(path) }.to_bytes(),
        ));
        let full = root.join(rel);
        let Ok(data) = std::fs::read(&full) else {
            return ptr::null_mut();
        };

        let file = unsafe { libc::tmpfile() };
        if file.is_null() {
            return ptr::null_mut();
        }
        let wrote_prefix = unsafe {
            libc::fwrite(
                SYNTHETIC_APK_PREFIX.as_ptr().cast::<c_void>(),
                1,
                SYNTHETIC_APK_PREFIX.len(),
                file,
            )
        };
        let wrote_data = if data.is_empty() {
            0
        } else {
            unsafe { libc::fwrite(data.as_ptr().cast::<c_void>(), 1, data.len(), file) }
        };
        if wrote_prefix != SYNTHETIC_APK_PREFIX.len()
            || wrote_data != data.len()
            || unsafe { libc::fflush(file) } != 0
        {
            unsafe { libc::fclose(file) };
            return ptr::null_mut();
        }

        let mut marker_bytes = full.into_os_string().into_vec();
        marker_bytes.extend_from_slice(b".compressed");
        let compressed = PathBuf::from(OsString::from_vec(marker_bytes)).exists();

        OPEN_ASSETS.fetch_add(1, Ordering::SeqCst);
        Box::into_raw(Box::new(AAsset {
            file,
            data,
            cursor: 0,
            compressed,
        }))
    }

    pub unsafe fn length64(asset: *mut AAsset) -> i64 {
        if asset.is_null() {
            return 0;
        }
        unsafe { (*asset).data.len() as i64 }
    }

    pub unsafe fn read(asset: *mut AAsset, out: *mut c_void, size: usize) -> c_int {
        if asset.is_null() || (size > 0 && out.is_null()) {
            return -1;
        }
        let a = unsafe { &mut *asset };
        let left = a.data.len().saturating_sub(a.cursor);
        let n = size.min(left);
        if n > 0 {
            unsafe {
                ptr::copy_nonoverlapping(a.data.as_ptr().add(a.cursor), out.cast::<u8>(), n);
            }
            a.cursor += n;
        }
        n as c_int
    }

    pub unsafe fn close(asset: *mut AAsset) {
        if asset.is_null() {
            return;
        }
        let prev = OPEN_ASSETS.fetch_sub(1, Ordering::SeqCst);
        debug_assert!(prev > 0, "AAsset_close called with no open assets");
        let boxed = unsafe { Box::from_raw(asset) };
        if !boxed.file.is_null() {
            unsafe { libc::fclose(boxed.file) };
        }
    }

    pub unsafe fn open_fd64(asset: *mut AAsset, start: *mut i64, size: *mut i64) -> c_int {
        if asset.is_null() {
            return -1;
        }
        let a = unsafe { &*asset };
        if a.compressed || a.file.is_null() {
            return -1;
        }
        if !size.is_null() {
            unsafe { *size = a.data.len() as i64 };
        }
        if !start.is_null() {
            unsafe { *start = SYNTHETIC_APK_PREFIX.len() as i64 };
        }
        unsafe { libc::dup(libc::fileno(a.file)) }
    }

    pub unsafe fn buffer(asset: *mut AAsset) -> *const c_void {
        if asset.is_null() {
            return ptr::null();
        }
        let a = unsafe { &*asset };
        a.data.as_ptr().cast::<c_void>()
    }
}

#[cfg(not(target_os = "android"))]
pub use host_assets::{AAsset, AAssetManager, HostAssetManager, host_open_assets};

#[inline]
unsafe fn asset_open(mgr: *mut AAssetManager, path: *const c_char, mode: c_int) -> *mut AAsset {
    #[cfg(target_os = "android")]
    {
        unsafe { AAssetManager_open(mgr, path, mode) }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { host_assets::open(mgr, path, mode) }
    }
}

#[inline]
unsafe fn asset_length64(asset: *mut AAsset) -> i64 {
    #[cfg(target_os = "android")]
    {
        unsafe { AAsset_getLength64(asset) }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { host_assets::length64(asset) }
    }
}

#[inline]
unsafe fn asset_read(asset: *mut AAsset, out: *mut c_void, size: usize) -> c_int {
    #[cfg(target_os = "android")]
    {
        unsafe { AAsset_read(asset, out, size) }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { host_assets::read(asset, out, size) }
    }
}

#[inline]
unsafe fn asset_close(asset: *mut AAsset) {
    #[cfg(target_os = "android")]
    {
        unsafe { AAsset_close(asset) }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { host_assets::close(asset) }
    }
}

#[inline]
unsafe fn asset_open_fd64(asset: *mut AAsset, start: *mut i64, size: *mut i64) -> c_int {
    #[cfg(target_os = "android")]
    {
        unsafe { AAsset_openFileDescriptor64(asset, start, size) }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { host_assets::open_fd64(asset, start, size) }
    }
}

#[inline]
unsafe fn asset_buffer(asset: *mut AAsset) -> *const c_void {
    #[cfg(target_os = "android")]
    {
        unsafe { AAsset_getBuffer(asset) }
    }
    #[cfg(not(target_os = "android"))]
    {
        unsafe { host_assets::buffer(asset) }
    }
}

// ---- Pack structures (exact layout match to platforms/android/jni/packs.h) ----

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct pack_entry_t {
    pub name: *const c_char,
    pub offset: u64,
    pub length: u32,
    /// A third index field: a playFile stream's length in milliseconds.
    pub extra: u32,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct pack_t {
    pub asset: *mut AAsset,
    /// The APK and where the blob starts in it.
    pub fd: c_int,
    pub base: u64,
    pub blob: *const u8,
    pub bytes: usize,
    pub entries: *mut pack_entry_t, // sorted by name
    pub count: c_uint,
    pub names: *mut c_char,
}

pub type android_pack_entry_t = pack_entry_t;
pub type android_pack_t = pack_t;

// SAFETY: `pack_t` owns its asset/fd/heap buffers; all `&self` operations are
// read-only views into immutable pack memory and `&mut self` is required to
// open/close.
unsafe impl Send for pack_entry_t {}
unsafe impl Sync for pack_entry_t {}
unsafe impl Send for pack_t {}
unsafe impl Sync for pack_t {}

impl pack_t {
    pub const fn empty() -> Self {
        Self {
            asset: ptr::null_mut(),
            fd: -1,
            base: 0,
            blob: ptr::null(),
            bytes: 0,
            entries: ptr::null_mut(),
            count: 0,
            names: ptr::null_mut(),
        }
    }

    /// Open a pack of `kind` (`"images"`, `"audio"`, `"streams"`, `"data"`, `"video"`).
    pub fn open(&mut self, kind: &str) -> Result<(), String> {
        open_pack_impl(self, kind)
    }

    /// Close the pack and release all owned resources.
    pub fn close(&mut self) {
        unsafe { pack_close(self) }
    }

    /// Look up an entry by name via binary search.
    pub fn find(&self, name: &str) -> Option<&pack_entry_t> {
        let ptr = find_entry_bytes(self, name.as_bytes());
        if ptr.is_null() {
            None
        } else {
            Some(unsafe { &*ptr })
        }
    }

    /// Raw stored bytes of `entry` inside the mapped pack blob.
    pub fn entry_bytes(&self, entry: &pack_entry_t) -> &[u8] {
        if entry.length == 0 || self.blob.is_null() {
            return &[];
        }
        unsafe {
            slice::from_raw_parts(self.blob.add(entry.offset as usize), entry.length as usize)
        }
    }

    /// Zero-copy slice for an uncompressed/WebP entry, or `None` if missing or `D64Z`.
    pub fn view(&self, name: &str) -> Option<&[u8]> {
        let entry = self.find(name)?;
        let data = self.entry_bytes(entry);
        if data.len() >= 8 && &data[..4] == b"D64Z" {
            return None;
        }
        Some(data)
    }

    /// Read (and inflate if `D64Z`) an entry into a newly allocated `Vec<u8>`.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let entry = self.find(name)?;
        let data = self.entry_bytes(entry);
        if data.len() < 8 || &data[..4] != b"D64Z" {
            return Some(data.to_vec());
        }
        let len = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        if len == 0 {
            return None;
        }
        let mut out = vec![0u8; len as usize];
        if inflate_d64z(data, &mut out) == len {
            Some(out)
        } else {
            None
        }
    }

    /// Return the plain byte length of `name`, filling `out` when provided with
    /// sufficient capacity. Returns `0` when missing or corrupt.
    pub fn read_into(&self, name: &str, out: Option<&mut [u8]>) -> u32 {
        let Some(entry) = self.find(name) else {
            return 0;
        };
        let data = self.entry_bytes(entry);
        if data.len() < 8 || &data[..4] != b"D64Z" {
            if let Some(dst) = out
                && dst.len() >= data.len()
            {
                dst[..data.len()].copy_from_slice(data);
            }
            return entry.length;
        }
        let len = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
        match out {
            Some(dst) if dst.len() >= len as usize => inflate_d64z(data, &mut dst[..len as usize]),
            _ => len,
        }
    }
}

impl Default for pack_t {
    fn default() -> Self {
        Self::empty()
    }
}

/// Inline equivalent of `pack_data` in `platforms/android/jni/packs.h`.
#[inline]
pub unsafe fn pack_data(pack: *const pack_t, entry: *const pack_entry_t) -> *const u8 {
    unsafe { (*pack).blob.add((*entry).offset as usize) }
}

static ASSETS: AtomicPtr<AAssetManager> = AtomicPtr::new(ptr::null_mut());

/// Read an entire asset under `assets/game/<name>` into a Rust `Vec<u8>`.
pub fn read_game_asset(name: &str) -> Option<Vec<u8>> {
    let mgr = ASSETS.load(Ordering::Acquire);
    if mgr.is_null() {
        return None;
    }
    let path = CString::new(format!("game/{name}")).ok()?;
    let asset = unsafe { asset_open(mgr, path.as_ptr(), AASSET_MODE_STREAMING) };
    if asset.is_null() {
        return None;
    }
    let size = unsafe { asset_length64(asset) };
    if size < 0 {
        unsafe { asset_close(asset) };
        return None;
    }
    let len = size as usize;
    let mut data = vec![0u8; len];
    let mut total = 0usize;
    let mut ok = true;
    while total < len {
        let n = unsafe {
            asset_read(
                asset,
                data.as_mut_ptr().add(total).cast::<c_void>(),
                len - total,
            )
        };
        if n <= 0 {
            ok = false;
            break;
        }
        total += n as usize;
    }
    unsafe { asset_close(asset) };
    if ok { Some(data) } else { None }
}

/// Read an entire file from the filesystem into a Rust `Vec<u8>`.
pub fn read_file_bytes(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

fn inflate_d64z(data: &[u8], out: &mut [u8]) -> u32 {
    if data.len() < 8 || &data[..4] != b"D64Z" {
        return 0;
    }
    let length = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    if length == 0 || (length as usize) > out.len() {
        return 0;
    }
    let compressed = &data[8..];
    let mut decomp = DecompressorOxide::new();
    let (status, in_consumed, out_written) = decompress(
        &mut decomp,
        compressed,
        &mut out[..length as usize],
        0,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    if status == TINFLStatus::Done
        && out_written == length as usize
        && in_consumed == compressed.len()
    {
        length
    } else {
        0
    }
}

fn find_entry_bytes(pack: &pack_t, name: &[u8]) -> *const pack_entry_t {
    if pack.count == 0 || pack.entries.is_null() {
        return ptr::null();
    }
    let entries = unsafe { slice::from_raw_parts(pack.entries, pack.count as usize) };
    match entries.binary_search_by(|e| {
        let entry_name = if e.name.is_null() {
            &[][..]
        } else {
            unsafe { CStr::from_ptr(e.name) }.to_bytes()
        };
        entry_name.cmp(name)
    }) {
        Ok(idx) => &entries[idx] as *const pack_entry_t,
        Err(_) => ptr::null(),
    }
}

fn open_pack_impl(pack: &mut pack_t, kind: &str) -> Result<(), String> {
    *pack = pack_t::empty();

    let Some(text) = read_game_asset(&format!("{kind}.json")) else {
        return Err(format!("{kind}.json is missing"));
    };

    let invalid = || format!("{kind}.json is not a version 1 pack index");

    let doc = JsonDoc::parse(&text).ok_or_else(invalid)?;
    if doc.token(0).is_none_or(|t| t.r#type != JSON_OBJECT) {
        return Err(invalid());
    }

    let version = doc.get(0, "version").and_then(|i| doc.uint32(i));
    let entries_idx = doc.get(0, "entries");
    let blob_idx = doc.get(0, "blob");
    let blob_ok = blob_idx.is_some_and(|idx| {
        doc.equals(idx, kind) || (kind == "streams" && doc.equals(idx, "audio"))
    });

    let (entries_idx, blob_idx) = match (version, entries_idx, blob_idx) {
        (Some(1), Some(e), Some(b))
            if blob_ok
                && doc
                    .token(e)
                    .is_some_and(|t| t.r#type == JSON_OBJECT && (t.size & 1) == 0) =>
        {
            (e, b)
        }
        _ => return Err(invalid()),
    };

    let blob = doc.string(blob_idx).ok_or_else(invalid)?;
    let end = doc.next(entries_idx);
    let members = (doc.token(entries_idx).unwrap().size / 2) as usize;

    let mut parsed: Vec<(Vec<u8>, u64, u32, u32)> = Vec::with_capacity(members);
    let mut i = entries_idx + 1;
    while i < end {
        let value = i + 1;
        let key_ok = doc.token(i).is_some_and(|t| t.r#type == JSON_STRING);
        let val_tok = doc.token(value);
        let val_ok = value < end
            && val_tok.is_some_and(|t| t.r#type == JSON_ARRAY && (t.size == 2 || t.size == 3));
        if !key_ok || !val_ok {
            return Err(invalid());
        }
        let mut name = Vec::new();
        if !doc.string_bytes(i, &mut name) {
            return Err(invalid());
        }
        let offset = doc
            .item(value, 0)
            .and_then(|idx| doc.uint32(idx))
            .ok_or_else(invalid)?;
        let length = doc
            .item(value, 1)
            .and_then(|idx| doc.uint32(idx))
            .ok_or_else(invalid)?;
        let extra = if val_tok.unwrap().size == 3 {
            doc.item(value, 2)
                .and_then(|idx| doc.uint32(idx))
                .ok_or_else(invalid)?
        } else {
            0
        };
        parsed.push((name, u64::from(offset), length, extra));
        i = doc.next(value);
    }

    parsed.sort_by(|a, b| a.0.cmp(&b.0));

    let entry_alloc_count = parsed.len().max(1);
    let entries_ptr = unsafe {
        libc::calloc(entry_alloc_count, core::mem::size_of::<pack_entry_t>())
    }
    .cast::<pack_entry_t>();
    let name_bytes: usize = parsed.iter().map(|(n, _, _, _)| n.len() + 1).sum();
    let names_ptr = unsafe { libc::malloc(name_bytes + 1) }.cast::<c_char>();
    if entries_ptr.is_null() || names_ptr.is_null() {
        unsafe {
            libc::free(entries_ptr.cast::<c_void>());
            libc::free(names_ptr.cast::<c_void>());
        }
        return Err(invalid());
    }

    let mut cursor = 0usize;
    for (idx, (name, offset, length, extra)) in parsed.iter().enumerate() {
        unsafe {
            let dst = names_ptr.add(cursor);
            if !name.is_empty() {
                ptr::copy_nonoverlapping(name.as_ptr(), dst.cast::<u8>(), name.len());
            }
            *dst.add(name.len()) = 0;
            *entries_ptr.add(idx) = pack_entry_t {
                name: dst,
                offset: *offset,
                length: *length,
                extra: *extra,
            };
        }
        cursor += name.len() + 1;
    }
    unsafe {
        *names_ptr.add(cursor) = 0;
    }
    pack.entries = entries_ptr;
    pack.names = names_ptr;
    pack.count = parsed.len() as c_uint;

    let mgr = ASSETS.load(Ordering::Acquire);
    let bin_path = CString::new(format!("game/{blob}.bin")).map_err(|_| {
        pack.close();
        format!("{blob}.bin is missing (pack {kind})")
    })?;
    pack.asset = if mgr.is_null() {
        ptr::null_mut()
    } else {
        unsafe { asset_open(mgr, bin_path.as_ptr(), AASSET_MODE_BUFFER) }
    };
    if pack.asset.is_null() {
        pack.close();
        return Err(format!("{blob}.bin is missing (pack {kind})"));
    }

    let asset_len = unsafe { asset_length64(pack.asset) };
    if asset_len < 0 {
        pack.close();
        return Err(format!("{blob}.bin is missing (pack {kind})"));
    }
    pack.bytes = asset_len as usize;

    if pack.bytes > 0 {
        // Stored uncompressed, the asset is a range of the APK: mapped in place,
        // and readable through the APK's descriptor.
        let mut start: i64 = 0;
        let mut size: i64 = 0;
        pack.fd = unsafe { asset_open_fd64(pack.asset, &mut start, &mut size) };
        pack.base = start as u64;
        pack.blob = unsafe { asset_buffer(pack.asset) }.cast::<u8>();
        if pack.blob.is_null() || pack.fd < 0 {
            pack.close();
            return Err(format!("{blob}.bin is compressed in the APK (pack {kind})"));
        }
    }

    let entries_slice = unsafe { slice::from_raw_parts(pack.entries, pack.count as usize) };
    for e in entries_slice {
        if e.offset > pack.bytes as u64 || u64::from(e.length) > (pack.bytes as u64) - e.offset {
            pack.close();
            return Err(format!("{blob}.bin is shorter than the {kind} index"));
        }
    }

    Ok(())
}

unsafe fn write_error(error: *mut c_char, cap: usize, msg: &str) {
    if error.is_null() || cap == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let n = bytes.len().min(cap - 1);
    unsafe {
        if n > 0 {
            ptr::copy_nonoverlapping(bytes.as_ptr(), error.cast::<u8>(), n);
        }
        *error.add(n) = 0;
    }
}

// ---- C ABI exports (platforms/android/jni/packs.h) ----

/// Set the APK's `AAssetManager`; called once before any pack opens.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn packs_use(manager: *mut AAssetManager) {
    ASSETS.store(manager, Ordering::Release);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pack_open(
    pack: *mut pack_t,
    kind: *const c_char,
    error: *mut c_char,
    error_cap: usize,
) -> bool {
    if pack.is_null() {
        return false;
    }
    let pack_ref = unsafe { &mut *pack };
    *pack_ref = pack_t::empty();
    if kind.is_null() {
        unsafe { write_error(error, error_cap, "pack kind is null") };
        return false;
    }
    let Ok(kind_str) = unsafe { CStr::from_ptr(kind) }.to_str() else {
        unsafe { write_error(error, error_cap, "pack kind is not valid UTF-8") };
        return false;
    };
    match open_pack_impl(pack_ref, kind_str) {
        Ok(()) => true,
        Err(msg) => {
            unsafe { write_error(error, error_cap, &msg) };
            false
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pack_close(pack: *mut pack_t) {
    if pack.is_null() {
        return;
    }
    let p = unsafe { &mut *pack };
    if !p.asset.is_null() {
        unsafe { asset_close(p.asset) };
    }
    if p.fd >= 0 {
        unsafe { libc::close(p.fd) };
    }
    unsafe {
        libc::free(p.entries.cast::<c_void>());
        libc::free(p.names.cast::<c_void>());
    }
    *p = pack_t::empty();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pack_find(pack: *const pack_t, name: *const c_char) -> *const pack_entry_t {
    if pack.is_null() || name.is_null() {
        return ptr::null();
    }
    let p = unsafe { &*pack };
    let needle = unsafe { CStr::from_ptr(name) }.to_bytes();
    find_entry_bytes(p, needle)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pack_view(
    pack: *const pack_t,
    name: *const c_char,
    length: *mut u32,
) -> *const u8 {
    let e = unsafe { pack_find(pack, name) };
    if e.is_null() {
        return ptr::null();
    }
    let entry = unsafe { &*e };
    let data = unsafe { pack_data(pack, e) };
    if entry.length >= 8 && !data.is_null() {
        let magic = unsafe { slice::from_raw_parts(data, 4) };
        if magic == b"D64Z" {
            return ptr::null();
        }
    }
    if !length.is_null() {
        unsafe { *length = entry.length };
    }
    data
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn pack_read(
    pack: *const pack_t,
    name: *const c_char,
    out: *mut u8,
    cap: u32,
) -> u32 {
    let e = unsafe { pack_find(pack, name) };
    if e.is_null() {
        return 0;
    }
    let p = unsafe { &*pack };
    let entry = unsafe { &*e };
    let data = p.entry_bytes(entry);
    if data.len() < 8 || &data[..4] != b"D64Z" {
        if !out.is_null() && cap >= entry.length && entry.length > 0 {
            unsafe { ptr::copy_nonoverlapping(data.as_ptr(), out, entry.length as usize) };
        }
        return entry.length;
    }
    let length = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    if out.is_null() || cap < length {
        return length;
    }
    if length == 0 {
        return 0;
    }
    let dst = unsafe { slice::from_raw_parts_mut(out, length as usize) };
    inflate_d64z(data, dst)
}

/// Read an entire asset under `assets/game/`, NUL-terminated; `NULL` when missing.
/// Caller frees the returned buffer with `libc::free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn game_asset(name: *const c_char, length: *mut usize) -> *mut c_char {
    if name.is_null() {
        return ptr::null_mut();
    }
    let Ok(name_str) = unsafe { CStr::from_ptr(name) }.to_str() else {
        return ptr::null_mut();
    };
    let Some(bytes) = read_game_asset(name_str) else {
        return ptr::null_mut();
    };
    let buf = unsafe { libc::malloc(bytes.len() + 1) }.cast::<c_char>();
    if buf.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), bytes.len());
        }
        *buf.add(bytes.len()) = 0;
        if !length.is_null() {
            *length = bytes.len();
        }
    }
    buf
}

/// Read an entire file, NUL-terminated; `NULL` on failure.
/// Caller frees the returned buffer with `libc::free`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn read_file(path: *const c_char, length: *mut usize) -> *mut c_char {
    if path.is_null() {
        return ptr::null_mut();
    }
    #[cfg(unix)]
    let fs_path = {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        Path::new(OsStr::from_bytes(unsafe { CStr::from_ptr(path) }.to_bytes()))
    };
    #[cfg(not(unix))]
    let fs_path = {
        let Ok(s) = unsafe { CStr::from_ptr(path) }.to_str() else {
            return ptr::null_mut();
        };
        Path::new(s)
    };
    let Ok(bytes) = std::fs::read(fs_path) else {
        return ptr::null_mut();
    };
    let buf = unsafe { libc::malloc(bytes.len() + 1) }.cast::<c_char>();
    if buf.is_null() {
        return ptr::null_mut();
    }
    unsafe {
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), bytes.len());
        }
        *buf.add(bytes.len()) = 0;
        if !length.is_null() {
            *length = bytes.len();
        }
    }
    buf
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;
    use miniz_oxide::deflate::compress_to_vec;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static TEST_LOCK: Mutex<()> = Mutex::new(());
    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = TMP_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "d64-packs-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("game")).unwrap();
            Self(dir)
        }

        fn game(&self) -> PathBuf {
            self.0.join("game")
        }

        fn root(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn make_d64z(raw: &[u8]) -> Vec<u8> {
        let deflated = compress_to_vec(raw, 6);
        let mut blob = Vec::from(&b"D64Z"[..]);
        blob.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        blob.extend_from_slice(&deflated);
        blob
    }

    #[test]
    fn open_lookup_view_d64z_and_pread_fd() {
        let _guard = TEST_LOCK.lock().unwrap();
        let tmp = TempDir::new("basic");

        let plain = b"RIFFwebp-image-bytes".to_vec();
        let decoded = b"FDI1".iter().copied().chain(b"pixels".repeat(40)).collect::<Vec<u8>>();
        let packed = make_d64z(&decoded);

        let mut bin = Vec::new();
        let off_plain = bin.len();
        bin.extend_from_slice(&plain);
        let off_packed = bin.len();
        bin.extend_from_slice(&packed);

        std::fs::write(tmp.game().join("images.bin"), &bin).unwrap();
        std::fs::write(
            tmp.game().join("images.json"),
            format!(
                r#"{{"version":1,"blob":"images","entries":{{"z/webp":[{off_plain},{}],"a/deflated":[{off_packed},{}],"m/alias":[{off_packed},{},77]}}}}"#,
                plain.len(),
                packed.len(),
                packed.len()
            ),
        )
        .unwrap();

        let mut mgr = HostAssetManager::new(tmp.root()).unwrap();
        unsafe { packs_use(mgr.as_mut_ptr()) };

        let mut pack = pack_t::empty();
        pack.open("images").expect("images pack opens");
        assert_eq!(pack.count, 3);
        assert!(pack.fd >= 0);
        assert!(pack.base > 0);

        // Binary lookup finds sorted entries and rejects missing names.
        let e_alias = pack.find("m/alias").expect("alias exists");
        assert_eq!(e_alias.offset, off_packed as u64);
        assert_eq!(e_alias.length, packed.len() as u32);
        assert_eq!(e_alias.extra, 77);
        assert!(pack.find("missing").is_none());

        // Descriptor pread at pack.base + entry.offset matches mapped blob.
        let mut fd_buf = vec![0u8; packed.len()];
        let n = unsafe {
            libc::pread(
                pack.fd,
                fd_buf.as_mut_ptr().cast::<c_void>(),
                fd_buf.len(),
                (pack.base + e_alias.offset) as libc::off_t,
            )
        };
        assert_eq!(n, packed.len() as isize);
        assert_eq!(fd_buf, packed);
        assert_eq!(pack.entry_bytes(e_alias), packed.as_slice());

        // pack_view returns zero-copy slice for plain/WebP, None for D64Z.
        assert_eq!(pack.view("z/webp"), Some(plain.as_slice()));
        assert_eq!(pack.view("a/deflated"), None);
        assert_eq!(pack.view("missing"), None);

        // pack_read queries decoded size and inflates D64Z accurately.
        assert_eq!(pack.read_into("a/deflated", None), decoded.len() as u32);
        assert_eq!(pack.read("a/deflated").as_deref(), Some(decoded.as_slice()));
        assert_eq!(pack.read("z/webp").as_deref(), Some(plain.as_slice()));

        // C ABI pack_view & pack_read parity.
        unsafe {
            let mut vlen = 0u32;
            let k_webp = CString::new("z/webp").unwrap();
            let k_def = CString::new("a/deflated").unwrap();
            let vptr = pack_view(&pack, k_webp.as_ptr(), &mut vlen);
            assert!(!vptr.is_null());
            assert_eq!(vlen as usize, plain.len());
            assert_eq!(slice::from_raw_parts(vptr, vlen as usize), plain.as_slice());
            assert!(pack_view(&pack, k_def.as_ptr(), &mut vlen).is_null());

            let qlen = pack_read(&pack, k_def.as_ptr(), ptr::null_mut(), 0);
            assert_eq!(qlen as usize, decoded.len());
            let mut out = vec![0u8; qlen as usize];
            assert_eq!(pack_read(&pack, k_def.as_ptr(), out.as_mut_ptr(), qlen), qlen);
            assert_eq!(out, decoded);
        }

        pack.close();
        assert_eq!(pack.fd, -1);
        assert_eq!(host_open_assets(), 0);
        unsafe { packs_use(ptr::null_mut()) };
    }

    #[test]
    fn streams_share_audio_blob_and_empty_pack_opens() {
        let _guard = TEST_LOCK.lock().unwrap();
        let tmp = TempDir::new("streams");

        let audio = b"OggS-fake-opus-payload";
        std::fs::write(tmp.game().join("audio.bin"), audio).unwrap();
        std::fs::write(
            tmp.game().join("streams.json"),
            format!(
                r#"{{"version":1,"blob":"audio","entries":{{"voice/1":[0,{},1250]}}}}"#,
                audio.len()
            ),
        )
        .unwrap();
        std::fs::write(tmp.game().join("data.bin"), b"").unwrap();
        std::fs::write(
            tmp.game().join("data.json"),
            r#"{"version":1,"blob":"data","entries":{}}"#,
        )
        .unwrap();

        let mut mgr = HostAssetManager::new(tmp.root()).unwrap();
        unsafe { packs_use(mgr.as_mut_ptr()) };

        let mut streams = pack_t::empty();
        streams.open("streams").expect("streams opens with audio blob");
        let e = streams.find("voice/1").unwrap();
        assert_eq!(e.extra, 1250);
        assert_eq!(streams.view("voice/1"), Some(audio.as_slice()));
        streams.close();

        let mut data = pack_t::empty();
        data.open("data").expect("empty data pack opens");
        assert_eq!(data.count, 0);
        assert_eq!(data.bytes, 0);
        assert_eq!(data.fd, -1);
        data.close();

        assert_eq!(host_open_assets(), 0);
        unsafe { packs_use(ptr::null_mut()) };
    }

    #[test]
    fn rejects_corrupt_d64z_and_invalid_indexes_without_leaking() {
        let _guard = TEST_LOCK.lock().unwrap();
        let tmp = TempDir::new("reject");

        // 1. Corrupt D64Z payloads (bad stream, truncated, trailing garbage, wrong length).
        let raw = b"hello director64".repeat(4);
        let mut bad_trailing = make_d64z(&raw);
        bad_trailing.push(0x99);
        let mut bad_length = make_d64z(&raw);
        bad_length[4..8].copy_from_slice(&((raw.len() as u32) + 1).to_be_bytes());
        let bad_stream = b"D64Z\x00\x00\x00\x10\xff\xff\xff\xff".to_vec();

        let mut bin = Vec::new();
        let o0 = bin.len();
        bin.extend_from_slice(&bad_trailing);
        let o1 = bin.len();
        bin.extend_from_slice(&bad_length);
        let o2 = bin.len();
        bin.extend_from_slice(&bad_stream);

        std::fs::write(tmp.game().join("images.bin"), &bin).unwrap();
        std::fs::write(
            tmp.game().join("images.json"),
            format!(
                r#"{{"version":1,"blob":"images","entries":{{"trailing":[{o0},{}],"wronglen":[{o1},{}],"corrupt":[{o2},{}]}}}}"#,
                bad_trailing.len(),
                bad_length.len(),
                bad_stream.len()
            ),
        )
        .unwrap();

        let mut mgr = HostAssetManager::new(tmp.root()).unwrap();
        unsafe { packs_use(mgr.as_mut_ptr()) };

        let mut pack = pack_t::empty();
        pack.open("images").unwrap();
        assert_eq!(pack.read("trailing"), None);
        assert_eq!(pack.read("wronglen"), None);
        assert_eq!(pack.read("corrupt"), None);
        pack.close();

        // 2. Invalid index files and compressed blob rejection.
        let cases: &[(&str, &str)] = &[
            (r#"{"version":2,"blob":"audio","entries":{}}"#, "version 1"),
            (r#"{"version":1,"blob":"../audio","entries":{}}"#, "version 1"),
            (r#"{"version":1,"blob":"video","entries":{}}"#, "version 1"),
            (r#"{"version":1,"blob":"audio","entries":{"c":[-1,3]}}"#, "version 1"),
            (r#"{"version":1,"blob":"audio","entries":{"c":[0,1.5]}}"#, "version 1"),
            (r#"{"version":1,"blob":"audio","entries":{"c":[0,1,-1]}}"#, "version 1"),
            (r#"{"version":1,"blob":"audio","entries":{"c":[0,999]}}"#, "shorter"),
        ];
        std::fs::write(tmp.game().join("audio.bin"), b"1234").unwrap();
        for (json_text, expected_err) in cases {
            std::fs::write(tmp.game().join("audio.json"), json_text).unwrap();
            let err = pack.open("audio").unwrap_err();
            assert!(
                err.contains(expected_err),
                "expected {expected_err:?} in {err:?} for {json_text}"
            );
            assert_eq!(host_open_assets(), 0);
            assert_eq!(pack.fd, -1);
        }

        // Compressed APK blob marker.
        std::fs::write(
            tmp.game().join("audio.json"),
            r#"{"version":1,"blob":"audio","entries":{"c":[0,4]}}"#,
        )
        .unwrap();
        std::fs::write(tmp.game().join("audio.bin.compressed"), b"").unwrap();
        let err = pack.open("audio").unwrap_err();
        assert!(err.contains("audio.bin is compressed"), "got {err:?}");
        assert_eq!(host_open_assets(), 0);

        // Missing pack json.
        let err = pack.open("nonexistent").unwrap_err();
        assert!(err.contains("nonexistent.json is missing"), "got {err:?}");
        assert_eq!(host_open_assets(), 0);

        // read_file & game_asset C ABI helpers.
        unsafe {
            let mut len = 0usize;
            let p_c = CString::new(tmp.game().join("audio.bin").to_str().unwrap()).unwrap();
            let ptr = read_file(p_c.as_ptr(), &mut len);
            assert!(!ptr.is_null());
            assert_eq!(len, 4);
            assert_eq!(CStr::from_ptr(ptr).to_bytes(), b"1234");
            libc::free(ptr.cast::<c_void>());

            let g_c = CString::new("audio.bin").unwrap();
            let gptr = game_asset(g_c.as_ptr(), &mut len);
            assert!(!gptr.is_null());
            assert_eq!(len, 4);
            assert_eq!(CStr::from_ptr(gptr).to_bytes(), b"1234");
            libc::free(gptr.cast::<c_void>());
        }
        assert_eq!(host_open_assets(), 0);
        unsafe { packs_use(ptr::null_mut()) };
    }
}
