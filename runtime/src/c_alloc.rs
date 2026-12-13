//! C-compatible heap allocation shim for the C-to-Rust transition.
//!
//! On native/Android targets where C callers may `free()` a buffer returned by
//! Rust, this delegates to `libc::{calloc, malloc, realloc, free}`. On pure
//! `wasm32-unknown-unknown`, where all callers are Rust, it uses `std::alloc`.

#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn c_calloc(count: usize, size: usize) -> *mut u8 {
    unsafe { libc::calloc(count, size) as *mut u8 }
}

#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn c_malloc(size: usize) -> *mut u8 {
    unsafe { libc::malloc(size) as *mut u8 }
}

#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn c_realloc(ptr: *mut u8, size: usize) -> *mut u8 {
    unsafe { libc::realloc(ptr as *mut libc::c_void, size) as *mut u8 }
}

#[cfg(not(target_arch = "wasm32"))]
pub unsafe fn c_free(ptr: *mut u8) {
    unsafe { libc::free(ptr as *mut libc::c_void) };
}

#[cfg(target_arch = "wasm32")]
pub unsafe fn c_calloc(count: usize, size: usize) -> *mut u8 {
    let Some(total) = count.checked_mul(size) else {
        return core::ptr::null_mut();
    };
    let Some(alloc_size) = total.checked_add(8) else {
        return core::ptr::null_mut();
    };
    let Ok(layout) = std::alloc::Layout::from_size_align(alloc_size, 8) else {
        return core::ptr::null_mut();
    };
    let raw = unsafe { std::alloc::alloc_zeroed(layout) };
    if raw.is_null() {
        return core::ptr::null_mut();
    }
    unsafe {
        *(raw as *mut usize) = alloc_size;
        raw.add(8)
    }
}

#[cfg(target_arch = "wasm32")]
pub unsafe fn c_malloc(size: usize) -> *mut u8 {
    unsafe { c_calloc(size.max(1), 1) }
}

#[cfg(target_arch = "wasm32")]
pub unsafe fn c_realloc(ptr: *mut u8, size: usize) -> *mut u8 {
    if ptr.is_null() {
        return unsafe { c_malloc(size) };
    }
    if size == 0 {
        unsafe { c_free(ptr) };
        return core::ptr::null_mut();
    }
    let old_raw = unsafe { ptr.sub(8) };
    let old_alloc = unsafe { *(old_raw as *const usize) };
    let old_len = old_alloc.saturating_sub(8);
    let new_ptr = unsafe { c_calloc(size, 1) };
    if new_ptr.is_null() {
        return core::ptr::null_mut();
    }
    let copy_len = old_len.min(size);
    unsafe {
        core::ptr::copy_nonoverlapping(ptr, new_ptr, copy_len);
        c_free(ptr);
    }
    new_ptr
}

#[cfg(target_arch = "wasm32")]
pub unsafe fn c_free(ptr: *mut u8) {
    if ptr.is_null() {
        return;
    }
    let raw = unsafe { ptr.sub(8) };
    let alloc_size = unsafe { *(raw as *const usize) };
    if let Ok(layout) = std::alloc::Layout::from_size_align(alloc_size, 8) {
        unsafe { std::alloc::dealloc(raw, layout) };
    }
}
