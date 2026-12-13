//! Pure-Rust D64W (WebP-packed FDI) header validation and RGBA/FDI decoding.
//!
//! Replaces `runtime/compositor/webp_image.c` and eliminates `third_party/libwebp`.

use std::io::Cursor;

use image_webp::WebPDecoder;

pub const BITMAP_TILE_SIZE: u32 = 32;
pub const BITMAP_TEXTURE_LIMIT: u32 = 1024;

#[inline]
pub fn bitmap_needs_tiles(width: u32, height: u32) -> bool {
    width > BITMAP_TEXTURE_LIMIT || height > BITMAP_TEXTURE_LIMIT
}

#[inline]
pub fn bitmap_tile_pixels(width: u32, height: u32) -> u64 {
    (u64::from(width) + 31) / 32 * ((u64::from(height) + 31) / 32) * 1024
}

#[inline]
pub fn bitmap_plane_pixels(width: u32, height: u32) -> u64 {
    if bitmap_needs_tiles(width, height) {
        bitmap_tile_pixels(width, height)
    } else {
        u64::from(width) * u64::from(height)
    }
}

#[inline]
pub fn bitmap_tile_index(width: u32, x: u32, y: u32) -> u32 {
    ((y / 32) * ((width + 31) / 32) + x / 32) * 1024 + (y % 32) * 32 + (x % 32)
}

#[inline]
fn be32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}

#[inline]
fn be16(p: &[u8]) -> u32 {
    u32::from(u16::from_be_bytes([p[0], p[1]]))
}

pub fn is_packed(data: &[u8]) -> bool {
    data.len() > 40 && &data[..4] == b"D64W"
}

pub struct WebpHeaderInfo {
    pub stored_length: u32,
    pub width: u32,
    pub height: u32,
    pub wide: bool,
    pub planes: bool,
    pub alpha_offset: u32,
}

pub fn parse_header(data: &[u8]) -> Option<WebpHeaderInfo> {
    if !is_packed(data) {
        return None;
    }
    let header = &data[8..40];
    let stored = be32(&data[4..8]);
    let w = be16(&header[8..10]);
    let h = be16(&header[10..12]);
    let wide = &header[..4] == b"FDI2";
    let planes = &header[..4] == b"FDIA";
    if stored < 32
        || be32(&header[4..8]) != stored
        || w == 0
        || h == 0
        || !(wide || planes || &header[..4] == b"FDI1")
    {
        return None;
    }
    let plane = bitmap_plane_pixels(w, h);
    let alpha_offset = if planes { be32(&header[20..24]) } else { 0 };
    let color_bytes = plane.checked_mul(if wide { 4 } else { 2 })?;
    if 32u64.checked_add(color_bytes)? > u64::from(stored) {
        return None;
    }
    if planes && u64::from(alpha_offset).checked_add(plane)? > u64::from(stored) {
        return None;
    }
    Some(WebpHeaderInfo {
        stored_length: stored,
        width: w,
        height: h,
        wide,
        planes,
        alpha_offset,
    })
}

pub fn decode_rgba_into(data: &[u8], out_rgba: &mut [u8], width: u32, height: u32) -> bool {
    if !is_packed(data) {
        return false;
    }
    let Ok(mut dec) = WebPDecoder::new(Cursor::new(&data[40..])) else {
        return false;
    };
    let (w, h) = dec.dimensions();
    if w != width || h != height {
        return false;
    }
    let rgba_len = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    if out_rgba.len() < rgba_len {
        return false;
    }
    if dec.has_alpha() {
        dec.read_image(&mut out_rgba[..rgba_len]).is_ok()
    } else {
        let rgb_len = (width as usize).saturating_mul(height as usize).saturating_mul(3);
        let mut rgb = vec![0u8; rgb_len];
        if dec.read_image(&mut rgb).is_err() {
            return false;
        }
        for (src, dst) in rgb.chunks_exact(3).zip(out_rgba[..rgba_len].chunks_exact_mut(4)) {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
            dst[3] = 255;
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_webp_packed(data: *const u8, length: u32) -> bool {
    if data.is_null() {
        return false;
    }
    is_packed(unsafe { core::slice::from_raw_parts(data, length as usize) })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_webp_header(
    data: *const u8,
    length: u32,
    stored_length: *mut u32,
    width: *mut u32,
    height: *mut u32,
) -> *const u8 {
    if data.is_null() {
        return core::ptr::null();
    }
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    let Some(info) = parse_header(slice) else {
        return core::ptr::null();
    };
    if !stored_length.is_null() {
        unsafe { *stored_length = info.stored_length };
    }
    if !width.is_null() {
        unsafe { *width = info.width };
    }
    if !height.is_null() {
        unsafe { *height = info.height };
    }
    unsafe { data.add(8) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_webp_decode_rgba(
    data: *const u8,
    length: u32,
    out_rgba: *mut u8,
    width: u32,
    height: u32,
) -> bool {
    if data.is_null() || out_rgba.is_null() {
        return false;
    }
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    let bytes = (width as usize).saturating_mul(height as usize).saturating_mul(4);
    let out = unsafe { core::slice::from_raw_parts_mut(out_rgba, bytes) };
    decode_rgba_into(slice, out, width, height)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_webp_fdi(
    data: *const u8,
    length: u32,
    out_length: *mut u32,
) -> *mut u8 {
    if !out_length.is_null() {
        unsafe { *out_length = 0 };
    }
    if data.is_null() {
        return core::ptr::null_mut();
    }
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    let Some(info) = parse_header(slice) else {
        return core::ptr::null_mut();
    };
    let rgba_len = (info.width as usize)
        .saturating_mul(info.height as usize)
        .saturating_mul(4);
    let mut rgba = vec![0u8; rgba_len];
    if !decode_rgba_into(slice, &mut rgba, info.width, info.height) {
        return core::ptr::null_mut();
    }
    // Allocate via c_calloc because C callers free the returned buffer with free().
    let ptr = unsafe { crate::c_alloc::c_calloc(info.stored_length as usize, 1) };
    if ptr.is_null() {
        return core::ptr::null_mut();
    }
    let out = unsafe { core::slice::from_raw_parts_mut(ptr, info.stored_length as usize) };
    out[..32].copy_from_slice(&slice[8..40]);
    let tiled = bitmap_needs_tiles(info.width, info.height);
    for y in 0..info.height {
        for x in 0..info.width {
            let p_off = ((y as usize) * (info.width as usize) + (x as usize)) * 4;
            let p = &rgba[p_off..p_off + 4];
            let slot = if tiled {
                bitmap_tile_index(info.width, x, y) as usize
            } else {
                (y as usize) * (info.width as usize) + (x as usize)
            };
            if info.wide {
                out[32 + slot * 4..32 + slot * 4 + 4].copy_from_slice(p);
                continue;
            }
            let word: u16 = ((u16::from(p[0] >> 3)) << 11)
                | ((u16::from(p[1] >> 3)) << 6)
                | ((u16::from(p[2] >> 3)) << 1)
                | u16::from(p[3] > 0);
            out[32 + slot * 2] = (word >> 8) as u8;
            out[33 + slot * 2] = word as u8;
            if info.planes {
                out[info.alpha_offset as usize + slot] = p[3];
            }
        }
    }
    if !out_length.is_null() {
        unsafe { *out_length = info.stored_length };
    }
    ptr
}
