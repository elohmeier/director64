//! Owned Imaging Lingo surfaces, vector-shape rasterization, ink arithmetic,
//! system palettes, and mutable bitmap cast archives.
//!
//! Replaces `runtime/director/imaging.c` and exposes `pub(crate)` helpers
//! ported from `runtime/director/ink.h` and `runtime/director/palette.h`.

use core::ffi::{c_char, c_int, c_uint};

use crate::c_abi::{
    LN_ADDVERTEX, LN_BITDEPTH, LN_CENTERREGPOINT, LN_COPYPIXELS, LN_COPYTOCLIPBOARD,
    LN_CROP, LN_DEPTH, LN_DRAW, LN_DUPLICATE, LN_EXTRACTALPHA, LN_FILL, LN_FILLCOLOR, LN_FLOODFILL,
    LN_GETPIXEL, LN_HEIGHT, LN_IMAGE, LN_PALETTEREF, LN_PASTECLIPBOARDINTO, LN_PICTURE, LN_RECT,
    LN_REGPOINT,
    LN_SETALPHA, LN_SETPIXEL, LN_STROKECOLOR, LN_TRIMWHITESPACE, LN_USEALPHA, LN_VERTEXLIST,
    LN_WIDTH, LV_COLOR, LV_IMAGE, LV_LIST, LV_MEMBER, LV_NUMBER, LV_PROPLIST, LV_SYMBOL, LV_VOID,
    dg_cast_t, dg_image_entry_t, dg_imaging_t, dg_loaded, dg_member, dg_member_t, dg_pixel_image_t,
    dg_quad_uv, dg_runtime_t, dg_sprite_changed, lv_at, lv_count, lv_cstr, lv_fail, lv_get,
    lv_integer, lv_list, lv_num, lv_number, lv_point, lv_rect, lv_set, lv_symbol,
    lv_t, lv_truth,
};
use crate::c_alloc::{c_calloc, c_free, c_malloc};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, dg_id, dg_id_cast, dg_id_file, lv_id, lv_indexed_color, lv_make, lv_name_id, lv_type,
    write_c_buf,
};

// ---------------------------------------------------------------------------
// Palette helpers (from runtime/director/palette.h & director.h)
// ---------------------------------------------------------------------------

/// Director's built-in 256-color Mac and Windows system palettes.
#[allow(dead_code)]
pub(crate) fn dg_system_palette(out: &mut [u32; 256], windows: bool) {
    let mut n = 0usize;
    const STEPS: [u32; 6] = [255, 204, 153, 102, 51, 0];
    if !windows {
        for r in 0..6 {
            for g in 0..6 {
                for b in 0..6 {
                    if r != 5 || g != 5 || b != 5 {
                        out[n] = (STEPS[r] << 16) | (STEPS[g] << 8) | STEPS[b];
                        n += 1;
                    }
                }
            }
        }
        const SHADES: [u32; 10] = [238, 221, 187, 170, 136, 119, 85, 68, 34, 17];
        for c in 0..4 {
            for &shade in &SHADES {
                out[n] = (if c == 0 || c == 3 { shade << 16 } else { 0 })
                    | (if c == 1 || c == 3 { shade << 8 } else { 0 })
                    | (if c == 2 || c == 3 { shade } else { 0 });
                n += 1;
            }
        }
        out[n] = 0;
        return;
    }
    const PREFIX: [u32; 20] = [
        0xffffff, 0x00ffff, 0xff00ff, 0x0000ff, 0xffff00, 0x00ff00, 0xff0000, 0x808080, 0xa0a0a4,
        0xfffbf0, 0x333333, 0x996600, 0x336633, 0x003399, 0xcc00ff, 0x880000, 0xffcc66, 0xff99cc,
        0xdddddd, 0xff9900,
    ];
    for &p in &PREFIX {
        out[n] = p;
        n += 1;
    }
    for g in 2..4 {
        for b in 0..6 {
            out[n] = 0xff0000 | (STEPS[g + 1] << 8) | STEPS[b];
            n += 1;
        }
    }
    for b in 1..5 {
        out[n] = 0xff0000 | STEPS[b];
        n += 1;
    }
    for r in 1..5 {
        for g in 0..6 {
            for b in 0..6 {
                out[n] = (STEPS[r] << 16) | (STEPS[g] << 8) | STEPS[b];
                n += 1;
            }
        }
    }
    for b in 1..5 {
        out[n] = 0x00ff00 | STEPS[b];
        n += 1;
    }
    for g in 1..5 {
        for b in 0..6 {
            out[n] = (STEPS[g] << 8) | STEPS[b];
            n += 1;
        }
    }
    for b in 1..5 {
        out[n] = STEPS[b];
        n += 1;
    }
    const SHADES: [u32; 9] = [238, 221, 170, 136, 119, 85, 68, 34, 17];
    for shift in [16u32, 8, 0] {
        for &shade in &SHADES {
            out[n] = shade << shift;
            n += 1;
        }
    }
    const SUFFIX: [u32; 17] = [
        0x222230, 0xff9999, 0xffccff, 0x99d4ff, 0x99d499, 0xffff99, 0xf0f0f0, 0xa6caf0, 0xc0dcc0,
        0xc0c0c0, 0x008080, 0x800080, 0x000080, 0x808000, 0x008000, 0x800000, 0,
    ];
    for &s in &SUFFIX {
        out[n] = s;
        n += 1;
    }
    out[66] = 0xd408ff;
    out[95] = 0xa16600;
    out[166] = 0x336e33;
    out[172] = 0x33333b;
    out[204] = 0x0033a1;
    out[215] = 0x900000;
}

/// Active stage palette pointer (walks up `linked_parent`), mirroring `director.h`.
#[inline]
pub(crate) unsafe fn dg_stage_palette(mut d: *const dg_runtime_t) -> *const u32 {
    unsafe {
        while !(*d).linked_parent.is_null() {
            d = (*d).linked_parent;
        }
        if (*d).palette_active {
            (*d).active_palette.as_ptr()
        } else if !(*d).movie.is_null() {
            (*(*d).movie).palette
        } else {
            core::ptr::null()
        }
    }
}

// ---------------------------------------------------------------------------
// Ink & blending helpers (from runtime/director/ink.h)
// ---------------------------------------------------------------------------

/// Exact unsigned integer division by 255 for `x` in `0..=65534`.
#[inline(always)]
pub(crate) const fn dg_div255(x: u32) -> u32 {
    (x + 1 + (x >> 8)) >> 8
}

/// Fast exact alpha blend over an opaque destination (`destination >> 24 == 255`).
#[inline(always)]
pub(crate) const fn dg_rgba_blend_opaque(destination: u32, source: u32, alpha: u32) -> u32 {
    let inv = 255u32 - alpha;
    let mut rb = (source & 0xff00ff) * alpha + (destination & 0xff00ff) * inv + 0x007f_007f;
    rb = ((rb + 0x0001_0001 + ((rb >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff;
    let mut g = ((source >> 8) & 0xff) * alpha + ((destination >> 8) & 0xff) * inv + 127;
    g = (g + 1 + (g >> 8)) & 0xff00;
    0xff00_0000 | rb | g
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_ink_whole_rect_v(d85: bool, ink: u32) -> bool {
    if d85 {
        ink == 0
    } else {
        matches!(ink, 0 | 1 | 2 | 3 | 5 | 32 | 35)
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_blended_copy_matte_v(d85: bool, opacity: u32) -> bool {
    !d85 && opacity < 100
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_bitmap_alpha16(color: u16, alpha: u8, ink: u32) -> u8 {
    if ink == 36 && (color & 65534) == 65534 {
        0
    } else {
        alpha
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_bitmap_ink32_v(
    d85: bool,
    pixel: u32,
    ink: u32,
    follow_alpha: bool,
) -> u32 {
    if ink == 36 && (pixel >> 8) == 0xffffff {
        return pixel & 0xffff_ff00;
    }
    if dg_ink_whole_rect_v(d85, ink) && !follow_alpha {
        return pixel | 255;
    }
    pixel
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_bitmap_ink16_v(
    d85: bool,
    pixel: u16,
    ink: u32,
    follow_alpha: bool,
) -> u16 {
    if ink == 36 && (pixel & 65534) == 65534 {
        return pixel & 65534;
    }
    if dg_ink_whole_rect_v(d85, ink) && !follow_alpha {
        return pixel | 1;
    }
    pixel
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_ink_arithmetic(ink: u32) -> bool {
    (ink >= 1 && ink <= 7) || (ink >= 33 && ink <= 41 && ink != 36)
}

#[inline]
pub(crate) const fn dg_ink_channel(s: u32, d: u32, ink: u32) -> u32 {
    match ink {
        1 => s & d,
        2 => d ^ (255 - s),
        3 => d | (255 - s),
        4 => 255 - s,
        5 => d & (255 - s),
        6 => d ^ s,
        7 => d | s,
        33 => {
            if s + d > 255 {
                255
            } else {
                s + d
            }
        }
        34 => (s + d) & 255,
        35 => {
            if d > s {
                d - s
            } else {
                0
            }
        }
        37 => {
            if s > d {
                s
            } else {
                d
            }
        }
        38 => d.wrapping_sub(s) & 255,
        39 => {
            if s < d {
                s
            } else {
                d
            }
        }
        _ => s,
    }
}

#[inline]
pub const fn dg_ink_tint_channel(source: u32, foreground: u32, background: u32) -> u32 {
    let scale = background + if background == 255 { 1 } else { 0 };
    let value = foreground + ((source * scale) >> 8);
    if value > 255 { 255 } else { value }
}

#[inline]
pub const fn dg_ink_lighten_channel(source: u32, foreground: u32, background: u32) -> u32 {
    let scale = background + if background == 255 { 1 } else { 0 };
    let value = foreground + ((source * scale) >> 8) + 255 - ((255 * scale) >> 8);
    if value > 255 { 255 } else { value }
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_ink_colorize_channel(source: u32, foreground: u32, background: u32) -> u32 {
    (source & background) | ((255 - source) & foreground)
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_sprite_blend_channel(source: u32, destination: u32, opacity: u32) -> u32 {
    if opacity >= 100 {
        return source;
    }
    let weight = (opacity * 255 + 49) / 100;
    (source * weight + destination * (256 - weight)) >> 8
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_sprite_ink_channel_v(
    d85: bool,
    mut source: u32,
    destination: u32,
    ink: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    if opacity < 100 {
        if d85 {
            if ink != 40 && ink != 41 {
                source = dg_ink_colorize_channel(source, foreground, background);
            }
            return dg_sprite_blend_channel(source, destination, opacity);
        }
        return (source * opacity + destination * (100 - opacity)) / 100;
    }
    if ink == 40 {
        return dg_ink_lighten_channel(source, foreground, background);
    }
    if ink == 41 {
        return dg_ink_tint_channel(source, foreground, background);
    }
    if dg_ink_arithmetic(ink) {
        return dg_ink_channel(source, destination, ink);
    }
    if d85 {
        dg_ink_colorize_channel(source, foreground, background)
    } else {
        source
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_shape_ink_visible_v(
    d85: bool,
    foreground_pixel: bool,
    ink: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> bool {
    if opacity == 0 {
        return false;
    }
    if opacity >= 100 {
        if foreground_pixel && (ink == 5 || ink == 6 || ink == 7) {
            return false;
        }
        if !foreground_pixel && (ink == 1 || ink == 2 || ink == 3) {
            return false;
        }
    }
    if ink != 36 {
        return true;
    }
    let mut source = if foreground_pixel {
        foreground
    } else {
        background
    };
    if d85 && opacity < 100 {
        source = (source & background) | ((!source) & foreground);
    }
    (source & 0xffffff) != (background & 0xffffff)
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_shape_ink_channel_v(
    d85: bool,
    rgb555_fg: bool,
    foreground_pixel: bool,
    destination: u32,
    ink: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    let mut source = if foreground_pixel {
        foreground
    } else {
        background
    };
    if opacity < 100 {
        if ink == 40 || ink == 41 {
            source = if foreground_pixel { 0 } else { 255 };
        }
        return dg_sprite_ink_channel_v(
            d85,
            source,
            destination,
            ink,
            opacity,
            foreground,
            background,
        );
    }
    match ink {
        0 | 8 | 9 => {
            if rgb555_fg && foreground_pixel {
                (foreground & 248) | (foreground >> 5)
            } else {
                source
            }
        }
        1 => {
            if foreground_pixel {
                foreground
            } else {
                destination
            }
        }
        2 => {
            if foreground_pixel {
                255 - destination
            } else {
                destination
            }
        }
        3 => {
            if foreground_pixel {
                background
            } else {
                destination
            }
        }
        4 => {
            if foreground_pixel {
                background
            } else {
                foreground
            }
        }
        5 => {
            if foreground_pixel {
                destination
            } else {
                foreground
            }
        }
        6 => {
            if foreground_pixel {
                destination
            } else {
                255 - destination
            }
        }
        7 => {
            if foreground_pixel {
                destination
            } else {
                background
            }
        }
        32 => {
            if d85 {
                dg_ink_colorize_channel(source, foreground, background)
            } else {
                source
            }
        }
        40 => dg_ink_lighten_channel(if foreground_pixel { 0 } else { 255 }, foreground, background),
        41 => dg_ink_tint_channel(if foreground_pixel { 0 } else { 255 }, foreground, background),
        _ => dg_ink_channel(source, destination, ink),
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_shape_tile_channel_v(
    d85: bool,
    source: u32,
    destination: u32,
    ink: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    if opacity < 100 {
        return dg_sprite_ink_channel_v(d85, source, destination, ink, opacity, 0, 255);
    }
    if ink == 40 {
        return dg_ink_lighten_channel(source, foreground, background);
    }
    if ink == 41 {
        return dg_ink_tint_channel(source, foreground, background);
    }
    dg_ink_channel(source, destination, ink)
}

#[allow(dead_code)]
#[inline(always)]
pub(crate) const fn dg_sprite_coverage_channel_v(
    d85: bool,
    source: u32,
    destination: u32,
    coverage: u32,
    ink: u32,
) -> u32 {
    if coverage == 255 {
        return source;
    }
    if d85 && ink == 9 {
        return (source * coverage + destination * (256 - coverage)) >> 8;
    }
    dg_div255(source * coverage + destination * (255 - coverage))
}

#[allow(dead_code)]
#[inline]
pub(crate) fn dg_rgba_blend(destination: u32, source: u32, alpha: u32) -> u32 {
    if alpha == 0 {
        return destination;
    }
    if alpha == 255 {
        return source | 0xff00_0000;
    }
    if (destination >> 24) == 255 {
        return dg_rgba_blend_opaque(destination, source, alpha);
    }
    let remaining = (destination >> 24) * (255 - alpha);
    let output_alpha = alpha + dg_div255(remaining + 127);
    if output_alpha == 0 {
        return destination;
    }
    let mut result = output_alpha << 24;
    for shift in [0u32, 8, 16] {
        let s = (source >> shift) & 255;
        let d = (destination >> shift) & 255;
        result |= ((s * alpha + dg_div255(d * remaining + 127) + output_alpha / 2) / output_alpha)
            << shift;
    }
    result
}

#[allow(dead_code)]
#[inline]
pub(crate) fn dg_rgba_ink_v(
    d85: bool,
    destination: u32,
    source: u32,
    ink: u32,
    coverage: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    if coverage == 0 || opacity == 0 {
        return destination;
    }
    let mut result = 0xff00_0000u32;
    let transparent = (destination >> 24) != 255;
    for shift in [0u32, 8, 16] {
        let dc = (destination >> shift) & 255;
        let value = dg_sprite_ink_channel_v(
            d85,
            (source >> shift) & 255,
            dc,
            ink,
            if transparent { 100 } else { opacity },
            (foreground >> shift) & 255,
            (background >> shift) & 255,
        );
        result |= (if transparent {
            value
        } else {
            dg_sprite_coverage_channel_v(d85, value, dc, coverage, ink)
        }) << shift;
    }
    if transparent {
        dg_rgba_blend(destination, result, coverage * opacity / 100)
    } else {
        result
    }
}

#[allow(dead_code)]
#[inline(always)]
pub(crate) const fn dg_rgb_mix256(source: u32, destination: u32, weight: u32) -> u32 {
    let rb = ((source & 0xff00ff) * weight + (destination & 0xff00ff) * (256 - weight)) >> 8;
    let g = ((source & 0xff00) * weight + (destination & 0xff00) * (256 - weight)) >> 8;
    (rb & 0xff00ff) | (g & 0xff00)
}

#[allow(dead_code)]
#[inline(always)]
pub(crate) const fn dg_rgba_mask_ink_w(
    destination: u32,
    source: u32,
    coverage: u32,
    op_weight: u32,
    identity_color: bool,
    foreground: u32,
    background: u32,
) -> u32 {
    let mut value = if identity_color {
        source & 0xffffff
    } else {
        ((source & background) | ((!source) & foreground)) & 0xffffff
    };
    if op_weight < 256 {
        value = dg_rgb_mix256(value, destination, op_weight);
    }
    dg_rgb_mix256(
        value,
        destination,
        coverage + if coverage == 255 { 1 } else { 0 },
    ) | 0xff00_0000
}

#[allow(dead_code)]
#[inline(always)]
pub(crate) const fn dg_rgba_mask_ink(
    destination: u32,
    source: u32,
    coverage: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    let op_weight = if opacity < 100 {
        (opacity * 255 + 49) / 100
    } else {
        256
    };
    let identity_color = (foreground & 0xffffff) == 0 && (background & 0xffffff) == 0xffffff;
    dg_rgba_mask_ink_w(
        destination,
        source,
        coverage,
        op_weight,
        identity_color,
        foreground,
        background,
    )
}

#[allow(dead_code)]
#[inline]
pub(crate) fn dg_rgba_sprite_v(
    d85: bool,
    destination: u32,
    source: u32,
    ink: u32,
    coverage: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    let arithmetic = dg_ink_arithmetic(ink)
        || (d85
            && (opacity < 100
                || (foreground & 0xffffff) != 0
                || (background & 0xffffff) != 0xffffff
                || ink == 9));
    if arithmetic {
        dg_rgba_ink_v(
            d85,
            destination,
            source,
            ink,
            coverage,
            opacity,
            foreground,
            background,
        )
    } else {
        dg_rgba_blend(destination, source, coverage * opacity / 100)
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) fn dg_rgba_shape_v(
    d85: bool,
    rgb555_fg: bool,
    destination: u32,
    sample: u32,
    tile: bool,
    bit: bool,
    ink: u32,
    opacity: u32,
    foreground: u32,
    background: u32,
) -> u32 {
    let mut color = 0xff00_0000u32;
    let transparent = (destination >> 24) != 255;
    for shift in [0u32, 8, 16] {
        let fore = (foreground >> shift) & 255;
        let back = (background >> shift) & 255;
        let value = if tile {
            if transparent && opacity < 100 {
                (sample >> shift) & 255
            } else {
                dg_shape_tile_channel_v(
                    d85,
                    (sample >> shift) & 255,
                    (destination >> shift) & 255,
                    ink,
                    opacity,
                    fore,
                    back,
                )
            }
        } else if transparent && opacity < 100 {
            let mut v = if bit { fore } else { back };
            if ink == 40 || ink == 41 {
                v = if bit { 0 } else { 255 };
            } else if d85 {
                v = dg_ink_colorize_channel(v, fore, back);
            }
            v
        } else {
            dg_shape_ink_channel_v(
                d85,
                rgb555_fg,
                bit,
                (destination >> shift) & 255,
                ink,
                opacity,
                fore,
                back,
            )
        };
        color |= value << shift;
    }
    if transparent || (tile && (sample >> 24) < 255) {
        dg_rgba_blend(
            destination,
            color,
            (if tile { sample >> 24 } else { 255 }) * opacity / 100,
        )
    } else {
        color
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_mask_alpha_v(
    d85: bool,
    mask: u32,
    source_alpha: u32,
    follow_alpha: bool,
) -> u32 {
    let luminance = (mask & 255) * 77 + ((mask >> 8) & 255) * 151 + ((mask >> 16) & 255) * 28;
    if d85 {
        let coverage = if (mask >> 24) != 0 {
            255 - (luminance >> 8)
        } else {
            0
        };
        if follow_alpha {
            dg_div255(source_alpha * coverage)
        } else {
            coverage
        }
    } else if luminance >= 32768 {
        0
    } else if follow_alpha {
        source_alpha
    } else {
        255
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) unsafe fn dg_mask_pair_v(
    d85: bool,
    image: *const c_char,
    mask: *const c_char,
    width_difference: i32,
    height_difference: i32,
) -> bool {
    if d85 {
        return true;
    }
    if image.is_null() || mask.is_null() {
        return false;
    }
    let img = unsafe { cstr_bytes(image) };
    let msk = unsafe { cstr_bytes(mask) };
    let mut len = 0usize;
    while len < img.len() && len < msk.len() && (img[len] | 32) == (msk[len] | 32) {
        len += 1;
    }
    if len == img.len() {
        let mut rest = &msk[len..];
        if rest.first() == Some(&b'_') {
            rest = &rest[1..];
        }
        if rest.len() == 4
            && (rest[0] | 32) == b'm'
            && (rest[1] | 32) == b'a'
            && (rest[2] | 32) == b's'
            && (rest[3] | 32) == b'k'
        {
            return true;
        }
    }
    let named = msk.windows(4).any(|w| {
        (w[0] | 32) == b'm'
            && (w[1] | 32) == b'a'
            && (w[2] | 32) == b's'
            && (w[3] | 32) == b'k'
    });
    named && (-3..=3).contains(&width_difference) && (-3..=3).contains(&height_difference)
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_rich_pixel32(pixel: u32, header: &[u8; 32], ink: u32) -> u32 {
    if ink == 36 {
        return pixel;
    }
    let alpha = pixel & 255;
    let mut out = 255u32;
    let mut component = 0usize;
    while component < 3 {
        let shift = 24 - (component as u32) * 8;
        let color = (pixel >> shift) & 255;
        let background = header[24 + component] as u32;
        out |= dg_div255(color * alpha + background * (255 - alpha) + 127) << shift;
        component += 1;
    }
    out
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_dark_rgba16(source: u16, destination: u16, opacity: u32) -> u16 {
    if (source & 1) == 0 || opacity == 0 {
        return destination;
    }
    let mut result = 1u16;
    let mut component = 0u32;
    while component < 3 {
        let shift = 11 - component * 5;
        let s = ((source >> shift) & 31) as u32;
        let d = ((destination >> shift) & 31) as u32;
        let value = if opacity < 100 {
            (s * opacity + d * (100 - opacity)) / 100
        } else if s < d {
            s
        } else {
            d
        };
        result |= (value as u16) << shift;
        component += 1;
    }
    result
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_dark_rgba32(source: u32, destination: u16, opacity: u32) -> u16 {
    let alpha = (source & 255) * opacity;
    if alpha == 0 {
        return destination;
    }
    let mut result = 1u16;
    let mut c = 0u32;
    while c < 3 {
        let shift = 11 - c * 5;
        let s = (source >> (24 - c * 8)) & 255;
        let d = (((destination >> shift) & 31) as u32) * 255 / 31;
        let ink = if opacity < 100 {
            s
        } else if s < d {
            s
        } else {
            d
        };
        let mixed = (ink * alpha + d * (25500 - alpha)) / 25500;
        result |= ((mixed >> 3) as u16) << shift;
        c += 1;
    }
    result
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn dg_dark_alpha16(
    source: u16,
    source_alpha: u8,
    destination: u16,
    opacity: u32,
) -> u16 {
    let alpha = (source_alpha as u32) * opacity;
    if alpha == 0 {
        return destination;
    }
    let mut result = 1u16;
    let mut c = 0u32;
    while c < 3 {
        let shift = 11 - c * 5;
        let mut s = ((source >> shift) & 31) as u32;
        let mut d = ((destination >> shift) & 31) as u32;
        s = (s << 3) | (s >> 2);
        d = (d << 3) | (d >> 2);
        let ink = if opacity < 100 {
            s
        } else if s < d {
            s
        } else {
            d
        };
        let mixed = (ink * alpha + d * (25500 - alpha)) / 25500;
        result |= ((mixed >> 3) as u16) << shift;
        c += 1;
    }
    result
}

// ---------------------------------------------------------------------------
// Owned Imaging Lingo surfaces (from runtime/director/imaging.c)
// ---------------------------------------------------------------------------

const IMAGE_BUDGET: u64 = 64 * 1024 * 1024;
const IMAGE_MAX_PIXELS: u64 = 16 * 1024 * 1024;

#[repr(C)]
struct ImagingStore {
    head: *mut dg_image_entry_t,
    serial: u32,
}

unsafe fn imaging_host(mut d: *const dg_runtime_t) -> *mut dg_runtime_t {
    unsafe {
        while !(*d).linked_parent.is_null() || !(*d).window_parent.is_null() {
            d = if !(*d).linked_parent.is_null() {
                (*d).linked_parent
            } else {
                (*d).window_parent
            };
        }
        d as *mut dg_runtime_t
    }
}

unsafe fn imaging_store(d: *const dg_runtime_t) -> *mut ImagingStore {
    unsafe { (*imaging_host(d)).imaging as *mut ImagingStore }
}

unsafe fn imaging_bytes(d: *const dg_runtime_t) -> usize {
    unsafe {
        let mut used: usize = 0;
        let store = imaging_store(d);
        let mut p = if !store.is_null() {
            (*store).head as *const dg_image_entry_t
        } else {
            core::ptr::null()
        };
        while !p.is_null() {
            let pr = &*p;
            let per_pixel = core::mem::size_of::<u32>() + usize::from(!pr.matte.is_null());
            used += (pr.image.width as usize) * (pr.image.height as usize) * per_pixel
                + (pr.vertex_count as usize) * 2 * core::mem::size_of::<f64>()
                + if !pr.handles.is_null() {
                    (pr.vertex_count as usize) * (4 * core::mem::size_of::<f64>() + 1)
                } else {
                    0
                };
            p = pr.next;
        }
        used
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_images_dispose(d: *mut dg_runtime_t) {
    unsafe {
        crate::director::core::dg_member_overrides_clear(d);
        let store = imaging_store(d);
        if store.is_null() {
            return;
        }
        if !(*d).linked_parent.is_null() || !(*d).window_parent.is_null() {
            let mut p = (*store).head;
            while !p.is_null() {
                if (*p).owner == d {
                    (*p).owner = core::ptr::null_mut();
                    (*p).member = 0;
                    (*p).stage = false;
                }
                p = (*p).next;
            }
            return;
        }
        let mut p = (*store).head;
        while !p.is_null() {
            let next = (*p).next;
            c_free((*p).image.pixels as *mut u8);
            c_free((*p).matte);
            c_free((*p).vertices as *mut u8);
            c_free((*p).handles as *mut u8);
            c_free((*p).handle_flags);
            c_free(p as *mut u8);
            p = next;
        }
        c_free((*d).imaging as *mut u8);
        (*d).imaging = core::ptr::null_mut();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_member(
    d: *const dg_runtime_t,
    member: u32,
) -> *mut dg_image_entry_t {
    unsafe {
        let store = imaging_store(d);
        let mut p = if !store.is_null() {
            (*store).head
        } else {
            core::ptr::null_mut()
        };
        while !p.is_null() {
            if (*p).owner == d as *mut dg_runtime_t && (*p).member == member && member != 0 {
                return p;
            }
            p = (*p).next;
        }
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member_image(
    d: *const dg_runtime_t,
    member: u32,
) -> *const dg_pixel_image_t {
    unsafe {
        let p = dg_imaging_member(d, member);
        if !p.is_null() && (*p).changed {
            &(*p).image
        } else {
            core::ptr::null()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_image_matte(
    d: *mut dg_runtime_t,
    image: *const dg_pixel_image_t,
) -> *const u8 {
    unsafe {
        let store = imaging_store(d);
        let mut p = if !store.is_null() {
            (*store).head
        } else {
            core::ptr::null_mut()
        };
        while !p.is_null() && (&(*p).image as *const dg_pixel_image_t) != image {
            p = (*p).next;
        }
        if p.is_null() || (*image).width == 0 || (*image).height == 0 {
            return core::ptr::null();
        }
        if !(*p).matte.is_null() {
            return (*p).matte;
        }
        let w = (*image).width as usize;
        let h = (*image).height as usize;
        let count = w * h;
        if (count as u64) * 5 + (imaging_bytes(d) as u64) > IMAGE_BUDGET {
            lv_fail((*d).values, c"image matte memory budget exhausted".as_ptr());
            return core::ptr::null();
        }
        let matte = c_malloc(count);
        let queue = c_malloc(count * core::mem::size_of::<u32>()) as *mut u32;
        if matte.is_null() || queue.is_null() {
            c_free(matte);
            c_free(queue as *mut u8);
            lv_fail((*d).values, c"image matte allocation failed".as_ptr());
            return core::ptr::null();
        }
        core::ptr::write_bytes(matte, 255, count);
        let mut head = 0usize;
        let mut tail = 0usize;
        let pixels = (*image).pixels;
        for y in 0..h {
            for x in 0..w {
                if x != 0 && y != 0 && x + 1 < w && y + 1 < h {
                    continue;
                }
                let at = y * w + x;
                if (*pixels.add(at) & 0xffffff) == 0xffffff {
                    *matte.add(at) = 0;
                    *queue.add(tail) = at as u32;
                    tail += 1;
                }
            }
        }
        while head < tail {
            let at = *queue.add(head) as usize;
            head += 1;
            let x = at % w;
            let y = at / w;
            let neighbors = [
                if x != 0 { at - 1 } else { at },
                if x + 1 < w { at + 1 } else { at },
                if y != 0 { at - w } else { at },
                if y + 1 < h { at + w } else { at },
            ];
            for n in neighbors {
                if *matte.add(n) != 0 && (*pixels.add(n) & 0xffffff) == 0xffffff {
                    *matte.add(n) = 0;
                    *queue.add(tail) = n as u32;
                    tail += 1;
                }
            }
        }
        c_free(queue as *mut u8);
        (*p).matte = matte;
        matte
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_stage_image(d: *const dg_runtime_t) -> *const dg_pixel_image_t {
    unsafe {
        let store = imaging_store(d);
        let mut p = if !store.is_null() {
            (*store).head
        } else {
            core::ptr::null_mut()
        };
        while !p.is_null() {
            if (*p).owner == d as *mut dg_runtime_t
                && (*p).stage
                && (*p).changed
                && (*p).revision == (*d).visual_revision
            {
                return &(*p).image;
            }
            p = (*p).next;
        }
        core::ptr::null()
    }
}

unsafe fn imaging_collect(d: *mut dg_runtime_t) {
    unsafe {
        let store = imaging_store(d);
        if store.is_null() {
            return;
        }
        // Check if there are any unattached candidates before walking the Lingo heap.
        let mut has_candidate = false;
        let mut scan = (*store).head;
        while !scan.is_null() {
            let stage_current = (*scan).stage
                && !(*scan).owner.is_null()
                && (*scan).revision == (*(*scan).owner).visual_revision;
            if (*scan).member == 0 && !stage_current && (*scan).step != (*(*d).values).steps {
                has_candidate = true;
                break;
            }
            scan = (*scan).next;
        }
        if !has_candidate {
            return;
        }
        let mut live_ids = std::collections::HashSet::new();
        if !crate::lingo::lv_collect_referenced_ids((*d).values, LV_IMAGE, &mut live_ids) {
            return;
        }
        let mut link: *mut *mut dg_image_entry_t = &mut (*store).head;
        while !(*link).is_null() {
            let p = *link;
            let stage_current = (*p).stage
                && !(*p).owner.is_null()
                && (*p).revision == (*(*p).owner).visual_revision;
            if (*p).member == 0
                && !stage_current
                && (*p).step != (*(*d).values).steps
                && !live_ids.contains(&((*p).id as i32))
            {
                *link = (*p).next;
                c_free((*p).image.pixels as *mut u8);
                c_free((*p).matte);
                c_free((*p).vertices as *mut u8);
                c_free((*p).handles as *mut u8);
                c_free((*p).handle_flags);
                c_free(p as *mut u8);
            } else {
                link = &mut (*p).next;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_new(
    d: *mut dg_runtime_t,
    w: c_int,
    h: c_int,
    depth: c_uint,
) -> *mut dg_image_entry_t {
    unsafe {
        if w < 0
            || h < 0
            || w > 65535
            || h > 65535
            || (w as u64) * (h as u64) > IMAGE_MAX_PIXELS
        {
            lv_fail((*d).values, c"invalid image dimensions".as_ptr());
            return core::ptr::null_mut();
        }
        if !matches!(depth, 1 | 2 | 4 | 8 | 16 | 32) {
            lv_fail((*d).values, c"invalid image depth".as_ptr());
            return core::ptr::null_mut();
        }
        imaging_collect(d);
        let used = imaging_bytes(d) as u64;
        if (w as u64) * (h as u64) * 4 + used > IMAGE_BUDGET {
            lv_fail((*d).values, c"image memory budget exhausted".as_ptr());
            return core::ptr::null_mut();
        }
        let host = imaging_host(d);
        if (*host).imaging.is_null() {
            (*host).imaging =
                c_calloc(1, core::mem::size_of::<ImagingStore>()) as *mut dg_imaging_t;
        }
        let store = (*host).imaging as *mut ImagingStore;
        let p = if !store.is_null() {
            c_calloc(1, core::mem::size_of::<dg_image_entry_t>()) as *mut dg_image_entry_t
        } else {
            core::ptr::null_mut()
        };
        if p.is_null() {
            lv_fail((*d).values, c"image allocation failed".as_ptr());
            return core::ptr::null_mut();
        }
        let count = (w as usize) * (h as usize);
        (*p).image.pixels = if count != 0 {
            c_malloc(count * core::mem::size_of::<u32>()) as *mut u32
        } else {
            core::ptr::null_mut()
        };
        if count != 0 && (*p).image.pixels.is_null() {
            c_free(p as *mut u8);
            lv_fail((*d).values, c"image pixel allocation failed".as_ptr());
            return core::ptr::null_mut();
        }
        for i in 0..count {
            *(*p).image.pixels.add(i) = u32::MAX;
        }
        (*p).image.reg_x = w / 2;
        (*p).image.reg_y = h / 2;
        (*p).image.width = w as u32;
        (*p).image.height = h as u32;
        (*p).image.depth = depth;
        (*store).serial = (*store).serial.wrapping_add(1);
        (*p).id = 0x8000_0000 | (*store).serial;
        (*p).owner = d;
        (*p).step = (*(*d).values).steps;
        (*p).next = (*store).head;
        (*store).head = p;
        p
    }
}

#[inline]
unsafe fn imaging_value(p: *const dg_image_entry_t) -> lv_t {
    if p.is_null() {
        0
    } else {
        unsafe { lv_make(LV_IMAGE, (*p).id as i32) }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_read(
    d: *mut dg_runtime_t,
    member: u32,
) -> *mut dg_image_entry_t {
    unsafe {
        let mut p = dg_imaging_member(d, member);
        if member == 0 {
            let store = imaging_store(d);
            let mut stage = if !store.is_null() {
                (*store).head
            } else {
                core::ptr::null_mut()
            };
            while !stage.is_null() {
                if (*stage).owner == d && (*stage).stage && (*stage).revision == (*d).visual_revision
                {
                    (*stage).step = (*(*d).values).steps;
                    return stage;
                }
                stage = (*stage).next;
            }
        }
        let m = if member != 0 {
            dg_member(d, member)
        } else {
            core::ptr::null()
        };
        if !p.is_null()
            && ((*p).changed
                || m.is_null()
                || ((*m).type_ != 3 && (*m).type_ != 7)
                || (*p).revision == (*d).visual_revision)
        {
            (*p).step = (*(*d).values).steps;
            return p;
        }
        let mut image: dg_pixel_image_t = core::mem::zeroed();
        let ok = (*d)
            .platform
            .read_image
            .is_some_and(|f| f((*d).context, member, &mut image));
        if !ok {
            c_free(image.pixels as *mut u8);
            lv_fail((*d).values, c"image pixels unavailable from platform".as_ptr());
            return core::ptr::null_mut();
        }
        if (image.width != 0 && image.height != 0 && image.pixels.is_null())
            || image.width > 65535
            || image.height > 65535
        {
            c_free(image.pixels as *mut u8);
            lv_fail((*d).values, c"invalid platform image".as_ptr());
            return core::ptr::null_mut();
        }
        imaging_collect(d);
        let previous = if !p.is_null() {
            ((*p).image.width as u64) * ((*p).image.height as u64) * 4
        } else {
            0
        };
        if (image.width as u64) * (image.height as u64) * 4 + (imaging_bytes(d) as u64) - previous
            > IMAGE_BUDGET
        {
            c_free(image.pixels as *mut u8);
            lv_fail((*d).values, c"image memory budget exhausted".as_ptr());
            return core::ptr::null_mut();
        }
        if p.is_null() {
            p = dg_imaging_new(d, 0, 0, if image.depth != 0 { image.depth } else { 32 });
        }
        if p.is_null() {
            c_free(image.pixels as *mut u8);
            return core::ptr::null_mut();
        }
        c_free((*p).image.pixels as *mut u8);
        c_free((*p).matte);
        (*p).matte = core::ptr::null_mut();
        (*p).image = image;
        (*p).image.reg_x = if !m.is_null() {
            i32::from((*m).reg_x)
        } else {
            (image.width as i32) / 2
        };
        (*p).image.reg_y = if !m.is_null() {
            i32::from((*m).reg_y)
        } else {
            (image.height as i32) / 2
        };
        if (*p).image.depth == 0 {
            (*p).image.depth = 32;
        }
        (*p).member = member;
        (*p).stage = member == 0;
        (*p).revision = (*d).visual_revision;
        (*p).step = (*(*d).values).steps;
        p
    }
}

unsafe fn imaging_resolve(d: *mut dg_runtime_t, value: lv_t) -> *mut dg_image_entry_t {
    unsafe {
        if lv_type(value) == LV_MEMBER {
            return dg_imaging_read(d, lv_id(value) as u32);
        }
        if lv_type(value) != LV_IMAGE {
            lv_fail((*d).values, c"expected image object".as_ptr());
            return core::ptr::null_mut();
        }
        let id = lv_id(value) as u32;
        let store = imaging_store(d);
        let mut p = if !store.is_null() {
            (*store).head
        } else {
            core::ptr::null_mut()
        };
        while !p.is_null() {
            if (*p).id == id {
                (*p).step = (*(*d).values).steps;
                return p;
            }
            p = (*p).next;
        }
        if (id & 0x8000_0000) == 0 {
            return dg_imaging_read(d, id);
        }
        lv_fail((*d).values, c"expired image object".as_ptr());
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_copy(
    d: *mut dg_runtime_t,
    source: *mut dg_image_entry_t,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
) -> *mut dg_image_entry_t {
    unsafe {
        if source.is_null() {
            return core::ptr::null_mut();
        }
        let w = if r > l {
            (i64::from(r) - i64::from(l)).min(i64::from(i32::MAX)) as c_int
        } else {
            0
        };
        let h = if b > t {
            (i64::from(b) - i64::from(t)).min(i64::from(i32::MAX)) as c_int
        } else {
            0
        };
        let copy = dg_imaging_new(d, w, h, (*source).image.depth);
        if copy.is_null() {
            return core::ptr::null_mut();
        }
        (*copy).image.use_alpha = (*source).image.use_alpha;
        (*copy).image.grayscale = (*source).image.grayscale;
        let cw = (*copy).image.width as usize;
        let ch = (*copy).image.height as usize;
        let sw = (*source).image.width as i64;
        let sh = (*source).image.height as i64;
        for y in 0..ch {
            let sy = i64::from(t) + y as i64;
            if sy < 0 || sy >= sh {
                continue;
            }
            for x in 0..cw {
                let sx = i64::from(l) + x as i64;
                if sx >= 0 && sx < sw {
                    *(*copy).image.pixels.add(y * cw + x) =
                        *(*source).image.pixels.add((sy as usize) * (sw as usize) + (sx as usize));
                }
            }
        }
        copy
    }
}

pub(super) unsafe fn invalidate_bitmap(d: *mut dg_runtime_t, member: u32) {
    unsafe {
        (*d).mouse_hit_valid = false;
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
        let limit = crate::c_helpers::dg_p_sprite_limit(&(*d).profile);
        let words = limit.div_ceil(32) as usize;
        for word in 0..words {
            let mut bits = (*d).active_sprites[word];
            while bits != 0 {
                let bit = bits.trailing_zeros();
                bits &= bits - 1;
                let i = (word as u32) * 32 + bit;
                if i != 0 && i < limit && (*d).sprites[i as usize].value.member == member {
                    dg_sprite_changed(d, i);
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_changed(mut d: *mut dg_runtime_t, p: *mut dg_image_entry_t) {
    unsafe {
        c_free((*p).matte);
        (*p).matte = core::ptr::null_mut();
        (*p).changed = true;
        if !(*p).owner.is_null() {
            d = (*p).owner;
        }
        (*d).mouse_hit_valid = false;
        if (*p).stage {
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            (*p).revision = (*d).visual_revision;
        }
        if (*p).member != 0 {
            invalidate_bitmap(d, (*p).member);
        }
        if (*p).member != 0 || (*p).stage {
            let mut host = (*d).linked_parent;
            while !host.is_null() {
                (*host).visual_revision = (*host).visual_revision.wrapping_add(1);
                (*host).mouse_hit_valid = false;
                host = (*host).linked_parent;
            }
        }
    }
}

unsafe fn imaging_rgb(d: *mut dg_runtime_t, color: lv_t) -> u32 {
    unsafe {
        let c = if lv_type(color) == LV_COLOR {
            lv_id(crate::lingo::color_snapshot((*d).values, color)) as u32
        } else {
            let n = lv_integer((*d).values, color);
            let pal = dg_stage_palette(d);
            if !(*d).movie.is_null() && !pal.is_null() && (0..=255).contains(&n) {
                *pal.add(n as usize)
            } else {
                n as u32
            }
        };
        0xff00_0000 | ((c >> 16) & 255) | (c & 0xff00) | ((c & 255) << 16)
    }
}

#[inline]
const fn imaging_gray(pixel: u32) -> u32 {
    ((pixel & 255) * 77 + ((pixel >> 8) & 255) * 150 + ((pixel >> 16) & 255) * 29) >> 8
}

#[inline]
fn imaging_quantize(im: &dg_pixel_image_t, pixel: u32) -> u32 {
    if im.grayscale || im.depth == 1 {
        let mut gray = imaging_gray(pixel);
        if im.depth < 8 {
            let levels = (1u32 << im.depth) - 1;
            gray = ((gray * levels + 127) / 255) * 255 / levels;
        }
        return (pixel & 0xff00_0000) | (gray * 0x0101_01);
    }
    if im.depth == 16 {
        let mut result = pixel & 0xff00_0000;
        for shift in [0u32, 8, 16] {
            let c = ((pixel >> shift) & 255) >> 3;
            result |= ((c << 3) | (c >> 2)) << shift;
        }
        return result;
    }
    pixel
}

unsafe fn imaging_option(d: *mut dg_runtime_t, options: lv_t, name: *const c_char) -> lv_t {
    unsafe {
        if lv_type(options) == LV_PROPLIST {
            lv_get((*d).values, core::ptr::null_mut(), name, options)
        } else {
            0
        }
    }
}

unsafe fn imaging_rect(d: *mut dg_runtime_t, v: lv_t, rect: &mut [i32; 4]) -> bool {
    unsafe {
        let r = (*d).values;
        if lv_type(v) != LV_LIST || lv_count(r, v) != 4 || lv_type(lv_at(r, v, 1)) == LV_LIST {
            lv_fail(r, c"expected image rectangle".as_ptr());
            return false;
        }
        for i in 0..4 {
            rect[i] = lv_integer(r, lv_at(r, v, (i + 1) as u32));
        }
        for &coord in rect.iter() {
            if !(-65535..=65535).contains(&coord) {
                lv_fail(r, c"image coordinate range".as_ptr());
                return false;
            }
        }
        true
    }
}

unsafe fn imaging_put(p: *mut dg_image_entry_t, x: i32, y: i32, pixel: u32) {
    unsafe {
        if x >= 0 && y >= 0 && (x as u32) < (*p).image.width && (y as u32) < (*p).image.height {
            let idx = (y as usize) * ((*p).image.width as usize) + (x as usize);
            *(*p).image.pixels.add(idx) = imaging_quantize(&(*p).image, pixel);
        }
    }
}

// Authored four-bit Windows palette used by the converter for operand -101.
// FDI bitmap pixels store RGB555, so compare against the encoded components.
fn system_win_4_bit_index(rgb: u32) -> Option<u8> {
    const PALETTE: [u32; 16] = [
        0xffffff, 0x00ffff, 0xff00ff, 0x0000ff, 0xffff00, 0x00ff00, 0xff0000, 0x808080,
        0xa0a0a4, 0x008080, 0x800080, 0x000080, 0x808000, 0x008000, 0x800000, 0x000000,
    ];
    PALETTE
        .iter()
        .position(|&color| {
            let quantized = [0, 8, 16].into_iter().fold(0, |result, shift| {
                let component = (color >> (shift + 3)) & 31;
                result | (((component << 3) | (component >> 2)) << shift)
            });
            quantized == rgb
        })
        .map(|index| index as u8)
}

unsafe fn imaging_pixel_index(
    d: *mut dg_runtime_t,
    p: *const dg_image_entry_t,
    rgb: u32,
) -> Option<u8> {
    unsafe {
        if (*p).image.depth != 4 || (*p).member == 0 || (*p).changed {
            return None;
        }
        let member = dg_member(d, (*p).member);
        if member.is_null() || (*member).asset.is_null() {
            return None;
        }
        let asset = (*member).asset;
        crate::profile::active_profile()
            .system_win_4_bit_assets
            .binary_search(&core::ffi::CStr::from_ptr(asset).to_bytes_with_nul())
            .ok()?;
        system_win_4_bit_index(rgb)
    }
}

// ---------------------------------------------------------------------------
// Live vector shape vertices & rasterization
// ---------------------------------------------------------------------------

const VECTOR_NEW_CURVE: u8 = 4;

unsafe fn imaging_vector_get(d: *mut dg_runtime_t, member: u32, out: *mut lv_t) -> bool {
    unsafe {
        let m = dg_member(d, member);
        if m.is_null() || (*m).source_xtra != 2 {
            return false;
        }
        let live = dg_imaging_member(d, member);
        let v = (*m).vector_shape;
        let has_live = !live.is_null() && !(*live).vertices.is_null();
        let points: *const f64 = if has_live {
            (*live).vertices
        } else if !v.is_null() {
            (*v).vertices
        } else {
            core::ptr::null()
        };
        let handles: *const f64 = if has_live {
            (*live).handles
        } else if !v.is_null() {
            (*v).handles
        } else {
            core::ptr::null()
        };
        let hflags: *const u8 = if has_live {
            (*live).handle_flags
        } else if !v.is_null() {
            (*v).handle_flags
        } else {
            core::ptr::null()
        };
        let count: u32 = if has_live {
            (*live).vertex_count
        } else if !v.is_null() {
            u32::from((*v).vertex_count)
        } else {
            0
        };
        if points.is_null() {
            lv_fail(
                (*d).values,
                c"vector vertexList requires retained polygon metadata".as_ptr(),
            );
            return true;
        }
        let mut vertices = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            if !hflags.is_null() && *hflags.add(i) == VECTOR_NEW_CURVE {
                let separator = lv_symbol((*d).values, c"newCurve".as_ptr());
                vertices.push(lv_list((*d).values, 1, &separator, false));
                continue;
            }
            let mut pairs = [0 as lv_t; 6];
            let mut n = 0usize;
            pairs[n] = lv_symbol((*d).values, c"vertex".as_ptr());
            n += 1;
            pairs[n] = lv_point((*d).values, *points.add(i * 2), *points.add(i * 2 + 1));
            n += 1;
            if !handles.is_null() && !hflags.is_null() && (*hflags.add(i) & 1) != 0 {
                pairs[n] = lv_symbol((*d).values, c"handle1".as_ptr());
                n += 1;
                pairs[n] = lv_point((*d).values, *handles.add(i * 4), *handles.add(i * 4 + 1));
                n += 1;
            }
            if !handles.is_null() && !hflags.is_null() && (*hflags.add(i) & 2) != 0 {
                pairs[n] = lv_symbol((*d).values, c"handle2".as_ptr());
                n += 1;
                pairs[n] = lv_point(
                    (*d).values,
                    *handles.add(i * 4 + 2),
                    *handles.add(i * 4 + 3),
                );
                n += 1;
            }
            vertices.push(lv_list((*d).values, n as u32, pairs.as_ptr(), true));
        }
        *out = lv_list((*d).values, count, vertices.as_ptr(), false);
        true
    }
}

unsafe fn imaging_polygon_inside(points: *const f64, count: u32, x: f64, y: f64) -> bool {
    if count == 0 {
        return false;
    }
    unsafe {
        let mut inside = false;
        let mut j = (count - 1) as usize;
        for i in 0..count as usize {
            let xi = *points.add(i * 2);
            let yi = *points.add(i * 2 + 1);
            let xj = *points.add(j * 2);
            let yj = *points.add(j * 2 + 1);
            if (yi > y) != (yj > y) && x < xi + (y - yi) * (xj - xi) / (yj - yi) {
                inside = !inside;
            }
            j = i;
        }
        inside
    }
}

unsafe fn imaging_polygon_stroke(
    points: *const f64,
    count: u32,
    closed: bool,
    radius: f64,
    x: f64,
    y: f64,
) -> bool {
    if radius <= 0.0 || count == 0 {
        return false;
    }
    unsafe {
        let segs = if closed {
            count
        } else {
            count.saturating_sub(1)
        };
        for i in 0..segs as usize {
            let j = (i + 1) % (count as usize);
            let ax = *points.add(i * 2);
            let ay = *points.add(i * 2 + 1);
            let dx = *points.add(j * 2) - ax;
            let dy = *points.add(j * 2 + 1) - ay;
            let length = dx * dx + dy * dy;
            let mut along = if length != 0.0 {
                ((x - ax) * dx + (y - ay) * dy) / length
            } else {
                0.0
            };
            if along < 0.0 {
                along = 0.0;
            }
            if along > 1.0 {
                along = 1.0;
            }
            let ex = x - ax - along * dx;
            let ey = y - ay - along * dy;
            if ex * ex + ey * ey <= radius * radius {
                return true;
            }
        }
        false
    }
}

fn imaging_vector_flatten<'a>(
    points: &'a [[f64; 2]],
    handles: Option<&[[f64; 4]]>,
    flags: &[u8],
    closed: bool,
) -> std::borrow::Cow<'a, [[f64; 2]]> {
    use std::borrow::Cow;

    let Some(handles) = handles else {
        return Cow::Borrowed(points);
    };
    if flags.iter().all(|&flag| flag == 0) {
        return Cow::Borrowed(points);
    }
    let segments = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    let mut flat = Vec::new();
    for i in 0..segments {
        let j = (i + 1) % points.len();
        let [x0, y0] = points[i];
        let [x3, y3] = points[j];
        let [h1x, h1y] = if flags[i] & 1 != 0 {
            [handles[i][0], handles[i][1]]
        } else {
            [0.0, 0.0]
        };
        let [h2x, h2y] = if flags[j] & 2 != 0 {
            [handles[j][2], handles[j][3]]
        } else {
            [0.0, 0.0]
        };
        if [h1x, h1y, h2x, h2y] == [0.0; 4] {
            flat.push(points[i]);
            continue;
        }
        let (x1, y1) = (x0 + h1x, y0 + h1y);
        let (x2, y2) = (x3 + h2x, y3 + h2y);
        const STEPS: u32 = 16;
        for step in 0..STEPS {
            let t = f64::from(step) / f64::from(STEPS);
            let u = 1.0 - t;
            let b0 = u * u * u;
            let b1 = 3.0 * u * u * t;
            let b2 = 3.0 * u * t * t;
            let b3 = t * t * t;
            flat.push([
                b0 * x0 + b1 * x1 + b2 * x2 + b3 * x3,
                b0 * y0 + b1 * y1 + b2 * y2 + b3 * y3,
            ]);
        }
    }
    if !closed {
        flat.push(points[points.len() - 1]);
    }
    Cow::Owned(flat)
}

#[allow(clippy::too_many_arguments)]
unsafe fn imaging_vector_render(
    d: *mut dg_runtime_t,
    member: u32,
    points: *mut f64,
    handles: *mut f64,
    hflags: *mut u8,
    count: u32,
    stroke_rgb: u32,
    fill_rgb: u32,
) -> bool {
    unsafe {
        let mem = dg_member(d, member);
        let v = (*mem).vector_shape;
        let old = dg_imaging_member(d, member);
        let vertices = core::slice::from_raw_parts(points.cast::<[f64; 2]>(), count as usize);
        let flags = (!hflags.is_null()).then(|| core::slice::from_raw_parts(hflags, count as usize));
        let controls = (!handles.is_null()).then(|| {
            core::slice::from_raw_parts(handles.cast::<[f64; 4]>(), count as usize)
        });
        let contours = if let Some(flags) = flags {
            flags
                .split(|&flag| flag == VECTOR_NEW_CURVE)
                .filter(|flags| !flags.is_empty())
                .map(|path| {
                    let start = path.as_ptr().offset_from(flags.as_ptr()) as usize;
                    let range = start..start + path.len();
                    imaging_vector_flatten(
                        &vertices[range.clone()],
                        controls.map(|handles| &handles[range]),
                        path,
                        (*v).closed,
                    )
                })
                .collect::<Vec<_>>()
        } else {
            vec![std::borrow::Cow::Borrowed(vertices)]
        };
        let mut bounds = contours.iter().flat_map(|path| path.iter());
        let Some(&[mut l, mut t]) = bounds.next() else {
            c_free(points.cast());
            c_free(handles.cast());
            c_free(hflags);
            lv_fail((*d).values, c"invalid vector vertexList".as_ptr());
            return true;
        };
        let mut r = l;
        let mut b = t;
        for &[x, y] in bounds {
            l = l.min(x);
            r = r.max(x);
            t = t.min(y);
            b = b.max(y);
        }
        let pad = (*v).stroke_width;
        let left = (l - pad).floor() as i32;
        let top = (t - pad).floor() as i32;
        let right = (r + pad).ceil() as i32;
        let bottom = (b + pad).ceil() as i32;
        let est_bytes = (i64::from(right - left) as u64)
            .wrapping_mul(u64::from((bottom - top) as u32))
            .wrapping_mul(4)
            .saturating_add(imaging_bytes(d) as u64)
            .saturating_add((count as u64) * 2 * (core::mem::size_of::<f64>() as u64));
        if right < left || bottom < top || est_bytes > IMAGE_BUDGET {
            c_free(points as *mut u8);
            c_free(handles as *mut u8);
            c_free(hflags);
            lv_fail((*d).values, c"vector image memory budget exhausted".as_ptr());
            return true;
        }
        let p = dg_imaging_new(d, right - left, bottom - top, 32);
        if p.is_null() {
            c_free(points as *mut u8);
            c_free(handles as *mut u8);
            c_free(hflags);
            return true;
        }
        (*p).image.use_alpha = true;
        if (*v).fixed_reg_point {
            (*p).image.reg_x = if !old.is_null() {
                (*old).image.reg_x
            } else {
                i32::from((*mem).reg_x)
            };
            (*p).image.reg_y = if !old.is_null() {
                (*old).image.reg_y
            } else {
                i32::from((*mem).reg_y)
            };
        } else {
            (*p).image.reg_x = (right - left) / 2;
            (*p).image.reg_y = (bottom - top) / 2;
        }
        (*p).vertices = points;
        (*p).handles = handles;
        (*p).handle_flags = hflags;
        (*p).vertex_count = count;
        (*p).vector_stroke = stroke_rgb;
        (*p).vector_fill = fill_rgb;
        (*p).vector_colored = true;
        let fill = imaging_rgb(d, lv_make(LV_COLOR, fill_rgb as i32));
        let stroke = imaging_rgb(d, lv_make(LV_COLOR, stroke_rgb as i32));
        let pw = (*p).image.width as usize;
        let ph = (*p).image.height as usize;
        for y in 0..ph {
            for x in 0..pw {
                let mut sums = [0u32; 4];
                for sy in 0..4u32 {
                    for sx in 0..4u32 {
                        let px = f64::from(left) + (x as f64) + (f64::from(sx) + 0.5) / 4.0;
                        let py = f64::from(top) + (y as f64) + (f64::from(sy) + 0.5) / 4.0;
                        let mut edge = false;
                        let mut inside = false;
                        for path in &contours {
                            let path_points = path.as_ptr().cast::<f64>();
                            let path_count = path.len() as u32;
                            if imaging_polygon_stroke(
                                path_points,
                                path_count,
                                (*v).closed,
                                (*v).stroke_width / 2.0,
                                px,
                                py,
                            ) {
                                edge = true;
                                break;
                            }
                            if (*v).filled {
                                inside ^= imaging_polygon_inside(path_points, path_count, px, py);
                            }
                        }
                        if !edge && !inside {
                            continue;
                        }
                        let pixel = if edge { stroke } else { fill };
                        sums[3] += 1;
                        for k in 0..3 {
                            sums[k] += (pixel >> (k * 8)) & 255;
                        }
                    }
                }
                let mut pixel = 0xffffffu32;
                if sums[3] != 0 {
                    pixel = ((sums[3] * 255 + 8) / 16) << 24;
                    for k in 0..3 {
                        pixel |= ((sums[k] + sums[3] / 2) / sums[3]) << (k * 8);
                    }
                }
                *(*p).image.pixels.add(y * pw + x) = pixel;
            }
        }
        if !old.is_null() {
            (*old).member = 0;
        }
        (*p).member = member;
        dg_imaging_changed(d, p);
        true
    }
}

unsafe fn imaging_parse_point(d: *mut dg_runtime_t, point: lv_t, ox: &mut f64, oy: &mut f64) -> bool {
    unsafe {
        if lv_type(point) != LV_LIST || lv_count((*d).values, point) != 2 {
            return false;
        }
        let x = lv_number((*d).values, lv_at((*d).values, point, 1));
        let y = lv_number((*d).values, lv_at((*d).values, point, 2));
        if !x.is_finite() || !y.is_finite() || x.abs() > 65535.0 || y.abs() > 65535.0 {
            return false;
        }
        *ox = x;
        *oy = y;
        true
    }
}

unsafe fn imaging_vector_set(d: *mut dg_runtime_t, member: u32, value: lv_t) -> bool {
    unsafe {
        let m = dg_member(d, member);
        if m.is_null() || (*m).source_xtra != 2 {
            lv_fail((*d).values, c"vertexList requires a vector shape member".as_ptr());
            return true;
        }
        let v = (*m).vector_shape;
        if v.is_null() {
            lv_fail(
                (*d).values,
                c"vector vertexList edit requires retained polygon metadata".as_ptr(),
            );
            return true;
        }
        let raw_count = lv_count((*d).values, value);
        if lv_type(value) != LV_LIST || raw_count < 1 || raw_count > 1024 {
            lv_fail((*d).values, c"invalid vector vertexList".as_ptr());
            return true;
        }
        let points = c_calloc((raw_count as usize) * 2, core::mem::size_of::<f64>()) as *mut f64;
        let mut handles =
            c_calloc((raw_count as usize) * 4, core::mem::size_of::<f64>()) as *mut f64;
        let mut hflags = c_calloc(raw_count as usize, 1);
        if points.is_null() || handles.is_null() || hflags.is_null() {
            c_free(points as *mut u8);
            c_free(handles as *mut u8);
            c_free(hflags);
            lv_fail((*d).values, c"vector vertex allocation failed".as_ptr());
            return true;
        }
        let mut has_flags = false;
        let mut point_count = 0;
        for i in 0..raw_count {
            let vertex = lv_at((*d).values, value, i + 1);
            if lv_type(vertex) == LV_LIST
                && lv_count((*d).values, vertex) == 1
                && cstr_eq_ci(lv_cstr((*d).values, lv_at((*d).values, vertex, 1)), b"newcurve")
            {
                *hflags.add(i as usize) = VECTOR_NEW_CURVE;
                has_flags = true;
                continue;
            }
            let props = if lv_type(vertex) == LV_PROPLIST {
                lv_count((*d).values, vertex)
            } else {
                0
            };
            if !(1..=3).contains(&props) {
                c_free(points as *mut u8);
                c_free(handles as *mut u8);
                c_free(hflags);
                lv_fail((*d).values, c"invalid vector vertex entry".as_ptr());
                return true;
            }
            let point = imaging_option(d, vertex, c"vertex".as_ptr());
            let mut px = 0.0;
            let mut py = 0.0;
            if !imaging_parse_point(d, point, &mut px, &mut py) {
                c_free(points as *mut u8);
                c_free(handles as *mut u8);
                c_free(hflags);
                lv_fail((*d).values, c"invalid vector vertex coordinate".as_ptr());
                return true;
            }
            let idx = i as usize;
            *points.add(idx * 2) = px;
            *points.add(idx * 2 + 1) = py;
            let mut matched = 1u32;
            let h1 = imaging_option(d, vertex, c"handle1".as_ptr());
            if lv_type(h1) != LV_VOID {
                let mut hx = 0.0;
                let mut hy = 0.0;
                if !imaging_parse_point(d, h1, &mut hx, &mut hy) {
                    c_free(points as *mut u8);
                    c_free(handles as *mut u8);
                    c_free(hflags);
                    lv_fail((*d).values, c"invalid vector handle1 coordinate".as_ptr());
                    return true;
                }
                *handles.add(idx * 4) = hx;
                *handles.add(idx * 4 + 1) = hy;
                *hflags.add(idx) |= 1;
                has_flags = true;
                matched += 1;
            }
            let h2 = imaging_option(d, vertex, c"handle2".as_ptr());
            if lv_type(h2) != LV_VOID {
                let mut hx = 0.0;
                let mut hy = 0.0;
                if !imaging_parse_point(d, h2, &mut hx, &mut hy) {
                    c_free(points as *mut u8);
                    c_free(handles as *mut u8);
                    c_free(hflags);
                    lv_fail((*d).values, c"invalid vector handle2 coordinate".as_ptr());
                    return true;
                }
                *handles.add(idx * 4 + 2) = hx;
                *handles.add(idx * 4 + 3) = hy;
                *hflags.add(idx) |= 2;
                has_flags = true;
                matched += 1;
            }
            if matched != props {
                c_free(points as *mut u8);
                c_free(handles as *mut u8);
                c_free(hflags);
                lv_fail(
                    (*d).values,
                    c"unknown property in vector vertexList".as_ptr(),
                );
                return true;
            }
            point_count += 1;
        }
        if point_count < 2 {
            c_free(points as *mut u8);
            c_free(handles as *mut u8);
            c_free(hflags);
            lv_fail((*d).values, c"invalid vector vertexList".as_ptr());
            return true;
        }
        if !has_flags {
            c_free(handles as *mut u8);
            c_free(hflags);
            handles = core::ptr::null_mut();
            hflags = core::ptr::null_mut();
        }
        let old = dg_imaging_member(d, member);
        let stroke = if !old.is_null() && (*old).vector_colored {
            (*old).vector_stroke
        } else {
            (*v).stroke
        };
        let fill = if !old.is_null() && (*old).vector_colored {
            (*old).vector_fill
        } else {
            (*v).fill
        };
        imaging_vector_render(d, member, points, handles, hflags, raw_count, stroke, fill)
    }
}

unsafe fn imaging_vector_color_get(
    d: *mut dg_runtime_t,
    member: u32,
    property: u32,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if property != LN_STROKECOLOR && property != LN_FILLCOLOR {
            return false;
        }
        let m = dg_member(d, member);
        if m.is_null() || (*m).source_xtra != 2 {
            return false;
        }
        if (*m).vector_shape.is_null() {
            lv_fail(
                (*d).values,
                c"vector color query requires retained editable descriptor".as_ptr(),
            );
            return true;
        }
        let old = dg_imaging_member(d, member);
        let rgb = if property == LN_STROKECOLOR {
            if !old.is_null() && (*old).vector_colored {
                (*old).vector_stroke
            } else {
                (*(*m).vector_shape).stroke
            }
        } else if !old.is_null() && (*old).vector_colored {
            (*old).vector_fill
        } else {
            (*(*m).vector_shape).fill
        };
        *out = lv_make(LV_COLOR, rgb as i32);
        true
    }
}

unsafe fn imaging_vector_color_set(
    d: *mut dg_runtime_t,
    member: u32,
    property: u32,
    value: lv_t,
) -> bool {
    unsafe {
        let mut previous: lv_t = 0;
        if !imaging_vector_color_get(d, member, property, &mut previous) {
            return false;
        }
        if (*(*d).values).failed {
            return true;
        }
        let pixel = imaging_rgb(d, value);
        let rgb = ((pixel & 255) << 16) | (pixel & 0xff00) | ((pixel >> 16) & 255);
        if rgb == lv_integer((*d).values, previous) as u32 {
            return true;
        }
        let v = (*dg_member(d, member)).vector_shape;
        let old = dg_imaging_member(d, member);
        let has_live = !old.is_null() && !(*old).vertices.is_null();
        let count = if has_live {
            (*old).vertex_count
        } else {
            u32::from((*v).vertex_count)
        };
        let source: *const f64 = if has_live {
            (*old).vertices
        } else {
            (*v).vertices
        };
        let src_h: *const f64 = if has_live {
            (*old).handles
        } else {
            (*v).handles
        };
        let src_hf: *const u8 = if has_live {
            (*old).handle_flags
        } else {
            (*v).handle_flags
        };
        let have_h = !src_h.is_null() && !src_hf.is_null();
        let points = c_malloc((count as usize) * 2 * core::mem::size_of::<f64>()) as *mut f64;
        let handles = if have_h {
            c_malloc((count as usize) * 4 * core::mem::size_of::<f64>()) as *mut f64
        } else {
            core::ptr::null_mut()
        };
        let hflags = if have_h {
            c_malloc(count as usize)
        } else {
            core::ptr::null_mut()
        };
        if points.is_null() || (have_h && (handles.is_null() || hflags.is_null())) {
            c_free(points as *mut u8);
            c_free(handles as *mut u8);
            c_free(hflags);
            lv_fail(
                (*d).values,
                c"vector color geometry allocation failed".as_ptr(),
            );
            return true;
        }
        core::ptr::copy_nonoverlapping(source, points, (count as usize) * 2);
        if !handles.is_null() && !hflags.is_null() {
            core::ptr::copy_nonoverlapping(src_h, handles, (count as usize) * 4);
            core::ptr::copy_nonoverlapping(src_hf, hflags, count as usize);
        }
        let mut stroke = if !old.is_null() && (*old).vector_colored {
            (*old).vector_stroke
        } else {
            (*v).stroke
        };
        let mut fill = if !old.is_null() && (*old).vector_colored {
            (*old).vector_fill
        } else {
            (*v).fill
        };
        if property == LN_STROKECOLOR {
            stroke = rgb;
        } else {
            fill = rgb;
        }
        imaging_vector_render(d, member, points, handles, hflags, count, stroke, fill)
    }
}

// ---------------------------------------------------------------------------
// Property accessors
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_get(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let ln = lv_name_id((*d).values, name);
        let otype = lv_type(owner);
        if otype == LV_MEMBER && imaging_vector_color_get(d, lv_id(owner) as u32, ln, out) {
            return true;
        }
        if otype == LV_MEMBER && ln == LN_VERTEXLIST {
            return imaging_vector_get(d, lv_id(owner) as u32, out);
        }
        if otype == LV_MEMBER && ln == LN_CENTERREGPOINT {
            let id = lv_id(owner) as u32;
            let live = dg_imaging_member(d, id);
            let m = dg_member(d, id);
            let centered = if !live.is_null() {
                (*live).image.reg_x == ((*live).image.width as i32) / 2
                    && (*live).image.reg_y == ((*live).image.height as i32) / 2
            } else {
                !m.is_null()
                    && i32::from((*m).reg_x) == i32::from((*m).width) / 2
                    && i32::from((*m).reg_y) == i32::from((*m).height) / 2
            };
            *out = lv_num(if centered { 1.0 } else { 0.0 });
            return true;
        }
        if otype == LV_MEMBER && (ln == LN_DEPTH || ln == LN_BITDEPTH) {
            let id = lv_id(owner) as u32;
            let live = dg_imaging_member(d, id);
            let m = dg_member(d, id);
            let depth = if !live.is_null() {
                (*live).image.depth
            } else if !m.is_null() && (*m).palette_count != 0 {
                8
            } else {
                32
            };
            *out = lv_num(f64::from(depth as i32));
            return true;
        }
        if otype == LV_MEMBER && ln == LN_USEALPHA {
            let id = lv_id(owner) as u32;
            let live = dg_imaging_member(d, id);
            let m = dg_member(d, id);
            let use_alpha = if !live.is_null() {
                (*live).image.use_alpha
            } else {
                !m.is_null() && (*m).palette_count == 0
            };
            *out = lv_num(if use_alpha { 1.0 } else { 0.0 });
            return true;
        }
        if otype == LV_MEMBER && (ln == LN_IMAGE || ln == LN_PICTURE) {
            *out = imaging_value(dg_imaging_read(d, lv_id(owner) as u32));
            return true;
        }
        let p = if otype == LV_IMAGE {
            imaging_resolve(d, owner)
        } else if otype == LV_MEMBER {
            let live = dg_imaging_member(d, lv_id(owner) as u32);
            if live.is_null() || !(*live).changed {
                return false;
            }
            live
        } else {
            return false;
        };
        if p.is_null() {
            return true;
        }
        if ln == LN_RECT {
            *out = lv_rect(
                (*d).values,
                0.0,
                0.0,
                f64::from((*p).image.width as i32),
                f64::from((*p).image.height as i32),
            );
        } else if ln == LN_WIDTH {
            *out = lv_num(f64::from((*p).image.width as i32));
        } else if ln == LN_HEIGHT {
            *out = lv_num(f64::from((*p).image.height as i32));
        } else if ln == LN_REGPOINT {
            *out = lv_point(
                (*d).values,
                f64::from((*p).image.reg_x),
                f64::from((*p).image.reg_y),
            );
        } else if ln == LN_USEALPHA {
            *out = lv_num(if (*p).image.use_alpha { 1.0 } else { 0.0 });
        } else if cstr_eq_ci(name, b"depth") || cstr_eq_ci(name, b"bitdepth") {
            *out = lv_num(f64::from((*p).image.depth as i32));
        } else if cstr_eq_ci(name, b"alphadepth") {
            *out = lv_num(if (*p).image.use_alpha { 8.0 } else { 0.0 });
        } else if cstr_eq_ci(name, b"palette") || ln == LN_PALETTEREF {
            *out = lv_symbol(
                (*d).values,
                if (*p).image.grayscale {
                    c"grayscale".as_ptr()
                } else {
                    c"systemwin".as_ptr()
                },
            );
        } else {
            return false;
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_set(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: lv_t,
) -> bool {
    unsafe {
        let ln = lv_name_id((*d).values, name);
        let otype = lv_type(owner);
        if otype == LV_MEMBER && imaging_vector_color_set(d, lv_id(owner) as u32, ln, value) {
            return true;
        }
        if ln == LN_VERTEXLIST && otype == LV_MEMBER {
            return imaging_vector_set(d, lv_id(owner) as u32, value);
        }
        if ln == LN_CENTERREGPOINT && otype == LV_MEMBER {
            if lv_truth((*d).values, value) {
                let p = dg_imaging_read(d, lv_id(owner) as u32);
                if !p.is_null() {
                    (*p).image.reg_x = ((*p).image.width as i32) / 2;
                    (*p).image.reg_y = ((*p).image.height as i32) / 2;
                    dg_imaging_changed(d, p);
                }
            }
            return true;
        }
        if ln == LN_REGPOINT && otype == LV_MEMBER {
            let p = dg_imaging_read(d, lv_id(owner) as u32);
            if !p.is_null() && lv_type(value) == LV_LIST && lv_count((*d).values, value) == 2 {
                (*p).image.reg_x = lv_integer((*d).values, lv_at((*d).values, value, 1));
                (*p).image.reg_y = lv_integer((*d).values, lv_at((*d).values, value, 2));
                dg_imaging_changed(d, p);
            } else if !p.is_null() {
                lv_fail((*d).values, c"invalid member registration point".as_ptr());
            }
            return true;
        }
        if ln == LN_USEALPHA && (otype == LV_MEMBER || otype == LV_IMAGE) {
            let p = imaging_resolve(d, owner);
            if !p.is_null() {
                (*p).image.use_alpha = lv_integer((*d).values, value) != 0;
                dg_imaging_changed(d, p);
            }
            return true;
        }
        if otype != LV_MEMBER || (ln != LN_IMAGE && ln != LN_PICTURE) {
            return false;
        }
        let source = imaging_resolve(d, value);
        if source.is_null() {
            return true;
        }
        let member = lv_id(owner) as u32;
        if (*source).owner == d && (*source).member == member {
            dg_imaging_changed(d, source);
            return true;
        }
        let p = dg_imaging_copy(
            d,
            source,
            0,
            0,
            (*source).image.width as c_int,
            (*source).image.height as c_int,
        );
        if p.is_null() {
            return true;
        }
        let old = dg_imaging_member(d, member);
        if !old.is_null() {
            (*old).member = 0;
        }
        (*p).member = member;
        dg_imaging_changed(d, p);
        true
    }
}

// ---------------------------------------------------------------------------
// Shape drawing & copyPixels
// ---------------------------------------------------------------------------

unsafe fn imaging_shape(
    d: *mut dg_runtime_t,
    p: *mut dg_image_entry_t,
    filled: bool,
    argc: u32,
    a: &[lv_t],
) -> bool {
    unsafe {
        let r = (*d).values;
        let mut rect = [0i32; 4];
        let mut color: lv_t;
        let mut options: lv_t = 0;
        if argc >= 3 && lv_type(a[1]) == LV_LIST && lv_count(r, a[1]) == 4 {
            if !imaging_rect(d, a[1], &mut rect) {
                return true;
            }
            color = a[2];
            if argc > 3 {
                options = a[3];
            }
        } else if argc >= 4
            && lv_type(a[1]) == LV_LIST
            && lv_type(a[2]) == LV_LIST
            && lv_count(r, a[1]) == 2
            && lv_count(r, a[2]) == 2
        {
            for i in 0..2 {
                rect[i] = lv_integer(r, lv_at(r, a[1], (i + 1) as u32));
                rect[i + 2] = lv_integer(r, lv_at(r, a[2], (i + 1) as u32));
            }
            color = a[3];
            if argc > 4 {
                options = a[4];
            }
        } else if argc == 6 || argc == 7 {
            for i in 0..4 {
                rect[i] = lv_integer(r, a[i + 1]);
            }
            color = a[5];
            if argc == 7 {
                options = a[6];
            }
        } else {
            lv_fail(r, c"invalid image drawing arguments".as_ptr());
            return true;
        }
        for &coord in &rect {
            if !(-65535..=65535).contains(&coord) {
                lv_fail(r, c"image coordinate range".as_ptr());
                return true;
            }
        }
        if lv_type(color) == LV_PROPLIST {
            options = color;
            color = imaging_option(d, options, c"color".as_ptr());
        }
        if color == 0 {
            color = lv_make(LV_COLOR, 0);
        }
        let shape_value = imaging_option(d, options, c"shapetype".as_ptr());
        let shape = if shape_value != 0 {
            lv_cstr(r, shape_value)
        } else if filled {
            c"rect".as_ptr()
        } else {
            c"line".as_ptr()
        };
        let line = cstr_eq_ci(shape, b"line");
        let oval = cstr_eq_ci(shape, b"oval");
        let rounded = cstr_eq_ci(shape, b"roundrect");
        if !line && !oval && !rounded && !cstr_eq_ci(shape, b"rect") {
            lv_fail(r, c"unsupported image shape".as_ptr());
            return true;
        }
        let size_value = imaging_option(d, options, c"linesize".as_ptr());
        let size = if size_value != 0 {
            lv_integer(r, size_value)
        } else {
            1
        };
        if !(0..=65535).contains(&size) {
            lv_fail(r, c"invalid image line size".as_ptr());
            return true;
        }
        let pixel = imaging_rgb(d, color);
        let l = rect[0].min(rect[2]);
        let t = rect[1].min(rect[3]);
        let rr = rect[0].max(rect[2]);
        let bb = rect[1].max(rect[3]);
        let cx = (f64::from(l) + f64::from(rr)) / 2.0;
        let cy = (f64::from(t) + f64::from(bb)) / 2.0;
        let rx = (f64::from(rr) - f64::from(l)) / 2.0;
        let ry = (f64::from(bb) - f64::from(t)) / 2.0;
        let minx = (if line { l - size } else { l }).max(0);
        let miny = (if line { t - size } else { t }).max(0);
        let maxx = (if line { rr + size + 1 } else { rr }).min((*p).image.width as i32);
        let maxy = (if line { bb + size + 1 } else { bb }).min((*p).image.height as i32);
        let dx = f64::from(rect[2]) - f64::from(rect[0]);
        let dy = f64::from(rect[3]) - f64::from(rect[1]);
        let length2 = dx * dx + dy * dy;
        let size_f = f64::from(size);
        for y in miny..maxy {
            for x in minx..maxx {
                let mut include = true;
                if line {
                    if size == 0 {
                        continue;
                    }
                    let mut u = if length2 != 0.0 {
                        (f64::from(x - rect[0]) * dx + f64::from(y - rect[1]) * dy) / length2
                    } else {
                        0.0
                    };
                    if u < 0.0 {
                        u = 0.0;
                    }
                    if u > 1.0 {
                        u = 1.0;
                    }
                    let ex = f64::from(x - rect[0]) - u * dx;
                    let ey = f64::from(y - rect[1]) - u * dy;
                    include = ex * ex + ey * ey <= size_f * size_f / 4.0;
                } else if oval {
                    let ex = f64::from(x) + 0.5 - cx;
                    let ey = f64::from(y) + 0.5 - cy;
                    include =
                        rx > 0.0 && ry > 0.0 && ex * ex / (rx * rx) + ey * ey / (ry * ry) <= 1.0;
                    if include && !filled && rx > size_f && ry > size_f {
                        include = ex * ex / ((rx - size_f) * (rx - size_f))
                            + ey * ey / ((ry - size_f) * (ry - size_f))
                            >= 1.0;
                    }
                } else if rounded {
                    let radius = 8.0f64.min(rx.min(ry));
                    let ex = 0.0f64.max((f64::from(x) + 0.5 - cx).abs() - rx + radius);
                    let ey = 0.0f64.max((f64::from(y) + 0.5 - cy).abs() - ry + radius);
                    include = ex * ex + ey * ey <= radius * radius;
                    if include
                        && !filled
                        && x >= l + size
                        && x < rr - size
                        && y >= t + size
                        && y < bb - size
                    {
                        let inner = 0.0f64.max(radius - size_f);
                        include = ex * ex + ey * ey > inner * inner;
                    }
                } else if !filled {
                    include = x < l + size || x >= rr - size || y < t + size || y >= bb - size;
                }
                if include {
                    imaging_put(p, x, y, pixel);
                }
            }
        }
        dg_imaging_changed(d, p);
        true
    }
}

unsafe fn imaging_ink(d: *mut dg_runtime_t, value: lv_t) -> u32 {
    unsafe {
        if value == 0 || lv_type(value) == LV_NUMBER {
            return if value != 0 {
                lv_integer((*d).values, value) as u32
            } else {
                0
            };
        }
        const NAMES: [&[u8]; 10] = [
            b"copy",
            b"transparent",
            b"reverse",
            b"ghost",
            b"notcopy",
            b"nottransparent",
            b"notreverse",
            b"notghost",
            b"matte",
            b"mask",
        ];
        let name = lv_cstr((*d).values, value);
        for (i, &cand) in NAMES.iter().enumerate() {
            if cstr_eq_ci(name, cand) {
                return i as u32;
            }
        }
        const MODERN: [&[u8]; 11] = [
            b"blend",
            b"addpin",
            b"add",
            b"subtractpin",
            b"backgroundtransparent",
            b"light",
            b"subtract",
            b"dark",
            b"lighten",
            b"darken",
            b"blendtransparent",
        ];
        for (i, &cand) in MODERN.iter().enumerate() {
            if cstr_eq_ci(name, cand) {
                return (i as u32) + 32;
            }
        }
        lv_fail((*d).values, c"unsupported image ink".as_ptr());
        255
    }
}

#[inline]
fn imaging_over(
    source: u32,
    destination: u32,
    alpha: u32,
    dest_alpha: u32,
    ink: u32,
) -> u32 {
    if ink == 0 {
        if alpha == 255 {
            return source | 0xff00_0000;
        }
        if dest_alpha == 255 {
            return dg_rgba_blend_opaque(destination, source, alpha);
        }
    }
    let out_alpha = alpha + dg_div255(dest_alpha * (255 - alpha) + 127);
    let mut out = out_alpha << 24;
    if out_alpha == 0 {
        return source & 0xffffff;
    }
    if dest_alpha == 255 {
        for shift in [0u32, 8, 16] {
            let s = dg_ink_channel((source >> shift) & 255, (destination >> shift) & 255, ink);
            let dest = (destination >> shift) & 255;
            let value = dg_div255(s * alpha + dest * (255 - alpha) + 127);
            out |= value << shift;
        }
        return out;
    }
    for shift in [0u32, 8, 16] {
        let s = dg_ink_channel((source >> shift) & 255, (destination >> shift) & 255, ink);
        let dest = (destination >> shift) & 255;
        let value =
            (s * alpha * 255 + dest * dest_alpha * (255 - alpha) + out_alpha * 127)
                / (out_alpha * 255);
        out |= value << shift;
    }
    out
}

unsafe fn imaging_pixels(
    d: *mut dg_runtime_t,
    dest: *mut dg_image_entry_t,
    argc: u32,
    a: &[lv_t],
) -> bool {
    unsafe {
        let r = (*d).values;
        if argc != 4 && argc != 5 {
            lv_fail(r, c"invalid copyPixels arguments".as_ptr());
            return true;
        }
        let source = imaging_resolve(d, a[1]);
        if source.is_null() {
            return true;
        }
        let mut src = [0i32; 4];
        let mut rect = [0i32; 4];
        let mut quad = [0.0f32; 8];
        let mut is_quad = false;
        if !imaging_rect(d, a[3], &mut src) {
            return true;
        }
        if lv_type(a[2]) == LV_LIST
            && lv_count(r, a[2]) == 4
            && lv_type(lv_at(r, a[2], 1)) == LV_LIST
        {
            is_quad = true;
            for i in 0..4 {
                let pt = lv_at(r, a[2], (i + 1) as u32);
                for j in 0..2 {
                    quad[i * 2 + j] = lv_number(r, lv_at(r, pt, (j + 1) as u32)) as f32;
                }
            }
            for &q in &quad {
                if !q.is_finite() || !(-65535.0..=65535.0).contains(&q) {
                    lv_fail(r, c"invalid image quad coordinate".as_ptr());
                    return true;
                }
            }
            rect[0] = quad[0] as i32;
            rect[2] = rect[0];
            rect[1] = quad[1] as i32;
            rect[3] = rect[1];
            for i in 1..4 {
                if quad[i * 2] < rect[0] as f32 {
                    rect[0] = quad[i * 2].floor() as i32;
                }
                if quad[i * 2] > rect[2] as f32 {
                    rect[2] = quad[i * 2].ceil() as i32;
                }
                if quad[i * 2 + 1] < rect[1] as f32 {
                    rect[1] = quad[i * 2 + 1].floor() as i32;
                }
                if quad[i * 2 + 1] > rect[3] as f32 {
                    rect[3] = quad[i * 2 + 1].ceil() as i32;
                }
            }
        } else if !imaging_rect(d, a[2], &mut rect) {
            return true;
        }
        let options = if argc == 5 { a[4] } else { 0 };
        let ink = imaging_ink(d, imaging_option(d, options, c"ink".as_ptr()));
        if ink > 42 || (ink > 9 && ink < 32) {
            lv_fail(r, c"unsupported image ink".as_ptr());
            return true;
        }
        let mut blend = imaging_option(d, options, c"blendlevel".as_ptr());
        let mut alpha = if blend != 0 {
            lv_integer(r, blend)
        } else {
            255
        };
        if blend == 0 {
            blend = imaging_option(d, options, c"blend".as_ptr());
            if blend != 0 {
                alpha = ((i64::from(lv_integer(r, blend)) * 255) / 100) as i32;
            }
        }
        alpha = alpha.clamp(0, 255);
        let back = imaging_option(d, options, c"bgcolor".as_ptr());
        let fore = imaging_option(d, options, c"color".as_ptr());
        let background = if back != 0 {
            imaging_rgb(d, back) & 0xffffff
        } else {
            0xffffff
        };
        let foreground = if fore != 0 {
            imaging_rgb(d, fore) & 0xffffff
        } else {
            0
        };
        let mut mask: *mut dg_image_entry_t = core::ptr::null_mut();
        let mask_value = imaging_option(d, options, c"maskimage".as_ptr());
        if mask_value != 0 && !(*source).image.use_alpha {
            mask = imaging_resolve(d, mask_value);
        }
        if mask_value != 0 && !(*source).image.use_alpha && mask.is_null() {
            return true;
        }
        let mut mx = 0i32;
        let mut my = 0i32;
        let offset = imaging_option(d, options, c"maskoffset".as_ptr());
        if offset != 0 {
            mx = lv_integer(r, lv_at(r, offset, 1));
            my = lv_integer(r, lv_at(r, offset, 2));
        }
        let mut scratch: *mut u32 = core::ptr::null_mut();
        let mut pixels: *const u32 = (*source).image.pixels;
        if source == dest && (*source).image.width != 0 && (*source).image.height != 0 {
            let count = ((*source).image.width as usize) * ((*source).image.height as usize);
            scratch = c_malloc(count * 4) as *mut u32;
            if scratch.is_null() {
                lv_fail(r, c"copyPixels overlap allocation failed".as_ptr());
                return true;
            }
            core::ptr::copy_nonoverlapping(pixels, scratch, count);
            pixels = scratch;
        }
        let l = rect[0].min(rect[2]).max(0);
        let rr = rect[0].max(rect[2]).min((*dest).image.width as i32);
        let t = rect[1].min(rect[3]).max(0);
        let bb = rect[1].max(rect[3]).min((*dest).image.height as i32);
        let mut sx_stack = [0i32; 1024];
        let mut sx_heap: *mut i32 = core::ptr::null_mut();
        let mut sx_map: *mut i32 = core::ptr::null_mut();
        let box_w = (rect[2] - rect[0]) as f32;
        let box_h = (rect[3] - rect[1]) as f32;
        let src_w = (src[2] - src[0]) as f32;
        let src_h = (src[3] - src[1]) as f32;
        if !is_quad && rr > l && rect[2] != rect[0] && rect[3] != rect[1] {
            let span = (rr - l) as usize;
            if span <= 1024 {
                sx_map = sx_stack.as_mut_ptr();
            } else {
                sx_heap = c_malloc(span * core::mem::size_of::<i32>()) as *mut i32;
                sx_map = sx_heap;
            }
            if !sx_map.is_null() {
                for x in l..rr {
                    let u = (x as f32 + 0.5 - rect[0] as f32) / box_w;
                    let sx = (src[0] as f32 + u * src_w).floor() as i32;
                    *sx_map.add((x - l) as usize) =
                        if sx >= 0 && (sx as u32) < (*source).image.width {
                            sx
                        } else {
                            -1
                        };
                }
            }
        }
        let src_width = (*source).image.width;
        let src_height = (*source).image.height;
        let dst_width = (*dest).image.width as usize;
        for y in t..bb {
            let mut row_sy = -1i32;
            if !sx_map.is_null() {
                let v = (y as f32 + 0.5 - rect[1] as f32) / box_h;
                row_sy = (src[1] as f32 + v * src_h).floor() as i32;
                if row_sy < 0 || (row_sy as u32) >= src_height {
                    continue;
                }
            }
            for x in l..rr {
                let sx: i32;
                let sy: i32;
                if !sx_map.is_null() {
                    sx = *sx_map.add((x - l) as usize);
                    if sx < 0 {
                        continue;
                    }
                    sy = row_sy;
                } else {
                    let mut u = 0.0f32;
                    let mut v = 0.0f32;
                    if is_quad {
                        if !dg_quad_uv(quad.as_ptr(), x as f32 + 0.5, y as f32 + 0.5, &mut u, &mut v)
                        {
                            continue;
                        }
                    } else {
                        u = (x as f32 + 0.5 - rect[0] as f32) / box_w;
                        v = (y as f32 + 0.5 - rect[1] as f32) / box_h;
                    }
                    sx = (src[0] as f32 + u * src_w).floor() as i32;
                    sy = (src[1] as f32 + v * src_h).floor() as i32;
                    if sx < 0 || sy < 0 || (sx as u32) >= src_width || (sy as u32) >= src_height {
                        continue;
                    }
                }
                let mut pixel = *pixels.add((sy as usize) * (src_width as usize) + (sx as usize));
                let mut coverage = if (*source).image.use_alpha {
                    pixel >> 24
                } else {
                    255
                };
                if !mask.is_null() {
                    let xx = sx - mx;
                    let yy = sy - my;
                    coverage = if xx >= 0
                        && yy >= 0
                        && (xx as u32) < (*mask).image.width
                        && (yy as u32) < (*mask).image.height
                    {
                        let mpx = *(*mask)
                            .image
                            .pixels
                            .add((yy as usize) * ((*mask).image.width as usize) + (xx as usize));
                        255 - imaging_gray(mpx)
                    } else {
                        0
                    };
                }
                if alpha == 255 && (ink == 36 || ink == 42) && (pixel & 0xffffff) == background {
                    coverage = 0;
                }
                if (*source).image.depth == 1 && (fore != 0 || back != 0) {
                    pixel = if (pixel & 0xffffff) != 0 {
                        background
                    } else {
                        foreground
                    };
                }
                if alpha == 255 && (ink == 40 || ink == 41) {
                    let mut tinted = pixel & 0xff00_0000;
                    for shift in [0u32, 8, 16] {
                        let ch = if ink == 40 {
                            dg_ink_lighten_channel(
                                (pixel >> shift) & 255,
                                (foreground >> shift) & 255,
                                (background >> shift) & 255,
                            )
                        } else {
                            dg_ink_tint_channel(
                                (pixel >> shift) & 255,
                                (foreground >> shift) & 255,
                                (background >> shift) & 255,
                            )
                        };
                        tinted |= ch << shift;
                    }
                    pixel = tinted;
                }
                if coverage == 0 || alpha == 0 {
                    continue;
                }
                let at = (y as usize) * dst_width + (x as usize);
                let old = *(*dest).image.pixels.add(at);
                let mut operation = ink;
                if alpha < 255 {
                    let a_u = alpha as u32;
                    let weight = a_u + (a_u >> 7);
                    let colored = (pixel & background) | ((!pixel) & foreground);
                    let mut mixed = pixel & 0xff00_0000;
                    for shift in [0u32, 8, 16] {
                        let c = (colored >> shift) & 255;
                        let o = (old >> shift) & 255;
                        mixed |= ((c * weight + o * (256 - weight)) >> 8) << shift;
                    }
                    pixel = mixed;
                    operation = 0;
                }
                *(*dest).image.pixels.add(at) = imaging_quantize(
                    &(*dest).image,
                    imaging_over(
                        pixel,
                        old,
                        coverage,
                        if (*dest).image.use_alpha {
                            old >> 24
                        } else {
                            255
                        },
                        operation,
                    ),
                );
            }
        }
        c_free(sx_heap as *mut u8);
        c_free(scratch as *mut u8);
        dg_imaging_changed(d, dest);
        true
    }
}

// ---------------------------------------------------------------------------
// Method & constructor dispatch
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_imaging_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if ln == LN_IMAGE
            && (2..=5).contains(&argc)
            && lv_type(args[0]) != LV_IMAGE
            && lv_type(args[0]) != LV_MEMBER
        {
            let depth = if argc >= 3 {
                lv_integer(r, args[2]) as u32
            } else {
                32
            };
            let p = dg_imaging_new(d, lv_integer(r, args[0]), lv_integer(r, args[1]), depth);
            if !p.is_null() {
                if argc >= 4 && lv_type(args[3]) == LV_NUMBER && depth == 32 {
                    let alpha = lv_integer(r, args[3]);
                    if alpha != 0 && alpha != 8 {
                        lv_fail(r, c"invalid image alpha depth".as_ptr());
                        return true;
                    }
                    (*p).image.use_alpha = alpha == 8;
                }
                let palette = if argc >= 5 {
                    args[4]
                } else if argc >= 4 {
                    args[3]
                } else {
                    0
                };
                (*p).image.grayscale =
                    lv_type(palette) == LV_SYMBOL && cstr_eq_ci(lv_cstr(r, palette), b"grayscale");
            }
            *out = imaging_value(p);
            return true;
        }
        if (3..=5).contains(&argc) && lv_type(args[0]) == LV_MEMBER && ln == LN_ADDVERTEX {
            let member = lv_id(args[0]) as u32;
            let m = dg_member(d, member);
            if m.is_null() || (*m).source_xtra != 2 || (*m).vector_shape.is_null() {
                lv_fail(r, c"addVertex requires a vector shape member".as_ptr());
                return true;
            }
            let v = (*m).vector_shape;
            let old = dg_imaging_member(d, member);
            let has_live = !old.is_null() && !(*old).vertices.is_null();
            let count = if has_live {
                (*old).vertex_count
            } else {
                u32::from((*v).vertex_count)
            };
            if count >= 1024 {
                lv_fail(r, c"vector vertexList capacity exceeded".as_ptr());
                return true;
            }
            let mut vx = 0.0;
            let mut vy = 0.0;
            let mut h1x = 0.0;
            let mut h1y = 0.0;
            let mut h2x = 0.0;
            let mut h2y = 0.0;
            if !imaging_parse_point(d, args[2], &mut vx, &mut vy) {
                lv_fail(r, c"invalid vector vertex coordinate".as_ptr());
                return true;
            }
            let mut new_flag = 0u8;
            if argc >= 4 && lv_type(args[3]) != LV_VOID {
                if !imaging_parse_point(d, args[3], &mut h1x, &mut h1y) {
                    lv_fail(r, c"invalid vector handle1 coordinate".as_ptr());
                    return true;
                }
                new_flag |= 1;
            }
            if argc >= 5 && lv_type(args[4]) != LV_VOID {
                if !imaging_parse_point(d, args[4], &mut h2x, &mut h2y) {
                    lv_fail(r, c"invalid vector handle2 coordinate".as_ptr());
                    return true;
                }
                new_flag |= 2;
            }
            let raw_idx = lv_integer(r, args[1]);
            let insert = if raw_idx <= 1 {
                0u32
            } else {
                ((raw_idx - 1) as u32).min(count)
            };
            let src_pts: *const f64 = if has_live {
                (*old).vertices
            } else {
                (*v).vertices
            };
            let src_h: *const f64 = if has_live {
                (*old).handles
            } else {
                (*v).handles
            };
            let src_hf: *const u8 = if has_live {
                (*old).handle_flags
            } else {
                (*v).handle_flags
            };
            let keep_handles = (!src_h.is_null() && !src_hf.is_null()) || new_flag != 0;
            let next_count = count + 1;
            let points =
                c_malloc((next_count as usize) * 2 * core::mem::size_of::<f64>()) as *mut f64;
            let handles = if keep_handles {
                c_calloc((next_count as usize) * 4, core::mem::size_of::<f64>()) as *mut f64
            } else {
                core::ptr::null_mut()
            };
            let hflags = if keep_handles {
                c_calloc(next_count as usize, 1)
            } else {
                core::ptr::null_mut()
            };
            if points.is_null() || (keep_handles && (handles.is_null() || hflags.is_null())) {
                c_free(points as *mut u8);
                c_free(handles as *mut u8);
                c_free(hflags);
                lv_fail(r, c"vector vertex allocation failed".as_ptr());
                return true;
            }
            let ins = insert as usize;
            let cnt = count as usize;
            if ins > 0 && !src_pts.is_null() {
                core::ptr::copy_nonoverlapping(src_pts, points, ins * 2);
            }
            *points.add(ins * 2) = vx;
            *points.add(ins * 2 + 1) = vy;
            if ins < cnt && !src_pts.is_null() {
                core::ptr::copy_nonoverlapping(
                    src_pts.add(ins * 2),
                    points.add((ins + 1) * 2),
                    (cnt - ins) * 2,
                );
            }
            if keep_handles {
                if !src_h.is_null() && !src_hf.is_null() {
                    if ins > 0 {
                        core::ptr::copy_nonoverlapping(src_h, handles, ins * 4);
                        core::ptr::copy_nonoverlapping(src_hf, hflags, ins);
                    }
                    if ins < cnt {
                        core::ptr::copy_nonoverlapping(
                            src_h.add(ins * 4),
                            handles.add((ins + 1) * 4),
                            (cnt - ins) * 4,
                        );
                        core::ptr::copy_nonoverlapping(
                            src_hf.add(ins),
                            hflags.add(ins + 1),
                            cnt - ins,
                        );
                    }
                }
                *handles.add(ins * 4) = h1x;
                *handles.add(ins * 4 + 1) = h1y;
                *handles.add(ins * 4 + 2) = h2x;
                *handles.add(ins * 4 + 3) = h2y;
                *hflags.add(ins) = new_flag;
            }
            let stroke = if !old.is_null() && (*old).vector_colored {
                (*old).vector_stroke
            } else {
                (*v).stroke
            };
            let fill = if !old.is_null() && (*old).vector_colored {
                (*old).vector_fill
            } else {
                (*v).fill
            };
            imaging_vector_render(d, member, points, handles, hflags, next_count, stroke, fill);
            *out = lv_num(1.0);
            return true;
        }
        if argc == 1 && lv_type(args[0]) == LV_MEMBER && ln == LN_COPYTOCLIPBOARD {
            (*d).clipboard_member = lv_id(args[0]) as u32;
            *out = lv_num(1.0);
            return true;
        }
        if argc == 1 && lv_type(args[0]) == LV_MEMBER && ln == LN_PASTECLIPBOARDINTO {
            if (*d).clipboard_member != 0 {
                let src_m = dg_member(d, (*d).clipboard_member);
                let dst_id = lv_id(args[0]) as u32;
                if !src_m.is_null() && ((*src_m).type_ == 3 || (*src_m).type_ == 7) {
                    let txt = lv_get(
                        r,
                        core::ptr::null_mut(),
                        c"text".as_ptr(),
                        lv_make(LV_MEMBER, (*d).clipboard_member as i32),
                    );
                    lv_set(r, core::ptr::null_mut(), c"text".as_ptr(), args[0], txt);
                } else {
                    let src_im = dg_imaging_read(d, (*d).clipboard_member);
                    if !src_im.is_null() {
                        let copy = dg_imaging_copy(
                            d,
                            src_im,
                            0,
                            0,
                            (*src_im).image.width as c_int,
                            (*src_im).image.height as c_int,
                        );
                        if !copy.is_null() {
                            let old = dg_imaging_member(d, dst_id);
                            if !old.is_null() {
                                (*old).member = 0;
                            }
                            (*copy).member = dst_id;
                            dg_imaging_changed(d, copy);
                        }
                    }
                }
            }
            *out = lv_num(1.0);
            return true;
        }
        if argc == 2 && lv_type(args[0]) == LV_MEMBER && ln == LN_CROP {
            let member = lv_id(args[0]) as u32;
            let src = dg_imaging_read(d, member);
            if src.is_null() {
                return true;
            }
            let mut rect = [0i32; 4];
            if !imaging_rect(d, args[1], &mut rect) {
                return true;
            }
            let p = dg_imaging_copy(d, src, rect[0], rect[1], rect[2], rect[3]);
            if p.is_null() {
                return true;
            }
            let old = dg_imaging_member(d, member);
            if !old.is_null() {
                (*old).member = 0;
            }
            (*p).member = member;
            dg_imaging_changed(d, p);
            *out = lv_num(1.0);
            return true;
        }
        if (argc == 1 || argc == 2) && lv_type(args[0]) == LV_MEMBER && ln == LN_DUPLICATE {
            let src_id = lv_id(args[0]) as u32;
            let mut file = dg_id_file(src_id);
            let mut cast = dg_id_cast(src_id);
            let mut number: u32 = 0;
            if argc == 2 {
                if lv_type(args[1]) == LV_MEMBER {
                    let tid = lv_id(args[1]) as u32;
                    file = dg_id_file(tid);
                    cast = dg_id_cast(tid);
                    number = tid & 65535;
                } else {
                    let n = lv_integer(r, args[1]);
                    if !(1..=65535).contains(&n) {
                        lv_fail(r, c"invalid duplicate member number".as_ptr());
                        return true;
                    }
                    number = n as u32;
                }
            } else {
                let movie = dg_loaded(d, file);
                if !movie.is_null() {
                    let mv = &*movie;
                    for i in 0..mv.member_count as usize {
                        let m = &*mv.members.add(i);
                        if u32::from(m.cast) == cast && number < u32::from(m.number) && !dg_member(d, m.id).is_null() {
                            number = u32::from(m.number);
                        }
                    }
                }
                for i in 0..(*d).dynamic_count as usize {
                    let dm = &(*d).dynamic_members[i].member;
                    if dm.type_ != 0
                        && dg_id_file(dm.id) == file
                        && u32::from(dm.cast) == cast
                        && number < u32::from(dm.number)
                    {
                        number = u32::from(dm.number);
                    }
                }
                number += 1;
            }
            if !(1..=65535).contains(&number) {
                lv_fail(r, c"invalid duplicate member number".as_ptr());
                return true;
            }
            let target_id = dg_id(file, cast, number);
            if src_id == target_id {
                *out = lv_num(f64::from(number));
                return true;
            }
            // Finish reading and copying before replacing any destination.
            let src_m = dg_member(d, src_id);
            let src_img = dg_imaging_read(d, src_id);
            if src_img.is_null() {
                return true;
            }
            let copy = dg_imaging_copy(
                d, src_img, 0, 0, (*src_img).image.width as c_int, (*src_img).image.height as c_int,
            );
            if copy.is_null() {
                return true;
            }
            let Some(slot) = super::d6::member_slot(d, target_id) else {
                lv_fail(r, c"dynamic member capacity exceeded".as_ptr());
                return true;
            };
            (*d).dynamic_members[slot].name[0] = 0;
            if !src_m.is_null() && !(*src_m).name.is_null() && *(*src_m).name != 0 {
                write_c_buf(&mut (*d).dynamic_members[slot].name, cstr_bytes((*src_m).name));
            }
            let name_ptr = (*d).dynamic_members[slot].name.as_ptr();
            let dst_m = &mut (*d).dynamic_members[slot].member as *mut dg_member_t;
            core::ptr::write_bytes(dst_m, 0, 1);
            (*dst_m).id = target_id;
            (*dst_m).number = number as u16;
            (*dst_m).cast = cast as u16;
            (*dst_m).type_ = if !src_m.is_null() && (*src_m).type_ != 0 {
                (*src_m).type_
            } else {
                1
            };
            (*dst_m).name = name_ptr;
            (*dst_m).width = if !src_m.is_null() { (*src_m).width } else { 0 };
            (*dst_m).height = if !src_m.is_null() { (*src_m).height } else { 0 };
            (*dst_m).reg_x = if !src_m.is_null() { (*src_m).reg_x } else { 0 };
            (*dst_m).reg_y = if !src_m.is_null() { (*src_m).reg_y } else { 0 };
            (*dst_m).text = c"".as_ptr();
            (*dst_m).asset = c"".as_ptr();
            dg_cast_images_erase(d, target_id);
            (*copy).image.reg_x = (*src_img).image.reg_x;
            (*copy).image.reg_y = (*src_img).image.reg_y;
            (*copy).member = target_id;
            dg_imaging_changed(d, copy);
            *out = lv_num(f64::from(number as i32));
            return true;
        }
        if argc == 0 || lv_type(args[0]) != LV_IMAGE {
            return false;
        }
        let mask_op = cstr_eq_ci(name, b"createmask");
        let matte_op = cstr_eq_ci(name, b"creatematte");
        if !matches!(
            ln,
            LN_DUPLICATE
                | LN_CROP
                | LN_GETPIXEL
                | LN_SETPIXEL
                | LN_FILL
                | LN_DRAW
                | LN_COPYPIXELS
                | LN_SETALPHA
                | LN_EXTRACTALPHA
                | LN_FLOODFILL
                | LN_TRIMWHITESPACE
        ) && !mask_op
            && !matte_op
        {
            return false;
        }
        let p = imaging_resolve(d, args[0]);
        if p.is_null() {
            return true;
        }
        *out = lv_num(1.0);
        if (ln == LN_DUPLICATE && argc == 1) || (ln == LN_CROP && (argc == 2 || argc == 3)) {
            let mut rect = [0i32, 0, (*p).image.width as i32, (*p).image.height as i32];
            if ln == LN_CROP {
                if argc == 2 {
                    if !imaging_rect(d, args[1], &mut rect) {
                        return true;
                    }
                } else if lv_type(args[1]) == LV_LIST
                    && lv_count(r, args[1]) == 2
                    && lv_type(args[2]) == LV_LIST
                    && lv_count(r, args[2]) == 2
                {
                    for i in 0..2 {
                        rect[i] = lv_integer(r, lv_at(r, args[1], (i + 1) as u32));
                        rect[i + 2] = lv_integer(r, lv_at(r, args[2], (i + 1) as u32));
                    }
                } else {
                    lv_fail(r, c"invalid image crop points".as_ptr());
                    return true;
                }
            }
            *out = imaging_value(dg_imaging_copy(d, p, rect[0], rect[1], rect[2], rect[3]));
            return true;
        }
        if ln == LN_GETPIXEL || ln == LN_SETPIXEL {
            let set = ln == LN_SETPIXEL;
            let x: i32;
            let y: i32;
            let used: u32;
            if argc >= 2 && lv_type(args[1]) == LV_LIST && lv_count(r, args[1]) == 2 {
                x = lv_integer(r, lv_at(r, args[1], 1));
                y = lv_integer(r, lv_at(r, args[1], 2));
                used = 2;
            } else if argc >= 3 {
                x = lv_integer(r, args[1]);
                y = lv_integer(r, args[2]);
                used = 3;
            } else {
                lv_fail(r, c"invalid image pixel coordinates".as_ptr());
                return true;
            }
            if (set && argc != used + 1) || (!set && argc != used && argc != used + 1) {
                lv_fail(r, c"invalid image pixel arguments".as_ptr());
                return true;
            }
            if set {
                imaging_put(p, x, y, imaging_rgb(d, args[used as usize]));
                dg_imaging_changed(d, p);
            } else {
                if x < 0
                    || y < 0
                    || (x as u32) >= (*p).image.width
                    || (y as u32) >= (*p).image.height
                {
                    *out = 0;
                    return true;
                }
                let pixel = *(*p)
                    .image
                    .pixels
                    .add((y as usize) * ((*p).image.width as usize) + (x as usize));
                let mut rgb = ((pixel & 255) << 16) | (pixel & 0xff00) | ((pixel >> 16) & 255);
                let index = imaging_pixel_index(d, p, rgb);
                if argc > used && cstr_eq_ci(lv_cstr(r, args[used as usize]), b"integer") {
                    if let Some(index) = index {
                        rgb = u32::from(index);
                    } else if (*p).image.depth <= 8 && (*p).image.grayscale {
                        rgb = 255 - imaging_gray(pixel);
                    } else if (*p).image.depth == 1 {
                        rgb = u32::from(imaging_gray(pixel) < 128);
                    } else if (*p).image.depth == 32 {
                        rgb |= (255 - (pixel >> 24)) << 24;
                    }
                    *out = lv_num(f64::from(rgb as i32));
                } else {
                    let packed = match index {
                        Some(i) => lv_indexed_color(rgb, i),
                        None => lv_make(LV_COLOR, rgb as i32),
                    };
                    *out = crate::lingo::color_value(r, packed);
                }
            }
            return true;
        }
        if (ln == LN_EXTRACTALPHA && argc == 1) || mask_op || matte_op {
            if (ln == LN_EXTRACTALPHA && (*p).image.depth != 32) || argc > 2 {
                *out = 0;
                return true;
            }
            let alpha = dg_imaging_new(
                d,
                (*p).image.width as c_int,
                (*p).image.height as c_int,
                8,
            );
            if alpha.is_null() {
                return true;
            }
            (*alpha).image.grayscale = true;
            let threshold = if argc == 2 {
                lv_integer(r, args[1]) as u32
            } else {
                0
            };
            let n = ((*p).image.width as usize) * ((*p).image.height as usize);
            for i in 0..n {
                let px = *(*p).image.pixels.add(i);
                let gray = if mask_op {
                    imaging_gray(px)
                } else if matte_op && !(*p).image.use_alpha {
                    if (px & 0xffffff) == 0xffffff { 255 } else { 0 }
                } else {
                    let coverage = px >> 24;
                    if matte_op && coverage <= threshold {
                        255
                    } else {
                        255 - coverage
                    }
                };
                *(*alpha).image.pixels.add(i) = 0xff00_0000 | (gray * 0x0101_01);
            }
            *out = imaging_value(alpha);
            return true;
        }
        if ln == LN_SETALPHA && argc == 2 {
            if (*p).image.depth != 32 {
                *out = lv_num(0.0);
                return true;
            }
            let mut alpha: *mut dg_image_entry_t = core::ptr::null_mut();
            let mut scalar = 0i32;
            if lv_type(args[1]) == LV_IMAGE {
                alpha = imaging_resolve(d, args[1]);
                if alpha.is_null() {
                    return true;
                }
                if (*alpha).image.depth != 8
                    || (*alpha).image.width != (*p).image.width
                    || (*alpha).image.height != (*p).image.height
                {
                    *out = lv_num(0.0);
                    return true;
                }
            } else {
                scalar = lv_integer(r, args[1]);
                if !(0..=255).contains(&scalar) {
                    *out = lv_num(0.0);
                    return true;
                }
            }
            let n = ((*p).image.width as usize) * ((*p).image.height as usize);
            for i in 0..n {
                let coverage = if !alpha.is_null() {
                    255 - imaging_gray(*(*alpha).image.pixels.add(i))
                } else {
                    scalar as u32
                };
                let dst_px = (*p).image.pixels.add(i);
                *dst_px = (*dst_px & 0xffffff) | (coverage << 24);
            }
            dg_imaging_changed(d, p);
            return true;
        }
        if ln == LN_FLOODFILL && (argc == 3 || argc == 4) {
            let sx: i32;
            let sy: i32;
            let color_val: lv_t;
            if argc == 3 && lv_type(args[1]) == LV_LIST && lv_count(r, args[1]) == 2 {
                sx = lv_integer(r, lv_at(r, args[1], 1));
                sy = lv_integer(r, lv_at(r, args[1], 2));
                color_val = args[2];
            } else if argc == 4 {
                sx = lv_integer(r, args[1]);
                sy = lv_integer(r, args[2]);
                color_val = args[3];
            } else {
                lv_fail(r, c"invalid floodFill arguments".as_ptr());
                return true;
            }
            let w = (*p).image.width as usize;
            let h = (*p).image.height as usize;
            if sx < 0 || sy < 0 || (sx as usize) >= w || (sy as usize) >= h {
                *out = lv_num(0.0);
                return true;
            }
            let fill_px = imaging_quantize(&(*p).image, imaging_rgb(d, color_val));
            let start = (sy as usize) * w + (sx as usize);
            let pixels = (*p).image.pixels;
            let seed = *pixels.add(start);
            if seed == fill_px {
                *out = lv_num(1.0);
                return true;
            }
            let count = w * h;
            let queue = c_malloc(count * core::mem::size_of::<u32>()) as *mut u32;
            if queue.is_null() {
                lv_fail(r, c"floodFill queue allocation failed".as_ptr());
                return true;
            }
            let mut head = 0usize;
            let mut tail = 0usize;
            *pixels.add(start) = fill_px;
            *queue.add(tail) = start as u32;
            tail += 1;
            while head < tail {
                let at = *queue.add(head) as usize;
                head += 1;
                let cx = at % w;
                let cy = at / w;
                if cx > 0 && *pixels.add(at - 1) == seed {
                    *pixels.add(at - 1) = fill_px;
                    *queue.add(tail) = (at - 1) as u32;
                    tail += 1;
                }
                if cx + 1 < w && *pixels.add(at + 1) == seed {
                    *pixels.add(at + 1) = fill_px;
                    *queue.add(tail) = (at + 1) as u32;
                    tail += 1;
                }
                if cy > 0 && *pixels.add(at - w) == seed {
                    *pixels.add(at - w) = fill_px;
                    *queue.add(tail) = (at - w) as u32;
                    tail += 1;
                }
                if cy + 1 < h && *pixels.add(at + w) == seed {
                    *pixels.add(at + w) = fill_px;
                    *queue.add(tail) = (at + w) as u32;
                    tail += 1;
                }
            }
            c_free(queue as *mut u8);
            dg_imaging_changed(d, p);
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_TRIMWHITESPACE && argc == 1 {
            let w = (*p).image.width;
            let h = (*p).image.height;
            let mut min_x = w;
            let mut min_y = h;
            let mut max_x = 0u32;
            let mut max_y = 0u32;
            let mut found = false;
            for y in 0..h {
                let row = (*p).image.pixels.add((y as usize) * (w as usize));
                for x in 0..w {
                    if (*row.add(x as usize) & 0xffffff) != 0xffffff {
                        if !found {
                            min_x = x;
                            max_x = x;
                            min_y = y;
                            max_y = y;
                            found = true;
                        } else {
                            if x < min_x {
                                min_x = x;
                            }
                            if x > max_x {
                                max_x = x;
                            }
                            if y < min_y {
                                min_y = y;
                            }
                            if y > max_y {
                                max_y = y;
                            }
                        }
                    }
                }
            }
            let trimmed = if found {
                dg_imaging_copy(
                    d,
                    p,
                    min_x as c_int,
                    min_y as c_int,
                    (max_x + 1) as c_int,
                    (max_y + 1) as c_int,
                )
            } else {
                dg_imaging_copy(d, p, 0, 0, 0, 0)
            };
            *out = imaging_value(trimmed);
            return true;
        }
        if ln == LN_FILL || ln == LN_DRAW {
            return imaging_shape(d, p, ln == LN_FILL, argc, args);
        }
        if ln == LN_COPYPIXELS {
            return imaging_pixels(d, p, argc, args);
        }
        lv_fail(r, c"invalid image operation arguments".as_ptr());
        true
    }
}

// ---------------------------------------------------------------------------
// Mutable bitmap cast serialization (D8IM)
// ---------------------------------------------------------------------------

#[inline]
unsafe fn img_u16(p: *const u8) -> u32 {
    unsafe { (u32::from(*p) << 8) | u32::from(*p.add(1)) }
}

#[inline]
unsafe fn img_put16(p: *mut u8, n: u32) {
    unsafe {
        *p = (n >> 8) as u8;
        *p.add(1) = n as u8;
    }
}

unsafe fn erased_bitmaps(d: *mut dg_runtime_t, cast: *const dg_cast_t) -> impl Iterator<Item = u32> {
    unsafe {
        (0..(*d).dynamic_count as usize).filter_map(move |i| {
            let m = &(*d).dynamic_members[i].member;
            (m.id != 0 && m.type_ == 0
                && dg_id_file(m.id) == u32::from((*cast).file)
                && dg_id_cast(m.id) == u32::from((*cast).cast))
                .then_some(m.id & 65535)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cast_images_count(
    d: *mut dg_runtime_t,
    cast: *const dg_cast_t,
) -> c_uint {
    unsafe {
        let mut count = erased_bitmaps(d, cast).count() as u32;
        let store = imaging_store(d);
        let mut p = if !store.is_null() {
            (*store).head
        } else {
            core::ptr::null_mut()
        };
        while !p.is_null() {
            if (*p).owner == d
                && (*p).member != 0
                && (*p).changed
                && dg_id_file((*p).member) == u32::from((*cast).file)
                && dg_id_cast((*p).member) == u32::from((*cast).cast)
            {
                let m = dg_member(d, (*p).member);
                if !m.is_null() && (*m).type_ == 1 {
                    count += 1;
                }
            }
            p = (*p).next;
        }
        count
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cast_images_erase(d: *mut dg_runtime_t, member: u32) {
    unsafe {
        let p = dg_imaging_member(d, member);
        if !p.is_null() {
            (*p).member = 0;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cast_images_write(
    d: *mut dg_runtime_t,
    cast: *const dg_cast_t,
    data: *mut u8,
    capacity: c_uint,
    offset: *mut c_uint,
) -> bool {
    unsafe {
        let count = dg_cast_images_count(d, cast);
        let mut at = *offset;
        if count == 0 {
            return true;
        }
        if count > 32 || at > capacity || capacity - at < 8 {
            return false;
        }
        core::ptr::copy_nonoverlapping(b"D8IM\x01\x00".as_ptr(), data.add(at as usize), 6);
        img_put16(data.add(at as usize + 6), count);
        at += 8;
        // D8IM v2 also accepts a member number followed by fourteen
        // zero bytes for a deleted packaged bitmap. Keep writing v1 otherwise.
        for number in erased_bitmaps(d, cast) {
            if capacity - at < 16 {
                return false;
            }
            *data.add(*offset as usize + 4) = 2;
            img_put16(data.add(at as usize), number);
            core::ptr::write_bytes(data.add(at as usize + 2), 0, 14);
            at += 16;
        }
        let store = imaging_store(d);
        let mut p = if store.is_null() { core::ptr::null_mut() } else { (*store).head };

        while !p.is_null() {
            if (*p).owner != d
                || (*p).member == 0
                || !(*p).changed
                || dg_id_file((*p).member) != u32::from((*cast).file)
                || dg_id_cast((*p).member) != u32::from((*cast).cast)
            {
                p = (*p).next;
                continue;
            }
            let m = dg_member(d, (*p).member);
            if m.is_null() || (*m).type_ != 1 {
                p = (*p).next;
                continue;
            }
            let im = &(*p).image;
            let name_bytes = cstr_bytes((*m).name);
            let n = name_bytes.len() as u32;
            let bytes = u64::from(im.width) * u64::from(im.height) * 4;
            if n > 63
                || im.width == 0
                || im.height == 0
                || im.width > 4096
                || im.height > 4096
                || bytes > 32 * 1024 * 1024
                || at > capacity
                || 16 + u64::from(n) + bytes > u64::from(capacity - at)
            {
                return false;
            }
            img_put16(data.add(at as usize), u32::from((*m).number));
            img_put16(data.add(at as usize + 2), im.width);
            img_put16(data.add(at as usize + 4), im.height);
            img_put16(data.add(at as usize + 6), n);
            img_put16(data.add(at as usize + 8), (im.reg_x as u16) as u32);
            img_put16(data.add(at as usize + 10), (im.reg_y as u16) as u32);
            img_put16(
                data.add(at as usize + 12),
                u32::from(im.use_alpha) | (u32::from(im.grayscale) << 1),
            );
            img_put16(data.add(at as usize + 14), im.depth);
            at += 16;
            if n != 0 {
                core::ptr::copy_nonoverlapping(name_bytes.as_ptr(), data.add(at as usize), n as usize);
                at += n;
            }
            let pixels = (bytes / 4) as usize;
            for i in 0..pixels {
                let pixel = *im.pixels.add(i);
                for c in 0..4u32 {
                    *data.add(at as usize) = (pixel >> (24 - 8 * c)) as u8;
                    at += 1;
                }
            }
            p = (*p).next;
        }
        *offset = at;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_cast_images_restore(
    d: *mut dg_runtime_t,
    cast: *const dg_cast_t,
    data: *const u8,
    length: c_uint,
    mut at: c_uint,
    reserved: c_uint,
    apply: bool,
) -> bool {
    unsafe {
        if at > length
            || length - at < 8
            || !matches!(core::slice::from_raw_parts(data.add(at as usize), 6), b"D8IM\x01\x00" | b"D8IM\x02\x00")
        {
            return false;
        }
        let allow_erased = *data.add(at as usize + 4) == 2;
        let count = img_u16(data.add(at as usize + 6));
        at += 8;
        if count > 32 {
            return false;
        }
        let mut numbers = [0u32; 32];
        let mut name_at = [0u32; 32];
        let mut names = [0u32; 32];
        let mut new_members: u32 = 0;
        let mut bytes: u64 = 0;
        for i in 0..count as usize {
            if at > length || length - at < 16 {
                return false;
            }
            let number = img_u16(data.add(at as usize));
            let width = img_u16(data.add(at as usize + 2));
            let height = img_u16(data.add(at as usize + 4));
            let n = img_u16(data.add(at as usize + 6));
            let reg_x = i32::from(img_u16(data.add(at as usize + 8)) as i16);
            let reg_y = i32::from(img_u16(data.add(at as usize + 10)) as i16);
            let flags = img_u16(data.add(at as usize + 12));
            let depth = img_u16(data.add(at as usize + 14));
            at += 16;
            let pixels = u64::from(width) * u64::from(height);
            let body = u64::from(n) + pixels * 4;
            let erased = allow_erased
                && core::slice::from_raw_parts(data.add(at as usize - 14), 14) == [0; 14];
            let valid_image = (1..=4096).contains(&width)
                && (1..=4096).contains(&height)
                && n <= 63
                && flags <= 3
                && matches!(depth, 1 | 2 | 4 | 8 | 16 | 32)
                && pixels * 4 <= 32 * 1024 * 1024
                && body <= u64::from(length - at);
            if number == 0 || !(erased || valid_image) {
                return false;
            }
            let name_slice = core::slice::from_raw_parts(data.add(at as usize), n as usize);
            if name_slice.contains(&0) {
                return false;
            }
            let mut field_at: u32 = 8;
            let field_count = img_u16(data.add(6));
            for _ in 0..field_count {
                let field_number = img_u16(data.add(field_at as usize));
                let field_name = img_u16(data.add(field_at as usize + 4));
                let field_size = img_u16(data.add(field_at as usize + 6));
                if field_number == number
                    || (n != 0
                        && field_name == n
                        && core::slice::from_raw_parts(data.add(field_at as usize + 8), n as usize)
                            == name_slice)
                {
                    return false;
                }
                field_at += 8 + field_name + field_size;
            }
            for j in 0..i {
                if numbers[j] == number
                    || (n != 0
                        && names[j] == n
                        && core::slice::from_raw_parts(data.add(name_at[j] as usize), n as usize)
                            == name_slice)
                {
                    return false;
                }
            }
            numbers[i] = number;
            name_at[i] = at;
            names[i] = n;
            let id = dg_id(u32::from((*cast).file), u32::from((*cast).cast), number);
            let existing = dg_member(d, id);
            if !existing.is_null() && (*existing).type_ != 0 && (*existing).type_ != 1 {
                return false;
            }
            if erased {
                let base = super::core::packaged_member(d, id);
                if base.is_null() || (*base).type_ != 1 {
                    return false;
                }
            }
            let mut dynamic = false;
            for j in 0..(*d).dynamic_count as usize {
                dynamic |= (*d).dynamic_members[j].member.id == id;
            }
            new_members += u32::from(!dynamic);
            bytes += pixels * 4;
            if bytes > IMAGE_BUDGET {
                return false;
            }
            if apply {
                if erased {
                    if !super::d6::erase_member(d, id) {
                        return false;
                    }
                    continue;
                }
                let Some(slot) = super::d6::member_slot(d, id) else {
                    return false;
                };
                let name_ptr = (*d).dynamic_members[slot].name.as_ptr();
                let m = &mut (*d).dynamic_members[slot].member as *mut dg_member_t;
                core::ptr::write_bytes(m, 0, 1);
                (*m).id = id;
                (*m).number = number as u16;
                (*m).cast = (*cast).cast;
                (*m).type_ = 1;
                (*m).name = name_ptr;
                (*m).text = c"".as_ptr();
                (*m).asset = c"".as_ptr();
                (*m).width = width as u16;
                (*m).height = height as u16;
                (*m).reg_x = reg_x as i16;
                (*m).reg_y = reg_y as i16;
                for k in 0..n as usize {
                    (*d).dynamic_members[slot].name[k] = name_slice[k] as c_char;
                }
                (*d).dynamic_members[slot].name[n as usize] = 0;
                let old = dg_imaging_member(d, id);
                if !old.is_null() {
                    (*old).member = 0;
                }
                let image = dg_imaging_new(d, width as c_int, height as c_int, depth);
                if image.is_null() {
                    return false;
                }
                let mut pos = (at + n) as usize;
                for p_idx in 0..pixels as usize {
                    let mut pixel: u32 = 0;
                    for _ in 0..4 {
                        pixel = (pixel << 8) | u32::from(*data.add(pos));
                        pos += 1;
                    }
                    *(*image).image.pixels.add(p_idx) = pixel;
                }
                (*image).member = id;
                (*image).image.reg_x = reg_x;
                (*image).image.reg_y = reg_y;
                (*image).image.use_alpha = (flags & 1) != 0;
                (*image).image.grayscale = (flags & 2) != 0;
                dg_imaging_changed(d, image);
            }
            at += body as u32;
        }
        let mut free_slots = 32 - (*d).dynamic_count;
        for i in 0..(*d).dynamic_count as usize {
            free_slots += u32::from((*d).dynamic_members[i].member.id == 0);
        }
        at == length && (apply || (new_members + reserved <= free_slots))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_win_4_bit_readback_decodes_exact_rgb555_matches() {
        assert_eq!(system_win_4_bit_index(0xffffff), Some(0));
        assert_eq!(system_win_4_bit_index(0x00ff00), Some(5));
        assert_eq!(system_win_4_bit_index(0x848484), Some(7));
        assert_eq!(system_win_4_bit_index(0xa5a5a5), Some(8));
        assert_eq!(system_win_4_bit_index(0x000000), Some(15));
        assert_eq!(system_win_4_bit_index(0x00fe00), None);
    }
}
