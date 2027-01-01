//! Image decoding (FDI1/FDI2/FDIA/FDIC/WebP), LRU/plane cache, and Mask9 composition.
//!
//! Replaces `runtime/compositor/compositor_images.c` and incorporates the inline
//! helpers it uses from `compositor_internal.h`, `bitmap_tiles.h`, `image_plan.h`,
//! and `ink.h`.

use core::ffi::{c_char, c_int, c_uint, c_void};

use crate::c_abi::{
    WC_IMAGE_HASH_SLOTS, WC_IMAGE_SLOTS, WC_PLANE_HASH_SLOTS, dg_film_asset, dg_film_layer_t,
    dg_member, dg_member_image, dg_member_pattern, dg_member_t, dg_runtime_t, dg_shape_texture,
    dg_sprite_t, lv_fail, lv_runtime_t, wc_cached_plane_t, wc_image_t, wc_t,
};
use crate::c_alloc::{c_free, c_malloc};
use crate::c_helpers::{cstr_bytes, cstr_eq_ptr, dg_p_d7, dg_p_d85, dg_p_modern};
use crate::compositor::webp::{
    bitmap_needs_tiles, bitmap_plane_pixels, bitmap_tile_index, bitmap_tile_pixels,
    dg_webp_decode_rgba, dg_webp_fdi, dg_webp_header, dg_webp_packed,
};
use crate::director::imaging::{
    dg_bitmap_alpha16, dg_bitmap_ink16_v, dg_bitmap_ink32_v, dg_ink_whole_rect_v, dg_mask_alpha_v,
    dg_mask_pair_v, dg_rich_pixel32,
};

// ---------------------------------------------------------------------------
// Pixel format helpers (from runtime/compositor/compositor_internal.h)
// ---------------------------------------------------------------------------

#[inline]
pub(crate) const fn rgba(r: u32, g: u32, b: u32, a: u32) -> u32 {
    r | (g << 8) | (b << 16) | (a << 24)
}

#[inline]
pub(crate) const fn five(v: u32) -> u32 {
    (v << 3) | (v >> 2)
}

#[inline]
pub(crate) const fn from5551(v: u16) -> u32 {
    let v = v as u32;
    rgba(
        five((v >> 11) & 31),
        five((v >> 6) & 31),
        five((v >> 1) & 31),
        if (v & 1) != 0 { 255 } else { 0 },
    )
}

#[inline]
pub(crate) const fn from8888(v: u32) -> u32 {
    rgba(v >> 24, (v >> 16) & 255, (v >> 8) & 255, v & 255)
}

// ---------------------------------------------------------------------------
// FDI header / FDIA / FDIC helpers (from runtime/director/ink.h)
// ---------------------------------------------------------------------------

#[inline]
pub(crate) const fn dg_fdi_follow_alpha(header: &[u8]) -> bool {
    (header[16] & 1) != 0
}

#[inline]
pub(crate) const fn dg_fdi_rich_text(header: &[u8]) -> bool {
    (header[16] & 2) != 0
}

#[inline]
pub(crate) const fn dg_fdi_depth(header: &[u8]) -> u32 {
    header[19] as u32
}

#[inline]
pub(crate) const fn dg_fdi_palette_brush(data: &[u8]) -> bool {
    data[0] == b'F' && data[1] == b'D' && data[2] == b'I' && data[3] == b'C' && (data[16] & 4) != 0
}

#[inline]
pub(crate) const fn dg_fdi_be32(p: &[u8]) -> u32 {
    ((p[0] as u32) << 24) | ((p[1] as u32) << 16) | ((p[2] as u32) << 8) | (p[3] as u32)
}

#[inline]
pub(crate) const fn dg_fdi_be16(p: &[u8]) -> u32 {
    ((p[0] as u32) << 8) | (p[1] as u32)
}

#[inline]
pub(crate) fn dg_fdia_size(width: u32, height: u32, alpha_offset: &mut u32) -> u32 {
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return 0;
    }
    let pixels = bitmap_plane_pixels(width, height);
    if pixels > u64::from((u32::MAX - 39) / 3) {
        return 0;
    }
    let offset = ((32u64 + pixels * 2 + 7) & !7u64) as u32;
    *alpha_offset = offset;
    offset + pixels as u32
}

#[inline]
pub(crate) fn dg_fdia_valid(
    header: &[u8],
    length: u32,
    width: u32,
    height: u32,
    alpha_offset: &mut u32,
) -> bool {
    let expected = dg_fdia_size(width, height, alpha_offset);
    header.len() >= 32
        && length >= 32
        && expected != 0
        && length == expected
        && header[0] == b'F'
        && header[1] == b'D'
        && header[2] == b'I'
        && header[3] == b'A'
        && dg_fdi_be32(&header[4..8]) == expected
        && dg_fdi_be16(&header[8..10]) == width
        && dg_fdi_be16(&header[10..12]) == height
        && dg_fdi_follow_alpha(header)
        && dg_fdi_be32(&header[20..24]) == *alpha_offset
}

#[inline]
pub(crate) const fn dg_fdic_bits(header: &[u8]) -> u32 {
    header[18] as u32
}

#[inline]
pub(crate) const fn dg_fdic_colors(header: &[u8]) -> u32 {
    dg_fdi_be16(&[header[20], header[21]])
}

#[inline]
pub(crate) const fn dg_fdic_index_offset(colors: u32) -> u32 {
    (32u32 + colors * 2 + 7) & !7u32
}

#[inline]
pub(crate) const fn dg_fdic_row_bytes(width: u32, bits: u32) -> u32 {
    if bits == 4 { (width + 1) / 2 } else { width }
}

#[inline]
pub(crate) fn dg_fdic_index_bytes(width: u32, height: u32, bits: u32) -> u64 {
    if bitmap_needs_tiles(width, height) {
        bitmap_tile_pixels(width, height) * u64::from(bits) / 8
    } else {
        u64::from(dg_fdic_row_bytes(width, bits)) * u64::from(height)
    }
}

#[inline]
pub(crate) fn dg_fdic_size(width: u32, height: u32, bits: u32, colors: u32) -> u32 {
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return 0;
    }
    let max_colors = if bits == 4 { 16 } else { 256 };
    if (bits != 4 && bits != 8) || colors == 0 || colors > max_colors {
        return 0;
    }
    let total = u64::from(dg_fdic_index_offset(colors)) + dg_fdic_index_bytes(width, height, bits);
    if total > u64::from(u32::MAX) {
        0
    } else {
        total as u32
    }
}

#[inline]
pub(crate) fn dg_fdic_valid(
    header: &[u8],
    length: u32,
    width: u32,
    height: u32,
    bits: &mut u32,
    colors: &mut u32,
    index_offset: &mut u32,
) -> bool {
    if header.len() < 32 || length < 32 {
        return false;
    }
    *bits = dg_fdic_bits(header);
    *colors = dg_fdic_colors(header);
    *index_offset = dg_fdic_index_offset(*colors);
    let expected = dg_fdic_size(width, height, *bits, *colors);
    expected != 0
        && length == expected
        && header[0] == b'F'
        && header[1] == b'D'
        && header[2] == b'I'
        && header[3] == b'C'
        && dg_fdi_be32(&header[4..8]) == expected
        && dg_fdi_be16(&header[8..10]) == width
        && dg_fdi_be16(&header[10..12]) == height
}

#[inline]
pub(crate) fn dg_fdic_index(
    data: &[u8],
    bits: u32,
    index_offset: u32,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
) -> u32 {
    let plane = &data[index_offset as usize..];
    if bitmap_needs_tiles(width, height) {
        let pixel = bitmap_tile_index(width, x, y) as usize;
        if bits == 4 {
            let byte = plane[pixel / 2];
            u32::from(if (pixel & 1) != 0 {
                byte & 15
            } else {
                byte >> 4
            })
        } else {
            u32::from(plane[pixel])
        }
    } else if bits == 4 {
        let row = dg_fdic_row_bytes(width, 4) as usize;
        let byte = plane[(y as usize) * row + (x as usize) / 2];
        u32::from(if (x & 1) != 0 { byte & 15 } else { byte >> 4 })
    } else {
        u32::from(plane[(y as usize) * (width as usize) + (x as usize)])
    }
}

#[inline]
pub(crate) fn dg_fdic_texel(
    data: &[u8],
    bits: u32,
    offset: u32,
    width: u32,
    height: u32,
    x: u32,
    y: u32,
) -> u16 {
    let idx = dg_fdic_index(data, bits, offset, width, height, x, y) as usize;
    let pos = 32 + idx * 2;
    dg_fdi_be16(&data[pos..pos + 2]) as u16
}

// ---------------------------------------------------------------------------
// Coverage hint helper (from runtime/director/image_plan.h)
// ---------------------------------------------------------------------------

#[inline]
pub(crate) fn dg_image_coverage_hint_v(
    d85: bool,
    data: &[u8],
    length: u32,
    ink: u32,
    follow_alpha: bool,
    left: &mut u32,
    top: &mut u32,
    right: &mut u32,
    bottom: &mut u32,
) -> bool {
    if data.len() < 32
        || length < 32
        || (data[27] & 0xf0) != 0xa0
        || (data[27] & 15) > 9
        || dg_fdi_palette_brush(data)
        || (dg_fdi_rich_text(data) && ink != 36)
        || (dg_ink_whole_rect_v(d85, ink) && !follow_alpha)
    {
        return false;
    }
    let width = dg_fdi_be16(&data[8..10]);
    let height = dg_fdi_be16(&data[10..12]);
    if width == 0 || height == 0 {
        return false;
    }
    let shift = u32::from(data[27] & 15);
    let step = 1u32 << shift;
    let l = u32::from(data[28]) << shift;
    let t = u32::from(data[29]) << shift;
    let r = u32::from(data[30]) << shift;
    let b = u32::from(data[31]) << shift;
    if l == 0 && t == 0 && r == 0 && b == 0 {
        *left = 0;
        *top = 0;
        *right = 0;
        *bottom = 0;
        return true;
    }
    if r <= l || b <= t || l >= width || t >= height || r >= width + step || b >= height + step {
        return false;
    }
    *left = l;
    *top = t;
    *right = r.min(width);
    *bottom = b.min(height);
    true
}

// ---------------------------------------------------------------------------
// Fixed-buffer error message formatting (no libc snprintf)
// ---------------------------------------------------------------------------

struct ByteBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> ByteBuf<N> {
    fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    fn push_bytes(&mut self, src: &[u8]) {
        let cap = N.saturating_sub(1);
        let avail = cap.saturating_sub(self.len);
        let n = src.len().min(avail);
        self.buf[self.len..self.len + n].copy_from_slice(&src[..n]);
        self.len += n;
        self.buf[self.len] = 0;
    }

    fn push_u32(&mut self, mut v: u32) {
        let mut tmp = [0u8; 10];
        let mut pos = tmp.len();
        loop {
            pos -= 1;
            tmp[pos] = b'0' + (v % 10) as u8;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        self.push_bytes(&tmp[pos..]);
    }

    fn as_c_ptr(&self) -> *const c_char {
        self.buf.as_ptr() as *const c_char
    }
}

// ---------------------------------------------------------------------------
// FDI decoding (wc_decode_v)
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_decode_v(
    d85: bool,
    d7: bool,
    modern: bool,
    data: *const u8,
    length: u32,
    width: c_uint,
    height: c_uint,
    mut ink: c_uint,
    out: *mut u32,
    follow_alpha: *mut bool,
) -> bool {
    if data.is_null()
        || out.is_null()
        || length < 32
        || width == 0
        || height == 0
        || width > u32::from(u16::MAX)
        || height > u32::from(u16::MAX)
    {
        return false;
    }
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    let rgba32 = &slice[..4] == b"FDI2";
    let planes = &slice[..4] == b"FDIA";
    let indexed = &slice[..4] == b"FDIC";
    let plain = &slice[..4] == b"FDI1";
    let mut alpha_offset: u32 = 0;
    let mut index_offset: u32 = 0;
    let mut bits: u32 = 0;
    let mut colors: u32 = 0;
    let pixels = bitmap_plane_pixels(width, height);
    let valid = if planes {
        dg_fdia_valid(slice, length, width, height, &mut alpha_offset)
    } else if indexed {
        dg_fdic_valid(
            slice,
            length,
            width,
            height,
            &mut bits,
            &mut colors,
            &mut index_offset,
        )
    } else {
        (plain || rgba32)
            && 32u64 + pixels * (if rgba32 { 4 } else { 2 }) == u64::from(length)
            && dg_fdi_be32(&slice[4..8]) == length
            && dg_fdi_be16(&slice[8..10]) == width
            && dg_fdi_be16(&slice[10..12]) == height
    };
    if !valid {
        return false;
    }
    let mut follow = dg_fdi_follow_alpha(slice);
    let rich = dg_fdi_rich_text(slice);
    // Coverage-carrying images are a D7-and-later form; plain D6 reads the
    // matte bit only.
    if !modern {
        follow = false;
    }
    if rich {
        follow = ink == 36;
    }
    if !follow_alpha.is_null() {
        unsafe { *follow_alpha = follow };
    }
    // Multi-bit Director 7 Blend retains the bitmap's exterior matte.
    // One-bit Blend remains rectangular.
    if d7 && !rich && ink == 32 && slice[19] > 1 {
        ink = 8;
    }
    let tiled = bitmap_needs_tiles(width, height);
    let palette_brush = indexed && dg_fdi_palette_brush(slice);
    let header32: &[u8; 32] = slice[..32].try_into().unwrap();
    let out_slice =
        unsafe { core::slice::from_raw_parts_mut(out, (width as usize) * (height as usize)) };
    let apply_rich = |pixel: u32| -> u32 {
        let packed = ((pixel & 255) << 24)
            | ((pixel & 0xff00) << 8)
            | (((pixel >> 16) & 255) << 8)
            | (pixel >> 24);
        from8888(dg_rich_pixel32(packed, header32, ink))
    };
    if !tiled && !rich {
        if palette_brush {
            for y in 0..height {
                let row = &mut out_slice[(y as usize) * (width as usize)..((y + 1) as usize) * (width as usize)];
                for (x, dst) in row.iter_mut().enumerate() {
                    *dst = 0xff00_0000
                        | dg_fdic_index(slice, bits, index_offset, width, height, x as u32, y);
                }
            }
        } else if indexed {
            for y in 0..height {
                let row = &mut out_slice[(y as usize) * (width as usize)..((y + 1) as usize) * (width as usize)];
                for (x, dst) in row.iter_mut().enumerate() {
                    let word = dg_fdic_texel(slice, bits, index_offset, width, height, x as u32, y);
                    *dst = from5551(dg_bitmap_ink16_v(d85, word, ink, follow));
                }
            }
        } else if rgba32 {
            let src = &slice[32..32 + out_slice.len() * 4];
            for (dst, chunk) in out_slice.iter_mut().zip(src.chunks_exact(4)) {
                let raw = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                *dst = from8888(dg_bitmap_ink32_v(d85, raw, ink, follow));
            }
        } else if planes {
            let src = &slice[32..32 + out_slice.len() * 2];
            let alphas = &slice[alpha_offset as usize..alpha_offset as usize + out_slice.len()];
            for ((dst, chunk), &alpha_raw) in
                out_slice.iter_mut().zip(src.chunks_exact(2)).zip(alphas.iter())
            {
                let word = u16::from_be_bytes([chunk[0], chunk[1]]);
                let alpha = dg_bitmap_alpha16(word, alpha_raw, ink);
                *dst = (from5551(word) & 0x00ff_ffff) | (u32::from(alpha) << 24);
            }
        } else {
            let src = &slice[32..32 + out_slice.len() * 2];
            for (dst, chunk) in out_slice.iter_mut().zip(src.chunks_exact(2)) {
                let word = u16::from_be_bytes([chunk[0], chunk[1]]);
                *dst = from5551(dg_bitmap_ink16_v(d85, word, ink, follow));
            }
        }
        return true;
    }
    for y in 0..height {
        let row_base = (y as usize) * (width as usize);
        for x in 0..width {
            let i = if tiled {
                bitmap_tile_index(width, x, y) as usize
            } else {
                row_base + (x as usize)
            };
            let mut pixel = if palette_brush {
                0xff00_0000 | dg_fdic_index(slice, bits, index_offset, width, height, x, y)
            } else if indexed {
                let word = dg_fdic_texel(slice, bits, index_offset, width, height, x, y);
                from5551(if rich {
                    word
                } else {
                    dg_bitmap_ink16_v(d85, word, ink, follow)
                })
            } else if rgba32 {
                let off = 32 + i * 4;
                let raw = dg_fdi_be32(&slice[off..off + 4]);
                from8888(if rich {
                    raw
                } else {
                    dg_bitmap_ink32_v(d85, raw, ink, follow)
                })
            } else if planes {
                let off = 32 + i * 2;
                let word = dg_fdi_be16(&slice[off..off + 2]) as u16;
                let alpha_raw = slice[alpha_offset as usize + i];
                let alpha = if rich {
                    alpha_raw
                } else {
                    dg_bitmap_alpha16(word, alpha_raw, ink)
                };
                (from5551(word) & 0x00ff_ffff) | (u32::from(alpha) << 24)
            } else {
                let off = 32 + i * 2;
                let word = dg_fdi_be16(&slice[off..off + 2]) as u16;
                from5551(if rich {
                    word
                } else {
                    dg_bitmap_ink16_v(d85, word, ink, follow)
                })
            };
            if rich {
                pixel = apply_rich(pixel);
            }
            out_slice[row_base + (x as usize)] = pixel;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Image & derived-plane hash tables, LRU cache, and eviction
// ---------------------------------------------------------------------------

#[inline]
unsafe fn image_hash_key(asset: *const c_char, ink: u32) -> u32 {
    let mut h: u32 = 2166136261u32 ^ ink;
    for &b in unsafe { cstr_bytes(asset) } {
        h = (h ^ u32::from(b)).wrapping_mul(16777619u32);
    }
    h & (WC_IMAGE_HASH_SLOTS - 1)
}

unsafe fn image_hash_insert(c: *mut wc_t, slot: u32) {
    unsafe {
        let mask = WC_IMAGE_HASH_SLOTS - 1;
        let img = &(*c).images[slot as usize];
        let mut idx = image_hash_key(img.name.as_ptr(), img.ink);
        while (*c).image_hash[idx as usize] != 0 {
            idx = (idx + 1) & mask;
        }
        (*c).image_hash[idx as usize] = (slot + 1) as u16;
    }
}

unsafe fn image_hash_remove(c: *mut wc_t, slot: u32) {
    unsafe {
        let mask = WC_IMAGE_HASH_SLOTS - 1;
        let img = &(*c).images[slot as usize];
        let mut idx = image_hash_key(img.name.as_ptr(), img.ink);
        let target = (slot + 1) as u16;
        while (*c).image_hash[idx as usize] != 0 {
            if (*c).image_hash[idx as usize] == target {
                let mut hole = idx;
                let mut next = (hole + 1) & mask;
                while (*c).image_hash[next as usize] != 0 {
                    let s = u32::from((*c).image_hash[next as usize]) - 1;
                    let simg = &(*c).images[s as usize];
                    let home = image_hash_key(simg.name.as_ptr(), simg.ink);
                    if ((next.wrapping_sub(home)) & mask) >= ((next.wrapping_sub(hole)) & mask) {
                        (*c).image_hash[hole as usize] = (*c).image_hash[next as usize];
                        hole = next;
                    }
                    next = (next + 1) & mask;
                }
                (*c).image_hash[hole as usize] = 0;
                return;
            }
            idx = (idx + 1) & mask;
        }
    }
}

unsafe fn image_hash_find(c: *mut wc_t, asset: *const c_char, ink: u32) -> *mut wc_image_t {
    unsafe {
        let mask = WC_IMAGE_HASH_SLOTS - 1;
        let mut idx = image_hash_key(asset, ink);
        while (*c).image_hash[idx as usize] != 0 {
            let slot = usize::from((*c).image_hash[idx as usize]) - 1;
            let image: *mut wc_image_t = &raw mut (*c).images[slot];
            if (*image).ink == ink && cstr_eq_ptr((*image).name.as_ptr(), asset) {
                return image;
            }
            idx = (idx + 1) & mask;
        }
        core::ptr::null_mut()
    }
}

#[inline]
unsafe fn plane_key_hash(key: *const c_void, bytes: usize) -> u64 {
    let mut h: u64 = 14695981039346656037;
    if bytes > 0 && !key.is_null() {
        let slice = unsafe { core::slice::from_raw_parts(key as *const u8, bytes) };
        for &b in slice {
            h = (h ^ u64::from(b)).wrapping_mul(1099511628211);
        }
    }
    h
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_alloc_gpu_id(c: *mut wc_t) -> u32 {
    unsafe {
        (*c).next_gpu_id = (*c).next_gpu_id.wrapping_add(1);
        if (*c).next_gpu_id == 0 {
            (*c).next_gpu_id = (*c).next_gpu_id.wrapping_add(1);
        }
        (*c).next_gpu_id
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_evict_image(c: *mut wc_t, image: *mut wc_image_t) {
    unsafe {
        let base = (*c).images.as_ptr() as usize;
        let addr = image as usize;
        let stride = core::mem::size_of::<wc_image_t>();
        if addr >= base {
            let diff = addr - base;
            if diff % stride == 0 {
                let slot = diff / stride;
                if slot < WC_IMAGE_SLOTS as usize && !(*image).pixels.is_null() {
                    image_hash_remove(c, slot as u32);
                }
            }
        }
        if (*image).gpu_id != 0 {
            if let Some(evict_texture) = (*c).gpu.evict_texture {
                evict_texture((*c).gpu.ctx, (*image).gpu_id);
            }
        }
        (*c).image_bytes = (*c).image_bytes.wrapping_sub((*image).bytes);
        c_free((*image).pixels as *mut u8);
        core::ptr::write_bytes(image, 0, 1);
        (*c).evictions = (*c).evictions.wrapping_add(1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_plane_evict(c: *mut wc_t, plane: *mut wc_cached_plane_t) {
    unsafe {
        let mut link: *mut *mut wc_cached_plane_t = &raw mut (*c).planes;
        while !(*link).is_null() && *link != plane {
            link = &raw mut (**link).next;
        }
        if (*link).is_null() {
            return;
        }
        *link = (*plane).next;
        let bucket = ((*plane).key_hash & u64::from(WC_PLANE_HASH_SLOTS - 1)) as usize;
        let mut hlink: *mut *mut wc_cached_plane_t = &raw mut (*c).plane_hash[bucket];
        while !(*hlink).is_null() && *hlink != plane {
            hlink = &raw mut (**hlink).hash_next;
        }
        if !(*hlink).is_null() {
            *hlink = (*plane).hash_next;
        }
        if (*plane).image.gpu_id != 0 {
            if let Some(evict_texture) = (*c).gpu.evict_texture {
                evict_texture((*c).gpu.ctx, (*plane).image.gpu_id);
            }
        }
        (*c).image_bytes = (*c).image_bytes.wrapping_sub((*plane).image.bytes);
        c_free((*plane).image.pixels as *mut u8);
        c_free(plane as *mut u8);
        (*c).evictions = (*c).evictions.wrapping_add(1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_plane_find(
    c: *mut wc_t,
    kind: c_uint,
    key: *const c_void,
    bytes: usize,
) -> *const wc_image_t {
    unsafe {
        if (*c).cache_disabled {
            return core::ptr::null();
        }
        let hash = plane_key_hash(key, bytes);
        let bucket = (hash & u64::from(WC_PLANE_HASH_SLOTS - 1)) as usize;
        let key_slice = if bytes > 0 {
            core::slice::from_raw_parts(key as *const u8, bytes)
        } else {
            &[]
        };
        let mut p = (*c).plane_hash[bucket];
        while !p.is_null() {
            if (*p).kind == kind && (*p).key_bytes == bytes && (*p).key_hash == hash {
                let p_key = if bytes > 0 {
                    (*p).key.as_slice(bytes)
                } else {
                    &[]
                };
                if p_key == key_slice {
                    (*p).image.last = (*c).serial;
                    (*c).plane_hits = (*c).plane_hits.wrapping_add(1);
                    return &raw const (*p).image;
                }
            }
            p = (*p).hash_next;
        }
        core::ptr::null()
    }
}

// Least recently used, never an image the composite in progress has drawn.
unsafe fn evict_oldest(c: *mut wc_t) -> bool {
    unsafe {
        let mut oldest: *mut wc_image_t = core::ptr::null_mut();
        let mut derived: *mut wc_cached_plane_t = core::ptr::null_mut();
        let mut p = (*c).planes;
        while !p.is_null() {
            // Derived planes are consumed immediately by draw_bitmap, which cannot
            // load another asset. They need no frame-long pin after that CPU draw.
            if oldest.is_null() || (*p).image.last < (*oldest).last {
                oldest = &raw mut (*p).image;
                derived = p;
            }
            p = (*p).next;
        }
        for i in 0..(WC_IMAGE_SLOTS as usize) {
            let image: *mut wc_image_t = &raw mut (*c).images[i];
            if !(*image).pixels.is_null()
                && (*image).last != (*c).serial
                && (oldest.is_null() || (*image).last < (*oldest).last)
            {
                oldest = image;
                derived = core::ptr::null_mut();
            }
        }
        if oldest.is_null() {
            return false;
        }
        if !derived.is_null() {
            wc_plane_evict(c, derived);
        } else {
            wc_evict_image(c, oldest);
        }
        (*c).pressure_evictions = (*c).pressure_evictions.wrapping_add(1);
        true
    }
}

// A cache is optional. If all admitted pictures are still in use, render the
// new plane normally and release it afterward instead of exceeding its budget.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_plane_keep(
    c: *mut wc_t,
    kind: c_uint,
    key: *const c_void,
    bytes: usize,
    replace_prefix: usize,
    image: *const wc_image_t,
) -> *const wc_image_t {
    unsafe {
        if (*c).cache_disabled {
            return core::ptr::null();
        }
        let plane_hdr = core::mem::size_of::<wc_cached_plane_t>();
        let Some(pixels) = ((*image).width as usize)
            .checked_mul((*image).height as usize)
            .and_then(|n| n.checked_mul(core::mem::size_of::<u32>()))
        else {
            return core::ptr::null();
        };
        let Some(alloc_bytes) = plane_hdr.checked_add(bytes) else {
            return core::ptr::null();
        };
        let Some(total) = alloc_bytes.checked_add(pixels) else {
            return core::ptr::null();
        };
        if total > (*c).image_budget {
            return core::ptr::null();
        }
        // Animated instances retain their latest surface, not every historical
        // revision. Mask pairs have no replacement prefix and remain ordinary LRU.
        let prefix_slice = if replace_prefix > 0 {
            core::slice::from_raw_parts(key as *const u8, replace_prefix)
        } else {
            &[]
        };
        let mut p = (*c).planes;
        while !p.is_null() {
            let next = (*p).next;
            if replace_prefix != 0
                && (*p).kind == kind
                && (*p).key_bytes >= replace_prefix
                && (*p).key.as_slice(replace_prefix) == prefix_slice
            {
                wc_plane_evict(c, p);
            }
            p = next;
        }
        let limit = (*c).image_budget - total;
        while (*c).image_bytes > limit && evict_oldest(c) {}
        if (*c).image_bytes > limit {
            return core::ptr::null();
        }
        let plane = c_malloc(alloc_bytes) as *mut wc_cached_plane_t;
        if plane.is_null() {
            return core::ptr::null();
        }
        let hash = plane_key_hash(key, bytes);
        let bucket = (hash & u64::from(WC_PLANE_HASH_SLOTS - 1)) as usize;
        (*plane).next = (*c).planes;
        (*plane).hash_next = (*c).plane_hash[bucket];
        (*plane).image = *image;
        (*plane).key_hash = hash;
        (*plane).key_bytes = bytes;
        (*plane).kind = kind;
        (*plane).image.last = (*c).serial;
        (*plane).image.bytes = total;
        (*plane).image.gpu_id = wc_alloc_gpu_id(c);
        if bytes > 0 {
            core::ptr::copy_nonoverlapping(key as *const u8, (*plane).key.as_mut_ptr(), bytes);
        }
        (*c).planes = plane;
        (*c).plane_hash[bucket] = plane;
        (*c).image_bytes += total;
        (*c).plane_builds = (*c).plane_builds.wrapping_add(1);
        &raw const (*plane).image
    }
}

// ---------------------------------------------------------------------------
// Asset byte reading and coverage scanning
// ---------------------------------------------------------------------------

// An image asset's stored bytes, allocated via c_alloc: an image the importer
// packed as WebP ("D64W") decodes back to exactly them. NULL when the asset is
// missing or damaged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_read_image_bytes(
    c: *mut wc_t,
    asset: *const c_char,
    length: *mut u32,
) -> *mut u8 {
    unsafe {
        if !length.is_null() {
            *length = 0;
        }
        let Some(read_fn) = (*c).host.read else {
            return core::ptr::null_mut();
        };
        let n = if !asset.is_null() && *asset != 0 {
            read_fn((*c).host.ctx, asset, core::ptr::null_mut(), 0)
        } else {
            0
        };
        let data = if n != 0 {
            c_malloc(n as usize)
        } else {
            core::ptr::null_mut()
        };
        if data.is_null() || read_fn((*c).host.ctx, asset, data, n) != n {
            c_free(data);
            return core::ptr::null_mut();
        }
        if dg_webp_packed(data, n) {
            let fdi = dg_webp_fdi(data, n, length);
            c_free(data);
            return fdi;
        }
        if !length.is_null() {
            *length = n;
        }
        data
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_image_coverage(image: *mut wc_image_t) {
    unsafe {
        (*image).coverage_scanned = true;
        (*image).binary_coverage = true;
        let width = (*image).width;
        let height = (*image).height;
        (*image).cover_l = width;
        (*image).cover_t = height;
        (*image).cover_r = 0;
        (*image).cover_b = 0;
        let stride = if (*image).stride != 0 {
            (*image).stride as usize
        } else {
            width as usize
        };
        let pixels = (*image).pixels;
        for y in 0..height {
            let row = pixels.add((y as usize) * stride);
            for x in 0..width {
                let alpha = *row.add(x as usize) >> 24;
                if alpha != 0 && alpha != 255 {
                    (*image).binary_coverage = false;
                }
                if alpha != 0 {
                    if x < (*image).cover_l {
                        (*image).cover_l = x;
                    }
                    if x >= (*image).cover_r {
                        (*image).cover_r = x + 1;
                    }
                    if y < (*image).cover_t {
                        (*image).cover_t = y;
                    }
                    (*image).cover_b = y + 1;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Direct WebP-to-RGBA decoding and LRU image loading (wc_image)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe fn wc_decode_webp_direct(
    d85: bool,
    d7: bool,
    modern: bool,
    raw: *const u8,
    raw_length: u32,
    header: *const u8,
    stored_length: u32,
    width: u32,
    height: u32,
    mut ink: u32,
    out: *mut u32,
    follow_alpha: &mut bool,
) -> bool {
    if stored_length < 32
        || width == 0
        || height == 0
        || width > u32::from(u16::MAX)
        || height > u32::from(u16::MAX)
    {
        return false;
    }
    let hdr: &[u8; 32] = unsafe { &*(header as *const [u8; 32]) };
    let rgba32 = &hdr[..4] == b"FDI2";
    let planes = &hdr[..4] == b"FDIA";
    let plain = &hdr[..4] == b"FDI1";
    let mut alpha_offset: u32 = 0;
    let plane_pixels = bitmap_plane_pixels(width, height);
    let valid = if planes {
        dg_fdia_valid(hdr, stored_length, width, height, &mut alpha_offset)
    } else {
        (plain || rgba32)
            && 32u64 + plane_pixels * (if rgba32 { 4 } else { 2 }) == u64::from(stored_length)
            && dg_fdi_be32(&hdr[4..8]) == stored_length
            && dg_fdi_be16(&hdr[8..10]) == width
            && dg_fdi_be16(&hdr[10..12]) == height
    };
    if !valid {
        return false;
    }
    if !unsafe { dg_webp_decode_rgba(raw, raw_length, out as *mut u8, width, height) } {
        return false;
    }
    let mut follow = dg_fdi_follow_alpha(hdr);
    let rich = dg_fdi_rich_text(hdr);
    if !modern {
        follow = false;
    }
    if rich {
        follow = ink == 36;
    }
    *follow_alpha = follow;
    if d7 && !rich && ink == 32 && hdr[19] > 1 {
        ink = 8;
    }
    let count = (width as usize) * (height as usize);
    let out_slice = unsafe { core::slice::from_raw_parts_mut(out, count) };
    if rgba32 && !rich {
        let whole = dg_ink_whole_rect_v(d85, ink) && !follow;
        #[cfg(target_endian = "little")]
        {
            if ink != 36 && !whole {
                return true;
            }
            if ink != 36 && whole {
                for px in out_slice.iter_mut() {
                    *px |= 0xff00_0000;
                }
                return true;
            }
        }
        for px in out_slice.iter_mut() {
            let p = px.to_ne_bytes();
            let raw32 = (u32::from(p[0]) << 24)
                | (u32::from(p[1]) << 16)
                | (u32::from(p[2]) << 8)
                | u32::from(p[3]);
            *px = from8888(dg_bitmap_ink32_v(d85, raw32, ink, follow));
        }
        return true;
    }
    if !rich {
        if planes {
            for px in out_slice.iter_mut() {
                let p = px.to_ne_bytes();
                let word: u16 = ((u16::from(p[0] >> 3)) << 11)
                    | ((u16::from(p[1] >> 3)) << 6)
                    | ((u16::from(p[2] >> 3)) << 1)
                    | u16::from(p[3] > 0);
                let alpha = dg_bitmap_alpha16(word, p[3], ink);
                *px = (from5551(word) & 0x00ff_ffff) | (u32::from(alpha) << 24);
            }
        } else {
            for px in out_slice.iter_mut() {
                let p = px.to_ne_bytes();
                let word: u16 = ((u16::from(p[0] >> 3)) << 11)
                    | ((u16::from(p[1] >> 3)) << 6)
                    | ((u16::from(p[2] >> 3)) << 1)
                    | u16::from(p[3] > 0);
                *px = from5551(dg_bitmap_ink16_v(d85, word, ink, follow));
            }
        }
        return true;
    }
    for px in out_slice.iter_mut() {
        let p = px.to_ne_bytes();
        let pixel = if rgba32 {
            let raw32 = (u32::from(p[0]) << 24)
                | (u32::from(p[1]) << 16)
                | (u32::from(p[2]) << 8)
                | u32::from(p[3]);
            from8888(raw32)
        } else if planes {
            let word: u16 = ((u16::from(p[0] >> 3)) << 11)
                | ((u16::from(p[1] >> 3)) << 6)
                | ((u16::from(p[2] >> 3)) << 1)
                | u16::from(p[3] > 0);
            (from5551(word) & 0x00ff_ffff) | (u32::from(p[3]) << 24)
        } else {
            let word: u16 = ((u16::from(p[0] >> 3)) << 11)
                | ((u16::from(p[1] >> 3)) << 6)
                | ((u16::from(p[2] >> 3)) << 1)
                | u16::from(p[3] > 0);
            from5551(word)
        };
        let packed = ((pixel & 255) << 24)
            | ((pixel & 0xff00) << 8)
            | (((pixel >> 16) & 255) << 8)
            | (pixel >> 24);
        *px = from8888(dg_rich_pixel32(packed, hdr, ink));
    }
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_image(
    c: *mut wc_t,
    values: *mut lv_runtime_t,
    asset: *const c_char,
    mut width: c_uint,
    mut height: c_uint,
    ink: c_uint,
) -> *const wc_image_t {
    unsafe {
        let name_cap = core::mem::size_of_val(&(*c).images[0].name);
        if asset.is_null() || *asset == 0 {
            if !values.is_null() {
                lv_fail(values, c"missing native image file".as_ptr());
            }
            return core::ptr::null();
        }
        let asset_bytes = cstr_bytes(asset);
        if asset_bytes.len() >= name_cap {
            if !values.is_null() {
                lv_fail(values, c"missing native image file".as_ptr());
            }
            return core::ptr::null();
        }
        let hit = image_hash_find(c, asset, ink);
        if !hit.is_null() {
            (*hit).last = (*c).serial;
            return hit;
        }
        let mut free_slot: Option<usize> = None;
        for i in 0..(WC_IMAGE_SLOTS as usize) {
            if (*c).images[i].pixels.is_null() {
                free_slot = Some(i);
                break;
            }
        }
        // Prefer a zero-copy view into mmap'd assets when the host provides one.
        let mut raw: *const u8 = core::ptr::null();
        let mut owned: *mut u8 = core::ptr::null_mut();
        let mut raw_length: u32 = 0;
        if let Some(view_fn) = (*c).host.view {
            raw = view_fn((*c).host.ctx, asset, &mut raw_length);
        }
        if raw.is_null() {
            let n = if let Some(read_fn) = (*c).host.read {
                read_fn((*c).host.ctx, asset, core::ptr::null_mut(), 0)
            } else {
                0
            };
            owned = if n != 0 {
                c_malloc(n as usize)
            } else {
                core::ptr::null_mut()
            };
            let read_ok = !owned.is_null()
                && (*c)
                    .host
                    .read
                    .is_some_and(|read_fn| read_fn((*c).host.ctx, asset, owned, n) == n);
            if !read_ok {
                c_free(owned);
                if !values.is_null() {
                    lv_fail(values, c"missing native image file".as_ptr());
                }
                return core::ptr::null();
            }
            raw = owned;
            raw_length = n;
        }
        let mut webp = false;
        let mut header: *const u8 = raw;
        let mut header_length: u32 = raw_length;
        if dg_webp_packed(raw, raw_length) {
            let mut hw: u32 = 0;
            let mut hh: u32 = 0;
            header = dg_webp_header(raw, raw_length, &mut header_length, &mut hw, &mut hh);
            if header.is_null() {
                c_free(owned);
                if !values.is_null() {
                    lv_fail(values, c"missing native image file".as_ptr());
                }
                return core::ptr::null();
            }
            webp = true;
            if width == 0 && height == 0 {
                width = hw;
                height = hh;
            }
        } else if width == 0 && height == 0 {
            if raw_length < 32 {
                c_free(owned);
                if !values.is_null() {
                    lv_fail(values, c"missing native image file".as_ptr());
                }
                return core::ptr::null();
            }
            let raw_hdr = core::slice::from_raw_parts(raw, 12);
            width = dg_fdi_be16(&raw_hdr[8..10]);
            height = dg_fdi_be16(&raw_hdr[10..12]);
        }
        let bytes = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        while ((*c).image_bytes.saturating_add(bytes) > (*c).image_budget || free_slot.is_none())
            && evict_oldest(c)
        {
            if free_slot.is_none() {
                for i in 0..(WC_IMAGE_SLOTS as usize) {
                    if (*c).images[i].pixels.is_null() {
                        free_slot = Some(i);
                        break;
                    }
                }
            }
        }
        let Some(slot_idx) = free_slot else {
            c_free(owned);
            if !values.is_null() {
                lv_fail(values, c"image cache handles exhausted".as_ptr());
            }
            return core::ptr::null();
        };
        let pixels = c_malloc(if bytes != 0 { bytes } else { 4 }) as *mut u32;
        let mut follow = false;
        let d85 = !values.is_null() && dg_p_d85(&(*values).profile);
        let d7 = !values.is_null() && dg_p_d7(&(*values).profile);
        let modern = values.is_null() || dg_p_modern(&(*values).profile);
        let ok = if !pixels.is_null() {
            if webp {
                wc_decode_webp_direct(
                    d85,
                    d7,
                    modern,
                    raw,
                    raw_length,
                    header,
                    header_length,
                    width,
                    height,
                    ink,
                    pixels,
                    &mut follow,
                )
            } else {
                wc_decode_v(
                    d85,
                    d7,
                    modern,
                    raw,
                    raw_length,
                    width,
                    height,
                    ink,
                    pixels,
                    &mut follow,
                )
            }
        } else {
            false
        };
        let mut reg_x: c_int = 0;
        let mut reg_y: c_int = 0;
        let mut depth: u32 = 0;
        let mut rgb555 = false;
        let mut rich_text = false;
        let mut palette_brush = false;
        let mut cover_l: u32 = 0;
        let mut cover_t: u32 = 0;
        let mut cover_r: u32 = 0;
        let mut cover_b: u32 = 0;
        let mut planned = false;
        let mut guaranteed_opaque = false;
        if ok {
            let hdr = core::slice::from_raw_parts(header, 32);
            reg_x = (dg_fdi_be16(&hdr[12..14]) as u16 as i16) as c_int;
            reg_y = (dg_fdi_be16(&hdr[14..16]) as u16 as i16) as c_int;
            depth = dg_fdi_depth(hdr);
            rgb555 = &hdr[..4] != b"FDI2";
            rich_text = dg_fdi_rich_text(hdr);
            palette_brush = dg_fdi_palette_brush(hdr);
            let is_planes = &hdr[..4] == b"FDIA";
            guaranteed_opaque = !is_planes
                && !rich_text
                && width > 0
                && height > 0
                && (palette_brush || (dg_ink_whole_rect_v(d85, ink) && !follow));
            planned = dg_image_coverage_hint_v(
                d85,
                hdr,
                header_length,
                ink,
                follow,
                &mut cover_l,
                &mut cover_t,
                &mut cover_r,
                &mut cover_b,
            );
        }
        c_free(owned);
        if !ok {
            let had_pixels = !pixels.is_null();
            c_free(pixels as *mut u8);
            if !values.is_null() {
                if had_pixels {
                    let mut msg = ByteBuf::<160>::new();
                    msg.push_bytes(b"invalid native image: ");
                    msg.push_bytes(&asset_bytes[..asset_bytes.len().min(40)]);
                    msg.push_bytes(b" expected=");
                    msg.push_u32(width);
                    msg.push_bytes(b"x");
                    msg.push_u32(height);
                    msg.push_bytes(b" bytes=");
                    msg.push_u32(header_length);
                    lv_fail(values, msg.as_c_ptr());
                } else {
                    lv_fail(values, c"native image allocation".as_ptr());
                }
            }
            return core::ptr::null();
        }
        let image: *mut wc_image_t = &raw mut (*c).images[slot_idx];
        core::ptr::copy_nonoverlapping(
            asset as *const u8,
            (*image).name.as_mut_ptr() as *mut u8,
            asset_bytes.len() + 1,
        );
        (*image).ink = ink;
        (*image).width = width;
        (*image).height = height;
        (*image).depth = depth;
        (*image).rgb555 = rgb555;
        (*image).rich_text = rich_text;
        (*image).palette_brush = palette_brush;
        (*image).follow_alpha = follow;
        (*image).pixels = pixels;
        (*image).bytes = bytes;
        (*image).gpu_id = wc_alloc_gpu_id(c);
        (*image).last = (*c).serial;
        (*image).reg_x = reg_x;
        (*image).reg_y = reg_y;
        if planned {
            (*image).cover_l = cover_l;
            (*image).cover_t = cover_t;
            (*image).cover_r = cover_r;
            (*image).cover_b = cover_b;
        } else if guaranteed_opaque {
            (*image).coverage_scanned = true;
            (*image).binary_coverage = true;
            (*image).cover_l = 0;
            (*image).cover_t = 0;
            (*image).cover_r = width;
            (*image).cover_b = height;
        } else {
            wc_image_coverage(image);
        }
        image_hash_insert(c, slot_idx as u32);
        (*c).image_bytes += bytes;
        (*c).loads = (*c).loads.wrapping_add(1);
        image
    }
}

// ---------------------------------------------------------------------------
// Hit testing and Mask9 composition
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_hit(
    c: *mut wc_t,
    values: *mut lv_runtime_t,
    m: *const dg_member_t,
    ink: c_uint,
    x: c_int,
    y: c_int,
) -> bool {
    unsafe {
        // Director only uses the bitmap matte for matte ink. Background-transparent
        // sprites still receive input throughout their rectangular bounds.
        if ink != 8 {
            return true;
        }
        if x < 0 || y < 0 || x >= c_int::from((*m).width) || y >= c_int::from((*m).height) {
            return false;
        }
        let image = wc_image(
            c,
            values,
            (*m).asset,
            u32::from((*m).width),
            u32::from((*m).height),
            ink,
        );
        if image.is_null() {
            return false;
        }
        let idx = (y as usize) * ((*image).width as usize) + (x as usize);
        (*(*image).pixels.add(idx) >> 24) != 0
    }
}

// Director's mask ink: the cast member after the sprite's is its mask, and
// light mask pixels make the image transparent; a neighbour that is no mask
// leaves the image as it is (ink.h dg_mask_pair_v).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_mask_pair(
    d: *const dg_runtime_t,
    member: *const dg_member_t,
    mask: *const dg_member_t,
) -> bool {
    unsafe {
        dg_mask_pair_v(
            dg_p_d85(&(*d).profile),
            (*member).name,
            (*mask).name,
            i32::from((*mask).width) - i32::from((*member).width),
            i32::from((*mask).height) - i32::from((*member).height),
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_apply_mask(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    member: *const dg_member_t,
    mask: *const dg_member_t,
    image: *mut wc_image_t,
) {
    unsafe {
        let mut width = u32::from((*mask).width);
        let mut height = u32::from((*mask).height);
        let mutable = dg_member_image(d, (*mask).id);
        let mut mask_info: dg_member_t;
        let mask_ref: *const dg_member_t;
        let mask_pixels: *const u32;
        if !mutable.is_null() {
            mask_info = *mask;
            width = (*mutable).width;
            height = (*mutable).height;
            mask_info.width = width as u16;
            mask_info.height = height as u16;
            mask_info.reg_x = (*mutable).reg_x as i16;
            mask_info.reg_y = (*mutable).reg_y as i16;
            mask_ref = &mask_info;
            mask_pixels = (*mutable).pixels;
        } else {
            let mask_image = wc_image(c, (*d).values, (*mask).asset, width, height, 8);
            if mask_image.is_null() {
                return;
            }
            mask_ref = mask;
            mask_pixels = (*mask_image).pixels;
        }
        // Director 8.5 masks are trimmed to their own bounds and placed by
        // registration point; the trimmed-away white is transparent.
        let d85 = dg_p_d85(&(*d).profile);
        let offset_x: i32 = if d85 {
            i32::from((*member).reg_x) - i32::from((*mask_ref).reg_x)
        } else {
            0
        };
        let offset_y: i32 = if d85 {
            i32::from((*member).reg_y) - i32::from((*mask_ref).reg_y)
        } else {
            0
        };
        let trimmed = d85
            && ((*mask_ref).width != (*member).width
                || (*mask_ref).height != (*member).height
                || offset_x != 0
                || offset_y != 0);
        // Authored masks can differ by a pixel from their image; sampling clamps
        // over the overlap, like the original.
        let img_w = (*image).width;
        let img_h = (*image).height;
        let full_width = if (*image).source_width != 0 {
            (*image).source_width
        } else {
            img_w
        };
        let full_height = if (*image).source_height != 0 {
            (*image).source_height
        } else {
            img_h
        };
        let src_x = if (*image).source_width != 0 {
            i64::from((*image).source_x)
        } else {
            0
        };
        let src_y = if (*image).source_height != 0 {
            i64::from((*image).source_y)
        } else {
            0
        };
        let member_w = i64::from((*member).width);
        let member_h = i64::from((*member).height);
        let mask_w = i64::from((*mask_ref).width);
        let mask_h = i64::from((*mask_ref).height);
        let follow = (*image).follow_alpha;

        // Precompute horizontal mask coordinate mapping once outside the y loop
        // (avoids W*H 64-bit integer divisions on 32-bit ARM).
        let mut mx_stack = [0u32; 1024];
        let mx_map: *mut u32 = if img_w <= 1024 {
            mx_stack.as_mut_ptr()
        } else {
            c_malloc((img_w as usize) * core::mem::size_of::<u32>()) as *mut u32
        };
        if !mx_map.is_null() {
            for x in 0..img_w {
                let px = i64::from(x) + src_x;
                let mx = if trimmed {
                    let ax = px * member_w / i64::from(full_width) - i64::from(offset_x);
                    if ax < 0 || ax >= mask_w {
                        u32::MAX
                    } else {
                        (ax * i64::from(width) / mask_w) as u32
                    }
                } else if px >= 0 && px < i64::from(width) {
                    px as u32
                } else {
                    width.wrapping_sub(1)
                };
                *mx_map.add(x as usize) = mx;
            }
        }
        for y in 0..img_h {
            let py = i64::from(y) + src_y;
            let mut my = if py >= 0 && py < i64::from(height) {
                py as u32
            } else {
                height.wrapping_sub(1)
            };
            // Preserve both original integer sampling stages: full-plane pixel to
            // authored member coordinate, then authored mask coordinate to texel.
            // Combining the divisions changes phase for nonintegral prescaling.
            let ay = py * member_h / i64::from(full_height) - i64::from(offset_y);
            let dst_row = (*image).pixels.add((y as usize) * (img_w as usize));
            if trimmed && (ay < 0 || ay >= mask_h) {
                for x in 0..img_w {
                    let p = dst_row.add(x as usize);
                    *p &= 0x00ff_ffff;
                }
                continue;
            }
            if trimmed {
                my = (ay * i64::from(height) / mask_h) as u32;
            }
            let mask_row = mask_pixels.add((my as usize) * (width as usize));
            if !mx_map.is_null() {
                for x in 0..img_w {
                    let mx = *mx_map.add(x as usize);
                    let dst_ptr = dst_row.add(x as usize);
                    if mx == u32::MAX {
                        *dst_ptr &= 0x00ff_ffff;
                        continue;
                    }
                    let mask_pixel = *mask_row.add(mx as usize);
                    let dst = *dst_ptr;
                    let alpha = dg_mask_alpha_v(d85, mask_pixel, dst >> 24, follow);
                    *dst_ptr = (dst & 0x00ff_ffff) | (alpha << 24);
                }
            } else {
                for x in 0..img_w {
                    let px = i64::from(x) + src_x;
                    let mut mx = if px >= 0 && px < i64::from(width) {
                        px as u32
                    } else {
                        width.wrapping_sub(1)
                    };
                    let dst_ptr = dst_row.add(x as usize);
                    if trimmed {
                        let ax = px * member_w / i64::from(full_width) - i64::from(offset_x);
                        if ax < 0 || ax >= mask_w {
                            *dst_ptr &= 0x00ff_ffff;
                            continue;
                        }
                        mx = (ax * i64::from(width) / mask_w) as u32;
                    }
                    let mask_pixel = *mask_row.add(mx as usize);
                    let dst = *dst_ptr;
                    let alpha = dg_mask_alpha_v(d85, mask_pixel, dst >> 24, follow);
                    *dst_ptr = (dst & 0x00ff_ffff) | (alpha << 24);
                }
            }
        }
        if !mx_map.is_null() && mx_map != mx_stack.as_mut_ptr() {
            c_free(mx_map as *mut u8);
        }
        wc_image_coverage(image);
    }
}

#[repr(C)]
struct WcMaskKey {
    source: [c_char; 40],
    mask: [c_char; 40],
    width: c_uint,
    height: c_uint,
    source_width: c_uint,
    source_height: c_uint,
    source_x: c_int,
    source_y: c_int,
    member_width: u16,
    member_height: u16,
    mask_width: u16,
    mask_height: u16,
    member_x: i16,
    member_y: i16,
    mask_x: i16,
    mask_y: i16,
    follow_alpha: bool,
    _pad: [u8; 3],
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_masked_image(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    member: *const dg_member_t,
    mask: *const dg_member_t,
    source: *const wc_image_t,
    temporary: *mut wc_image_t,
) -> *const wc_image_t {
    unsafe {
        let mut key: WcMaskKey = core::mem::zeroed();
        let mask_asset_bytes = if !(*mask).asset.is_null() {
            cstr_bytes((*mask).asset)
        } else {
            &[]
        };
        let cacheable = (*source).name[0] != 0
            && !(*source).palette_brush
            && !(*mask).asset.is_null()
            && mask_asset_bytes.len() < key.mask.len()
            && dg_member_image(d, (*mask).id).is_null();
        if cacheable {
            key.source = (*source).name;
            core::ptr::copy_nonoverlapping(
                (*mask).asset as *const u8,
                key.mask.as_mut_ptr() as *mut u8,
                mask_asset_bytes.len() + 1,
            );
            key.width = (*source).width;
            key.height = (*source).height;
            key.source_width = (*source).source_width;
            key.source_height = (*source).source_height;
            key.source_x = (*source).source_x;
            key.source_y = (*source).source_y;
            key.member_width = (*member).width;
            key.member_height = (*member).height;
            key.mask_width = (*mask).width;
            key.mask_height = (*mask).height;
            key.member_x = (*member).reg_x;
            key.member_y = (*member).reg_y;
            key.mask_x = (*mask).reg_x;
            key.mask_y = (*mask).reg_y;
            key.follow_alpha = (*source).follow_alpha;
            let cached = wc_plane_find(
                c,
                1,
                (&raw const key).cast::<c_void>(),
                core::mem::size_of::<WcMaskKey>(),
            );
            if !cached.is_null() {
                return cached;
            }
        }
        *temporary = *source;
        (*temporary).gpu_id = 0;
        let copy_bytes = ((*source).width as usize)
            .saturating_mul((*source).height as usize)
            .saturating_mul(core::mem::size_of::<u32>());
        (*temporary).pixels = c_malloc(copy_bytes) as *mut u32;
        if (*temporary).pixels.is_null() {
            if !(*d).values.is_null() {
                lv_fail((*d).values, c"mask image allocation".as_ptr());
            }
            return core::ptr::null();
        }
        if copy_bytes > 0 {
            core::ptr::copy_nonoverlapping(
                (*source).pixels as *const u8,
                (*temporary).pixels as *mut u8,
                copy_bytes,
            );
        }
        wc_apply_mask(c, d, member, mask, temporary);
        if !(*d).values.is_null() && (*(*d).values).failed {
            return temporary;
        }
        if cacheable {
            let cached = wc_plane_keep(
                c,
                1,
                (&raw const key).cast::<c_void>(),
                core::mem::size_of::<WcMaskKey>(),
                0,
                temporary,
            );
            if !cached.is_null() {
                (*temporary).pixels = core::ptr::null_mut();
                return cached;
            }
        }
        temporary
    }
}

// ---------------------------------------------------------------------------
// Film-loop leaf qualification and member residency
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_film_leaf_safe(
    context: *mut c_void,
    d: *mut dg_runtime_t,
    sprite: *const dg_sprite_t,
    mut member: *const dg_member_t,
    layer: *const dg_film_layer_t,
) -> bool {
    unsafe {
        let c = context as *mut wc_t;
        let mut direct: dg_member_t = core::mem::zeroed();
        if !(*layer).asset.is_null() && *(*layer).asset != 0 {
            direct.type_ = 1;
            direct.asset = (*layer).asset;
            direct.width = (*layer).value.width as u16;
            direct.height = (*layer).value.height as u16;
            member = &direct;
        }
        if member.is_null() {
            return (*sprite).value.type_ < 16;
        }
        if (*member).source_xtra != 0
            || (*member).flash_field_count != 0
            || (*member).flash_clip_count != 0
            || !dg_member_image(d, (*member).id).is_null()
        {
            return false;
        }
        if matches!((*member).type_, 4 | 6 | 11 | 14)
            || (matches!((*member).type_, 1 | 2 | 5 | 12)
                && ((*member).width == 0 || (*member).height == 0))
        {
            return true;
        }
        let mut ink = u32::from((*sprite).value.ink);
        let mut asset = (*member).asset;
        let width: u32;
        let height: u32;
        if (*member).type_ == 8 {
            asset = dg_shape_texture(d, member, dg_member_pattern(d, member));
            if asset.is_null() || *asset == 0 {
                return true;
            }
            width = 0;
            height = 0;
            ink = 0;
        } else if matches!((*member).type_, 1 | 5 | 12) {
            width = u32::from((*member).width);
            height = u32::from((*member).height);
            if ink == 36 && (*member).type_ != 12 {
                ink = 0;
            }
        } else if (*member).type_ == 2 {
            asset = dg_film_asset(member, sprite);
            width = 0;
            height = 0;
        } else {
            return false;
        }
        // Mask starts from the same matte-decoded bitmap as the actual draw path.
        if ink == 9 {
            ink = 8;
        }
        let mut source = wc_image(c, (*d).values, asset, width, height, ink);
        if source.is_null() {
            return false;
        }
        let mut temporary: wc_image_t = core::mem::zeroed();
        if (*sprite).value.ink == 9 {
            let mask = dg_member(d, (*member).id.wrapping_add(1));
            if !mask.is_null() && (*mask).type_ == 1 && wc_mask_pair(d, member, mask) {
                if !dg_member_image(d, (*mask).id).is_null() {
                    return false;
                }
                source = wc_masked_image(c, d, member, mask, source, &mut temporary);
                if source.is_null() {
                    return false;
                }
            }
        }
        // These records are owned mutable cache entries, even when returned through
        // a const view. Coverage hints avoid the initial scan; qualify binary alpha
        // once if a native-film composition needs this stronger property.
        if !(*source).coverage_scanned {
            wc_image_coverage(source as *mut wc_image_t);
        }
        let safe = (*source).binary_coverage;
        c_free(temporary.pixels as *mut u8);
        safe
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_member_resident(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    member: u32,
    load: bool,
) -> bool {
    unsafe {
        let m = dg_member(d, member);
        if m.is_null()
            || !matches!((*m).type_, 1 | 5 | 12)
            || (*m).asset.is_null()
            || *(*m).asset == 0
        {
            return false;
        }
        for i in 0..(WC_IMAGE_SLOTS as usize) {
            if !(*c).images[i].pixels.is_null()
                && cstr_eq_ptr((*c).images[i].name.as_ptr(), (*m).asset)
            {
                return true;
            }
        }
        if !load {
            return false;
        }
        let available = (*c)
            .host
            .read
            .is_some_and(|read_fn| read_fn((*c).host.ctx, (*m).asset, core::ptr::null_mut(), 0) != 0);
        if !available {
            let mut msg = ByteBuf::<160>::new();
            msg.push_bytes(b"preload image asset unavailable: ");
            msg.push_bytes(cstr_bytes((*m).asset));
            if !(*d).values.is_null() {
                lv_fail((*d).values, msg.as_c_ptr());
            }
            return false;
        }
        !wc_image(
            c,
            (*d).values,
            (*m).asset,
            u32::from((*m).width),
            u32::from((*m).height),
            8,
        )
        .is_null()
    }
}
