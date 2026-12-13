//! Software cursor plane decoding, resource cursors, and stage cursor compositing.
//!
//! Replaces `runtime/compositor/compositor_cursor.c` along with the cursor-related
//! inline helpers from `compositor_internal.h`, `cursor_resource.h`, `cursor.h`,
//! `cursor_tools.h`, and `ink.h`.

use core::ffi::{c_char, c_int, c_uint};

use crate::c_abi::{
    DG_CURSOR_SIZE, WC_CURSOR_SLOTS, dg_cursor_bitmap_t, dg_cursor_current, dg_cursor_t,
    dg_member, dg_member_t, dg_runtime_t, lv_fail, lv_runtime_t, wc_gpu_cursor_t,
    wc_read_image_bytes, wc_resource_cursor_t, wc_t,
};
use crate::c_alloc::c_free;
use crate::c_helpers::{cstr_bytes, write_c_buf};
use crate::compositor::webp::{bitmap_needs_tiles, bitmap_plane_pixels};

const CURSOR_SIZE: usize = DG_CURSOR_SIZE as usize;

// ---- Pixel & FDI helpers (`compositor_internal.h`, `ink.h`) ----

#[inline]
unsafe fn target(c: *mut wc_t) -> *mut u32 {
    unsafe {
        if !(*c).target.is_null() {
            (*c).target
        } else {
            (*c).pixels.as_mut_ptr()
        }
    }
}

#[inline]
const fn rgba(r: u32, g: u32, b: u32, a: u32) -> u32 {
    r | (g << 8) | (b << 16) | (a << 24)
}

#[inline]
const fn five(v: u32) -> u32 {
    (v << 3) | (v >> 2)
}

#[inline]
const fn from5551(v: u16) -> u32 {
    let v = v as u32;
    rgba(
        five((v >> 11) & 31),
        five((v >> 6) & 31),
        five((v >> 1) & 31),
        if (v & 1) != 0 { 255 } else { 0 },
    )
}

#[inline]
fn fdi_be32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}

#[inline]
fn fdi_be16(p: &[u8]) -> u16 {
    u16::from_be_bytes([p[0], p[1]])
}

#[inline]
fn fdi_follow_alpha(header: &[u8]) -> bool {
    (header[16] & 1) != 0
}

fn fdia_size(width: u32, height: u32) -> Option<(u32, u32)> {
    if width == 0 || height == 0 || width > u32::from(u16::MAX) || height > u32::from(u16::MAX) {
        return None;
    }
    let pixels = bitmap_plane_pixels(width, height);
    if pixels > u64::from((u32::MAX - 39) / 3) {
        return None;
    }
    let alpha_offset = ((32u64 + pixels * 2 + 7) & !7u64) as u32;
    Some((alpha_offset + pixels as u32, alpha_offset))
}

fn fdia_valid(header: &[u8], length: u32, width: u32, height: u32) -> bool {
    let Some((expected, alpha_offset)) = fdia_size(width, height) else {
        return false;
    };
    length >= 32
        && expected != 0
        && length == expected
        && header.len() >= 32
        && &header[..4] == b"FDIA"
        && fdi_be32(&header[4..8]) == expected
        && u32::from(fdi_be16(&header[8..10])) == width
        && u32::from(fdi_be16(&header[10..12])) == height
        && fdi_follow_alpha(header)
        && fdi_be32(&header[20..24]) == alpha_offset
}

// ---- Cursor resource helpers (`cursor_resource.h`) ----

pub(crate) fn wc_resource_cursor_decode(
    out: &mut wc_resource_cursor_t,
    resource: u32,
    data: *const u8,
    length: usize,
) -> bool {
    if data.is_null() || length < 16 {
        return false;
    }
    let bytes = unsafe { core::slice::from_raw_parts(data, length) };
    if &bytes[..4] != b"D64C" || fdi_be16(&bytes[12..14]) != 1 || fdi_be16(&bytes[14..16]) != 0 {
        return false;
    }
    let w = u32::from(fdi_be16(&bytes[4..6]));
    let h = u32::from(fdi_be16(&bytes[6..8]));
    let x = u32::from(fdi_be16(&bytes[8..10]));
    let y = u32::from(fdi_be16(&bytes[10..12]));
    let count = (w as usize) * (h as usize);
    if w == 0 || h == 0 || w > 64 || h > 64 || x >= w || y >= h || length != 16 + count {
        return false;
    }
    let src = &bytes[16..16 + count];
    if src.iter().any(|&p| p > 3) {
        return false;
    }
    out.pixels[..count].copy_from_slice(src);
    out.width = w;
    out.height = h;
    out.hot_x = x;
    out.hot_y = y;
    out.resource = resource;
    out.loaded = true;
    true
}

#[inline]
pub(crate) fn wc_resource_cursor_pixel(mask: u8, background: u32) -> u32 {
    match mask {
        0 => 0xff00_0000,
        1 => u32::MAX,
        2 => background,
        3 => background ^ 0x00ff_ffff,
        _ => background,
    }
}

pub(crate) fn wc_resource_cursor_hash(cursor: &wc_resource_cursor_t) -> u32 {
    let mut hash: u32 = 2_166_136_261;
    let header = [cursor.width, cursor.height, cursor.hot_x, cursor.hot_y];
    for word in header {
        hash = (hash ^ word).wrapping_mul(16_777_619);
    }
    let count = (cursor.width as usize) * (cursor.height as usize);
    for &p in &cursor.pixels[..count] {
        hash = (hash ^ u32::from(p)).wrapping_mul(16_777_619);
    }
    hash
}

// ---- Cursor bitmap & builtin/tool glyphs (`cursor.h`, `cursor_tools.h`) ----

#[inline]
pub(crate) fn dg_cursor_equal(a: dg_cursor_t, b: dg_cursor_t) -> bool {
    a.resource == b.resource && a.image == b.image && a.mask == b.mask
}

#[inline]
fn zero_cursor_bitmap() -> dg_cursor_bitmap_t {
    dg_cursor_bitmap_t {
        black: [0; 16],
        opaque: [0; 16],
        hot_x: 0,
        hot_y: 0,
        color: false,
        colors: [0; 256],
    }
}

#[inline]
fn dg_cursor_hotspot(out: &mut dg_cursor_bitmap_t, x: i32, y: i32) {
    let (hx, hy) = if !(0..16).contains(&x) || !(0..16).contains(&y) {
        (8u8, 8u8)
    } else {
        (x as u8, y as u8)
    };
    out.hot_x = hx;
    out.hot_y = hy;
}

pub(crate) fn dg_cursor_compose(
    out: &mut dg_cursor_bitmap_t,
    image: &[u16; 256],
    width: u32,
    height: u32,
    mask: Option<&[u16; 256]>,
    mask_width: u32,
    mask_height: u32,
    hot_x: i32,
    hot_y: i32,
) -> bool {
    *out = zero_cursor_bitmap();
    dg_cursor_hotspot(out, hot_x, hot_y);
    let max_y = (height as usize).min(CURSOR_SIZE);
    let max_x = (width as usize).min(CURSOR_SIZE);
    for y in 0..max_y {
        for x in 0..max_x {
            if mask.is_some() && (x >= mask_width as usize || y >= mask_height as usize) {
                continue;
            }
            let i = y * CURSOR_SIZE + x;
            let color = image[i] & 0xfffe;
            let coverage = match mask {
                Some(m) => m[i] & 0xfffe,
                None => 0,
            };
            if (color != 0 && color != 0xfffe) || (coverage != 0 && coverage != 0xfffe) {
                return false;
            }
            let bit = 0x8000u16 >> x;
            if coverage == 0 {
                out.opaque[y] |= bit;
            }
            if color == 0 {
                out.black[y] |= bit;
            }
        }
    }
    true
}

pub(crate) fn dg_cursor_color(
    out: &mut dg_cursor_bitmap_t,
    image: &[u16; 256],
    width: u32,
    height: u32,
    hot_x: i32,
    hot_y: i32,
) -> bool {
    if width == 0 || height == 0 || width > DG_CURSOR_SIZE || height > DG_CURSOR_SIZE {
        return false;
    }
    *out = zero_cursor_bitmap();
    out.color = true;
    dg_cursor_hotspot(out, hot_x, hot_y);
    for y in 0..height as usize {
        for x in 0..width as usize {
            let pixel = image[y * CURSOR_SIZE + x];
            out.colors[y * CURSOR_SIZE + x] = pixel;
            if (pixel & 1) != 0 {
                out.opaque[y] |= 0x8000u16 >> x;
            }
        }
    }
    true
}

pub(crate) fn dg_cursor_pixels(bitmap: &dg_cursor_bitmap_t, pixels: &mut [u16; 256]) {
    if bitmap.color {
        pixels.copy_from_slice(&bitmap.colors);
        return;
    }
    for y in 0..CURSOR_SIZE {
        for x in 0..CURSOR_SIZE {
            let bit = 0x8000u16 >> x;
            pixels[y * CURSOR_SIZE + x] = if (bitmap.opaque[y] & bit) == 0 {
                0
            } else if (bitmap.black[y] & bit) != 0 {
                1
            } else {
                0xffff
            };
        }
    }
}

const CURSOR_TOOLS: [(u16, u8, u8); 37] = [
    (254, 3, 3),
    (256, 2, 14),
    (257, 0, 0),
    (258, 7, 7),
    (259, 2, 15),
    (260, 4, 6),
    (261, 8, 8),
    (262, 8, 8),
    (263, 8, 8),
    (264, 8, 8),
    (265, 8, 8),
    (266, 8, 8),
    (267, 8, 8),
    (268, 8, 8),
    (269, 8, 8),
    (271, 8, 8),
    (272, 2, 15),
    (280, 4, 0),
    (281, 0, 15),
    (284, 7, 8),
    (285, 7, 8),
    (286, 7, 8),
    (290, 4, 6),
    (291, 4, 6),
    (292, 4, 6),
    (293, 0, 0),
    (294, 7, 7),
    (295, 8, 8),
    (296, 7, 7),
    (297, 8, 8),
    (298, 8, 7),
    (299, 8, 8),
    (300, 7, 4),
    (301, 0, 14),
    (302, 5, 6),
    (303, 5, 6),
    (304, 5, 6),
];

fn dg_cursor_tool(id: i32) -> Option<(u8, u8)> {
    for &(tool_id, x, y) in &CURSOR_TOOLS {
        if i32::from(tool_id) == id {
            return Some((x, y));
        }
    }
    None
}

#[inline]
fn dg_cursor_dot(rows: &mut [u16; 16], x: i32, y: i32) {
    if (0..16).contains(&x) && (0..16).contains(&y) {
        rows[y as usize] |= 0x8000u16 >> (x as u32);
    }
}

fn dg_cursor_line(rows: &mut [u16; 16], mut x: i32, mut y: i32, xx: i32, yy: i32) {
    let dx = if xx > x { xx - x } else { x - xx };
    let sx = if x < xx { 1 } else { -1 };
    let dy = if yy > y { y - yy } else { yy - y };
    let sy = if y < yy { 1 } else { -1 };
    let mut error = dx + dy;
    loop {
        dg_cursor_dot(rows, x, y);
        if x == xx && y == yy {
            break;
        }
        let next = error * 2;
        if next >= dy {
            error += dy;
            x += sx;
        }
        if next <= dx {
            error += dx;
            y += sy;
        }
    }
}

fn dg_cursor_box(rows: &mut [u16; 16], l: i32, t: i32, r: i32, b: i32) {
    dg_cursor_line(rows, l, t, r, t);
    dg_cursor_line(rows, r, t, r, b);
    dg_cursor_line(rows, r, b, l, b);
    dg_cursor_line(rows, l, b, l, t);
}

fn dg_cursor_ring(rows: &mut [u16; 16], cx: i32, cy: i32, radius: i32) {
    let mut x = radius;
    let mut y = 0;
    let mut error = 1 - radius;
    while x >= y {
        dg_cursor_dot(rows, cx + x, cy + y);
        dg_cursor_dot(rows, cx + y, cy + x);
        dg_cursor_dot(rows, cx - y, cy + x);
        dg_cursor_dot(rows, cx - x, cy + y);
        dg_cursor_dot(rows, cx - x, cy - y);
        dg_cursor_dot(rows, cx - y, cy - x);
        dg_cursor_dot(rows, cx + y, cy - x);
        dg_cursor_dot(rows, cx + x, cy - y);
        y += 1;
        if error < 0 {
            error += 2 * y + 1;
        } else {
            x -= 1;
            error += 2 * (y - x) + 1;
        }
    }
}

fn dg_cursor_arrowhead(rows: &mut [u16; 16], x: i32, y: i32, dx: i32, dy: i32) {
    dg_cursor_line(rows, x, y, x - 3 * dx + 3 * dy, y - 3 * dy - 3 * dx);
    dg_cursor_line(rows, x, y, x - 3 * dx - 3 * dy, y - 3 * dy + 3 * dx);
}

fn dg_cursor_hand(rows: &mut [u16; 16], resource: i32) {
    const OPEN: [&[u8]; 16] = [
        b"     ##",
        b"  ## #### ##",
        b" ###########",
        b" ###########",
        b" ############",
        b" ############",
        b" ############",
        b" ############",
        b" ############",
        b" ############",
        b" ############",
        b"  ##########",
        b"   ########",
        b"   ########",
        b"",
        b"",
    ];
    const FINGER: [&[u8]; 16] = [
        b"    ##",
        b"   ####",
        b"   ####",
        b"   ####",
        b"   ####",
        b"   ########",
        b"   ##########",
        b"   ###########",
        b"   ###########",
        b" #############",
        b" #############",
        b"  ###########",
        b"   #########",
        b"    #######",
        b"    #######",
        b"",
    ];
    const CLOSED: [&[u8]; 16] = [
        b"",
        b"",
        b"",
        b"",
        b"   ########",
        b"  ##########",
        b" ############",
        b" ############",
        b" ############",
        b" ############",
        b" ############",
        b"  ##########",
        b"   ########",
        b"   ########",
        b"",
        b"",
    ];
    let source = match resource {
        260 => &OPEN,
        280 => &FINGER,
        _ => &CLOSED,
    };
    let mut body = [0u16; 16];
    for y in 0..16usize {
        for (x, &ch) in source[y].iter().enumerate() {
            if ch == b'#' {
                dg_cursor_dot(&mut body, x as i32, y as i32);
            }
        }
    }
    for y in 0..16usize {
        let mut interior = (body[y] << 1) & (body[y] >> 1);
        interior &= if y > 0 { body[y - 1] } else { 0 };
        interior &= if y < 15 { body[y + 1] } else { 0 };
        rows[y] |= body[y] & !interior;
    }
    if resource == 260 {
        dg_cursor_line(rows, 4, 3, 4, 7);
        dg_cursor_line(rows, 7, 2, 7, 7);
        dg_cursor_line(rows, 10, 3, 10, 7);
    } else if resource == 280 {
        dg_cursor_line(rows, 6, 6, 6, 10);
        dg_cursor_line(rows, 9, 7, 9, 10);
        dg_cursor_line(rows, 12, 8, 12, 10);
    } else {
        dg_cursor_line(rows, 3, 7, 10, 7);
    }
}

fn dg_cursor_tool_draw(out: &mut dg_cursor_bitmap_t, resource: i32) -> bool {
    let Some((hx, hy)) = dg_cursor_tool(resource) else {
        return false;
    };
    let rows = &mut out.black;
    out.hot_x = hx;
    out.hot_y = hy;
    match resource {
        254 => {
            dg_cursor_line(rows, 1, 1, 1, 8);
            dg_cursor_line(rows, 1, 1, 6, 6);
            dg_cursor_line(rows, 1, 8, 3, 6);
            dg_cursor_line(rows, 3, 6, 6, 6);
            dg_cursor_ring(rows, 11, 4, 3);
            rows[5] &= 0x03ff;
            rows[6] &= 0x03ff;
            dg_cursor_line(rows, 13, 5, 10, 8);
            dg_cursor_dot(rows, 10, 10);
        }
        256 => {
            dg_cursor_line(rows, 2, 14, 11, 2);
            dg_cursor_line(rows, 4, 14, 13, 2);
            dg_cursor_line(rows, 11, 2, 13, 2);
            dg_cursor_line(rows, 2, 14, 4, 14);
            dg_cursor_line(rows, 9, 5, 11, 7);
        }
        257 => {
            dg_cursor_line(rows, 1, 8, 8, 1);
            dg_cursor_line(rows, 8, 1, 14, 6);
            dg_cursor_line(rows, 14, 6, 7, 13);
            dg_cursor_line(rows, 7, 13, 1, 8);
            dg_cursor_line(rows, 4, 5, 10, 10);
        }
        258 => {
            let mut n = 2;
            while n <= 12 {
                dg_cursor_dot(rows, n, 2);
                dg_cursor_dot(rows, n, 12);
                dg_cursor_dot(rows, 2, n);
                dg_cursor_dot(rows, 12, n);
                n += 2;
            }
        }
        259 => {
            dg_cursor_line(rows, 3, 5, 8, 1);
            dg_cursor_line(rows, 8, 1, 13, 6);
            dg_cursor_line(rows, 13, 6, 8, 11);
            dg_cursor_line(rows, 8, 11, 3, 5);
            dg_cursor_line(rows, 3, 5, 13, 6);
            dg_cursor_line(rows, 2, 9, 2, 14);
            dg_cursor_dot(rows, 1, 14);
            dg_cursor_dot(rows, 3, 14);
        }
        260 | 280 | 290 | 291 | 292 => {
            dg_cursor_hand(rows, resource);
            if resource == 291 {
                dg_cursor_ring(rows, 11, 11, 3);
                dg_cursor_line(rows, 9, 9, 13, 13);
            }
            if resource == 292 {
                dg_cursor_box(rows, 9, 9, 15, 15);
                dg_cursor_line(rows, 11, 12, 13, 12);
                dg_cursor_line(rows, 12, 11, 12, 13);
            }
        }
        261 => dg_cursor_box(rows, 2, 3, 13, 12),
        262 => {
            dg_cursor_line(rows, 4, 2, 11, 2);
            dg_cursor_line(rows, 4, 13, 11, 13);
            dg_cursor_line(rows, 2, 4, 2, 11);
            dg_cursor_line(rows, 13, 4, 13, 11);
            dg_cursor_dot(rows, 3, 3);
            dg_cursor_dot(rows, 12, 3);
            dg_cursor_dot(rows, 3, 12);
            dg_cursor_dot(rows, 12, 12);
        }
        263 => dg_cursor_ring(rows, 7, 7, 6),
        264 => dg_cursor_line(rows, 2, 13, 13, 2),
        265 => {
            dg_cursor_box(rows, 2, 2, 13, 4);
            dg_cursor_box(rows, 6, 4, 9, 13);
        }
        266 => {
            dg_cursor_box(rows, 1, 3, 14, 12);
            dg_cursor_line(rows, 6, 5, 9, 5);
            dg_cursor_line(rows, 7, 5, 7, 10);
            dg_cursor_line(rows, 6, 10, 9, 10);
        }
        267 => {
            dg_cursor_box(rows, 1, 4, 13, 10);
            dg_cursor_line(rows, 3, 12, 15, 12);
            dg_cursor_line(rows, 15, 6, 15, 12);
        }
        268 => {
            dg_cursor_box(rows, 2, 2, 13, 13);
            dg_cursor_line(rows, 4, 7, 7, 10);
            dg_cursor_line(rows, 7, 10, 11, 5);
        }
        269 => {
            dg_cursor_ring(rows, 7, 7, 6);
            dg_cursor_ring(rows, 7, 7, 2);
            dg_cursor_dot(rows, 7, 7);
        }
        271 => {
            dg_cursor_ring(rows, 8, 8, 3);
            dg_cursor_line(rows, 1, 8, 14, 8);
            dg_cursor_line(rows, 8, 1, 8, 14);
        }
        272 => {
            dg_cursor_ring(rows, 8, 5, 4);
            dg_cursor_line(rows, 5, 8, 2, 14);
            dg_cursor_line(rows, 2, 14, 5, 14);
        }
        281 => {
            dg_cursor_ring(rows, 11, 3, 2);
            dg_cursor_line(rows, 10, 5, 2, 13);
            dg_cursor_line(rows, 12, 6, 3, 15);
            dg_cursor_line(rows, 2, 13, 0, 15);
            dg_cursor_line(rows, 0, 15, 3, 15);
            dg_cursor_line(rows, 8, 5, 12, 9);
        }
        284 | 297 => {
            dg_cursor_line(rows, 8, 1, 8, 14);
            dg_cursor_arrowhead(rows, 8, 1, 0, -1);
            dg_cursor_arrowhead(rows, 8, 14, 0, 1);
            if resource == 284 {
                dg_cursor_line(rows, 4, 8, 12, 8);
            }
        }
        285 | 296 => {
            dg_cursor_line(rows, 1, 7, 14, 7);
            dg_cursor_arrowhead(rows, 1, 7, -1, 0);
            dg_cursor_arrowhead(rows, 14, 7, 1, 0);
            if resource == 285 {
                dg_cursor_line(rows, 7, 3, 7, 11);
            }
        }
        286 | 299 => {
            dg_cursor_line(rows, 3, 3, 12, 12);
            dg_cursor_line(rows, 3, 3, 3, 8);
            dg_cursor_line(rows, 3, 3, 8, 3);
            dg_cursor_line(rows, 12, 12, 7, 12);
            dg_cursor_line(rows, 12, 12, 12, 7);
            if resource == 286 {
                dg_cursor_dot(rows, 7, 8);
            }
        }
        293 => {
            dg_cursor_line(rows, 0, 0, 0, 12);
            dg_cursor_line(rows, 0, 0, 9, 9);
            dg_cursor_line(rows, 0, 12, 3, 9);
            dg_cursor_line(rows, 3, 9, 9, 9);
            dg_cursor_line(rows, 4, 10, 7, 15);
            dg_cursor_line(rows, 6, 10, 9, 15);
        }
        294 => {
            dg_cursor_ring(rows, 7, 7, 5);
            rows[2] &= 0x07ff;
            rows[3] &= 0x07ff;
            dg_cursor_line(rows, 8, 1, 12, 2);
            dg_cursor_line(rows, 12, 2, 11, 6);
        }
        295 => {
            dg_cursor_line(rows, 5, 3, 13, 3);
            dg_cursor_line(rows, 13, 3, 10, 12);
            dg_cursor_line(rows, 10, 12, 2, 12);
            dg_cursor_line(rows, 2, 12, 5, 3);
            dg_cursor_line(rows, 1, 1, 8, 1);
            dg_cursor_arrowhead(rows, 8, 1, 1, 0);
        }
        298 => {
            dg_cursor_line(rows, 3, 12, 12, 3);
            dg_cursor_line(rows, 3, 12, 3, 7);
            dg_cursor_line(rows, 3, 12, 8, 12);
            dg_cursor_line(rows, 12, 3, 7, 3);
            dg_cursor_line(rows, 12, 3, 12, 8);
        }
        300 => {
            dg_cursor_box(rows, 5, 1, 9, 6);
            dg_cursor_line(rows, 5, 6, 2, 12);
            dg_cursor_line(rows, 9, 6, 6, 12);
            dg_cursor_line(rows, 2, 12, 6, 12);
            dg_cursor_line(rows, 4, 14, 12, 14);
        }
        301 => {
            dg_cursor_line(rows, 1, 14, 8, 7);
            dg_cursor_line(rows, 3, 15, 10, 8);
            dg_cursor_line(rows, 8, 7, 10, 8);
            let mut y = 1;
            while y <= 7 {
                let mut x = 10;
                while x <= 14 {
                    if (x + y) % 4 != 0 {
                        dg_cursor_dot(rows, x, y);
                    }
                    x += 2;
                }
                y += 2;
            }
        }
        302 | 303 | 304 => {
            dg_cursor_ring(rows, 5, 6, 4);
            dg_cursor_line(rows, 8, 9, 13, 14);
            dg_cursor_line(rows, 9, 9, 14, 14);
            if resource == 304 {
                dg_cursor_line(rows, 3, 4, 7, 8);
                dg_cursor_line(rows, 3, 8, 7, 4);
            } else {
                dg_cursor_line(rows, 3, 6, 7, 6);
                if resource == 302 {
                    dg_cursor_line(rows, 5, 4, 5, 8);
                }
            }
        }
        _ => return false,
    }
    let fill_interior = resource == 260 || resource == 280 || (290..=293).contains(&resource);
    for y in 0..16usize {
        let mut row = out.black[y];
        if y > 0 {
            row |= out.black[y - 1];
        }
        if y < 15 {
            row |= out.black[y + 1];
        }
        out.opaque[y] = row | (row << 1) | (row >> 1);
        if fill_interior {
            let mut first = 0usize;
            while first < 16 && (out.black[y] & (0x8000u16 >> first)) == 0 {
                first += 1;
            }
            let mut last = 15usize;
            while last > first && (out.black[y] & (0x8000u16 >> last)) == 0 {
                last -= 1;
            }
            if first < 16 {
                for x in first..=last {
                    out.opaque[y] |= 0x8000u16 >> x;
                }
            }
        }
    }
    true
}

pub(crate) fn dg_cursor_builtin(out: &mut dg_cursor_bitmap_t, resource: i32) -> bool {
    const ARROW: [u16; 16] = [
        0x8000, 0xc000, 0xe000, 0xf000, 0xf800, 0xfc00, 0xfe00, 0xff00, 0xff80, 0xfc00, 0xdc00,
        0x8e00, 0x0e00, 0x0700, 0x0700, 0x0200,
    ];
    const BEAM: [u16; 16] = [
        0, 0, 0x3c00, 0x1800, 0x1800, 0x1800, 0x1800, 0x1800, 0x1800, 0x1800, 0x1800, 0x1800,
        0x3c00, 0, 0, 0,
    ];
    const CROSS: [u16; 16] = [
        0, 0x0100, 0x0100, 0x0100, 0x0100, 0, 0x0100, 0x7dfc, 0x0100, 0, 0x0100, 0x0100, 0x0100,
        0x0100, 0, 0,
    ];
    const PLUS: [u16; 16] = [
        0, 0, 0, 0x0180, 0x0180, 0x0180, 0x0180, 0x1ff8, 0x1ff8, 0x0180, 0x0180, 0x0180, 0x0180, 0,
        0, 0,
    ];
    const WATCH: [u16; 16] = [
        0x07e0, 0x07e0, 0x1ff8, 0x2004, 0x4182, 0x8181, 0x8181, 0x81f1, 0x8001, 0x8001, 0x4002,
        0x2004, 0x1ff8, 0x07e0, 0x07e0, 0,
    ];
    *out = zero_cursor_bitmap();
    let shape = match resource {
        -1 | 0 => &ARROW,
        1 => {
            out.hot_x = 4;
            out.hot_y = 7;
            &BEAM
        }
        2 => {
            out.hot_x = 7;
            out.hot_y = 7;
            &CROSS
        }
        3 => {
            out.hot_x = 7;
            out.hot_y = 7;
            &PLUS
        }
        4 => {
            out.hot_x = 7;
            out.hot_y = 7;
            &WATCH
        }
        200 => return true,
        _ => return dg_cursor_tool_draw(out, resource),
    };
    out.black.copy_from_slice(shape);
    for y in 0..CURSOR_SIZE {
        let mut row = shape[y];
        if y > 0 {
            row |= shape[y - 1];
        }
        if y + 1 < CURSOR_SIZE {
            row |= shape[y + 1];
        }
        out.opaque[y] = row | (row << 1) | (row >> 1);
        if resource == 4 && (4..=11).contains(&y) {
            out.opaque[y] |= 0x7ffe;
        }
    }
    true
}

// ---- Compositor cursor plane decoding & caching (`compositor_cursor.c`) ----

#[inline]
unsafe fn cursor_is_color(m: *const dg_member_t) -> bool {
    !m.is_null() && unsafe { (*m).source_xtra == 5 }
}

unsafe fn cursor_plane(
    c: *mut wc_t,
    values: *mut lv_runtime_t,
    m: *const dg_member_t,
    out: &mut [u16; 256],
) -> bool {
    // A cursor reads the stored RGBA5551 words themselves: its colours are
    // checked for the monochrome form, which the decoded RGBA plane cannot
    // tell from a near-white.
    out.fill(0);
    let mut length: u32 = 0;
    let data = if !m.is_null() {
        unsafe { wc_read_image_bytes(c, (*m).asset, &mut length) }
    } else {
        core::ptr::null_mut()
    };
    let (width, height) = if !m.is_null() {
        unsafe { (u32::from((*m).width), u32::from((*m).height)) }
    } else {
        (0, 0)
    };
    let mut ok = !data.is_null() && width != 0 && height != 0 && !bitmap_needs_tiles(width, height);
    let slice = if ok && length >= 32 {
        unsafe { core::slice::from_raw_parts(data, length as usize) }
    } else {
        &[]
    };
    let plain = ok
        && length >= 32
        && &slice[..4] == b"FDI1"
        && 32u64 + u64::from(width) * u64::from(height) * 2 == u64::from(length);
    let wide = ok
        && length >= 32
        && &slice[..4] == b"FDI2"
        && 32u64 + u64::from(width) * u64::from(height) * 4 == u64::from(length);
    ok = ok && (plain || wide);
    if ok {
        let h_lim = height.min(16);
        let w_lim = width.min(16);
        'rows: for y in 0..h_lim {
            for x in 0..w_lim {
                let i = (y as usize) * (width as usize) + (x as usize);
                if wide {
                    let rgb = fdi_be32(&slice[32 + i * 4..]) >> 8;
                    ok = rgb == 0 || rgb == 0xff_ffff;
                    out[(y as usize) * 16 + (x as usize)] = if rgb != 0 { 0xffff } else { 1 };
                    if !ok {
                        break 'rows;
                    }
                } else {
                    out[(y as usize) * 16 + (x as usize)] = fdi_be16(&slice[32 + i * 2..]);
                }
            }
        }
    }
    unsafe { c_free(data) };
    if !ok {
        unsafe { lv_fail(values, c"invalid native cursor image".as_ptr()) };
    }
    ok
}

unsafe fn native_cursor_plane(
    c: *mut wc_t,
    v: *mut lv_runtime_t,
    m: *const dg_member_t,
    out: &mut [u16; 256],
) -> bool {
    if m.is_null() || unsafe { (*m).asset.is_null() || *(*m).asset == 0 } {
        unsafe { lv_fail(v, c"native cursor bitmap missing".as_ptr()) };
        return false;
    }
    let mut length: u32 = 0;
    let data = unsafe { wc_read_image_bytes(c, (*m).asset, &mut length) };
    if data.is_null() {
        unsafe { lv_fail(v, c"native cursor image missing".as_ptr()) };
        return false;
    }
    let width = unsafe { u32::from((*m).width) };
    let height = unsafe { u32::from((*m).height) };
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    let mut ok = length >= 32;
    let rgba32 = ok && &slice[..4] == b"FDI2";
    let planes = ok && &slice[..4] == b"FDIA";
    let stride: u64 = if rgba32 { 4 } else { 2 };
    let expected = 32u64 + bitmap_plane_pixels(width, height) * stride;
    ok = ok && width != 0 && height != 0 && !bitmap_needs_tiles(width, height);
    if ok && planes {
        ok = fdia_valid(slice, length, width, height);
    } else if ok {
        ok = (rgba32 || &slice[..4] == b"FDI1")
            && expected == u64::from(length)
            && u64::from(fdi_be32(&slice[4..8])) == expected
            && u32::from(fdi_be16(&slice[8..10])) == width
            && u32::from(fdi_be16(&slice[10..12])) == height;
    }
    out.fill(0);
    let w_lim = width.min(16);
    let h_lim = height.min(16);
    let color_cursor = unsafe { cursor_is_color(m) };
    let stride_usize = stride as usize;
    if ok {
        'rows: for y in 0..h_lim {
            for x in 0..w_lim {
                let off = 32 + ((y as usize) * (width as usize) + (x as usize)) * stride_usize;
                let p = &slice[off..];
                if rgba32 {
                    let pixel = fdi_be32(p);
                    let rgb = pixel >> 8;
                    if color_cursor {
                        out[(y as usize) * 16 + (x as usize)] = (((pixel >> 27) << 11)
                            | (((pixel >> 19) & 31) << 6)
                            | (((pixel >> 11) & 31) << 1)
                            | u32::from((pixel & 255) >= 128))
                            as u16;
                    } else {
                        ok = rgb == 0 || rgb == 0xff_ffff;
                        out[(y as usize) * 16 + (x as usize)] = if rgb != 0 { 0xffff } else { 1 };
                        if !ok {
                            break 'rows;
                        }
                    }
                } else {
                    out[(y as usize) * 16 + (x as usize)] = fdi_be16(p);
                }
            }
        }
    }
    unsafe { c_free(data) };
    if !ok {
        unsafe { lv_fail(v, c"invalid native cursor image".as_ptr()) };
    }
    ok
}

unsafe fn cursor_bitmap(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    cursor: dg_cursor_t,
    builtin: &mut dg_cursor_bitmap_t,
) -> *const dg_cursor_bitmap_t {
    if cursor.image == 0 {
        if !dg_cursor_builtin(builtin, cursor.resource) {
            unsafe { lv_fail((*d).values, c"unsupported cursor resource".as_ptr()) };
            return core::ptr::null();
        }
        return builtin as *const dg_cursor_bitmap_t;
    }
    let m = unsafe { dg_member(d, cursor.image) };
    let mask = if cursor.mask != 0 {
        unsafe { dg_member(d, cursor.mask) }
    } else {
        core::ptr::null()
    };
    let missing = m.is_null()
        || unsafe { (*m).asset.is_null() }
        || (cursor.mask != 0 && (mask.is_null() || unsafe { (*mask).asset.is_null() }));
    if missing {
        unsafe { lv_fail((*d).values, c"missing cursor bitmap member".as_ptr()) };
        return core::ptr::null();
    }
    let m_asset = unsafe { cstr_bytes((*m).asset) };
    let mask_asset = if !mask.is_null() {
        unsafe { cstr_bytes((*mask).asset) }
    } else {
        b""
    };
    let image_cap = unsafe { (*c).cursors[0].image.len() };
    let mask_cap = unsafe { (*c).cursors[0].mask.len() };
    if m_asset.len() >= image_cap || mask_asset.len() >= mask_cap {
        unsafe { lv_fail((*d).values, c"missing cursor bitmap member".as_ptr()) };
        return core::ptr::null();
    }
    let mut slot_idx = 0usize;
    for i in 0..WC_CURSOR_SLOTS as usize {
        let entry = unsafe { &mut (*c).cursors[i] };
        if entry.last != 0
            && dg_cursor_equal(entry.cursor, cursor)
            && unsafe { cstr_bytes(entry.image.as_ptr()) } == m_asset
            && unsafe { cstr_bytes(entry.mask.as_ptr()) } == mask_asset
        {
            unsafe {
                (*c).serial = (*c).serial.wrapping_add(1);
                entry.last = (*c).serial;
            }
            return &entry.bitmap as *const dg_cursor_bitmap_t;
        }
        let slot_last = unsafe { (*c).cursors[slot_idx].last };
        if entry.last < slot_last {
            slot_idx = i;
        }
    }
    let mut pixels = [0u16; 256];
    let mut coverage = [0u16; 256];
    let color_cursor = unsafe { cursor_is_color(m) };
    let values = unsafe { (*d).values };
    let primary_ok = if color_cursor {
        unsafe { native_cursor_plane(c, values, m, &mut pixels) }
    } else {
        unsafe { cursor_plane(c, values, m, &mut pixels) }
    };
    if !primary_ok || (!mask.is_null() && !unsafe { cursor_plane(c, values, mask, &mut coverage) })
    {
        return core::ptr::null();
    }
    let slot = unsafe { &mut (*c).cursors[slot_idx] };
    let composed = if color_cursor {
        unsafe {
            dg_cursor_color(
                &mut slot.bitmap,
                &pixels,
                u32::from((*m).width),
                u32::from((*m).height),
                i32::from((*m).reg_x),
                i32::from((*m).reg_y),
            )
        }
    } else {
        unsafe {
            dg_cursor_compose(
                &mut slot.bitmap,
                &pixels,
                u32::from((*m).width),
                u32::from((*m).height),
                if !mask.is_null() { Some(&coverage) } else { None },
                if !mask.is_null() {
                    u32::from((*mask).width)
                } else {
                    0
                },
                if !mask.is_null() {
                    u32::from((*mask).height)
                } else {
                    0
                },
                i32::from((*m).reg_x),
                i32::from((*m).reg_y),
            )
        }
    };
    if !composed {
        unsafe { lv_fail(values, c"unsupported color cursor bitmap".as_ptr()) };
        return core::ptr::null();
    }
    slot.cursor = cursor;
    write_c_buf(&mut slot.image, m_asset);
    write_c_buf(&mut slot.mask, mask_asset);
    unsafe {
        (*c).serial = (*c).serial.wrapping_add(1);
        slot.last = (*c).serial;
    }
    &slot.bitmap as *const dg_cursor_bitmap_t
}

// ---- Exported C ABI functions ----

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_source_cursor(
    c: *mut wc_t,
    values: *mut lv_runtime_t,
    resource: c_uint,
) -> *const wc_resource_cursor_t {
    let mask = if !values.is_null() {
        unsafe { (*values).profile.source_cursor_mask }
    } else {
        0u32
    };
    if resource >= 32 || (mask & (1u32 << resource)) == 0 {
        return core::ptr::null();
    }
    let source = unsafe { &mut (*c).resource_cursor };
    if !source.loaded || source.resource != resource {
        let mut asset = [0u8; 40];
        let prefix = b"d64-cursor-";
        let suffix = b".dcur";
        let mut pos = prefix.len();
        asset[..pos].copy_from_slice(prefix);
        if resource >= 10 {
            asset[pos] = b'0' + (resource / 10) as u8;
            pos += 1;
        }
        asset[pos] = b'0' + (resource % 10) as u8;
        pos += 1;
        asset[pos..pos + suffix.len()].copy_from_slice(suffix);
        let mut length: u32 = 0;
        let data = unsafe { wc_read_image_bytes(c, asset.as_ptr() as *const c_char, &mut length) };
        let ok = wc_resource_cursor_decode(source, resource, data, length as usize);
        unsafe { c_free(data) };
        if !ok {
            unsafe { lv_fail(values, c"missing or invalid executable cursor resource".as_ptr()) };
            return core::ptr::null();
        }
    }
    source as *const wc_resource_cursor_t
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_native_cursor(d: *mut dg_runtime_t) -> c_int {
    let cursor = unsafe { dg_cursor_current(d) };
    if cursor.image != 0 || cursor.mask != 0 {
        return -1;
    }
    if (0..32).contains(&cursor.resource)
        && (unsafe { (*d).profile.source_cursor_mask } & (1u32 << (cursor.resource as u32))) != 0
    {
        return -1;
    }
    match cursor.resource {
        -1 | 0 => 0,
        1 | 2 | 3 | 4 | 200 => cursor.resource,
        _ => -1,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_draw_cursor(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    cursor: dg_cursor_t,
    pointer_x: c_int,
    pointer_y: c_int,
) {
    unsafe { (*c).cursor_rect_valid = false };
    if cursor.image == 0 && cursor.resource == 200 {
        return; // Director's hidden cursor.
    }
    let stage_w = unsafe { (*c).width as i32 };
    let stage_h = unsafe { (*c).height as i32 };
    let stage_w_usize = unsafe { (*c).width as usize };
    if cursor.image == 0
        && (0..32).contains(&cursor.resource)
        && (unsafe { (*d).profile.source_cursor_mask } & (1u32 << (cursor.resource as u32))) != 0
    {
        let source = unsafe { wc_source_cursor(c, (*d).values, cursor.resource as u32) };
        if source.is_null() {
            return;
        }
        let src = unsafe { &*source };
        let origin_x = pointer_x.wrapping_sub(src.hot_x as i32);
        let origin_y = pointer_y.wrapping_sub(src.hot_y as i32);
        let cl = origin_x.max(0);
        let ct = origin_y.max(0);
        let cr = origin_x.wrapping_add(src.width as i32).min(stage_w);
        let cb = origin_y.wrapping_add(src.height as i32).min(stage_h);
        if cr > cl && cb > ct {
            unsafe {
                (*c).cursor_rect = [cl, ct, cr, cb];
                (*c).cursor_rect_valid = true;
            }
        }
        let dst = unsafe { target(c) };
        for row in 0..src.height {
            for column in 0..src.width {
                let x = origin_x.wrapping_add(column as i32);
                let y = origin_y.wrapping_add(row as i32);
                if x >= 0 && y >= 0 && x < stage_w && y < stage_h {
                    let pixel = unsafe { dst.add((y as usize) * stage_w_usize + (x as usize)) };
                    let mask = src.pixels[(row as usize) * (src.width as usize) + (column as usize)];
                    unsafe {
                        *pixel = wc_resource_cursor_pixel(mask, *pixel);
                    }
                }
            }
        }
        return;
    }
    let mut builtin = zero_cursor_bitmap();
    let bitmap = unsafe { cursor_bitmap(c, d, cursor, &mut builtin) };
    if bitmap.is_null() {
        return;
    }
    let bm = unsafe { &*bitmap };
    let origin_x = pointer_x.wrapping_sub(i32::from(bm.hot_x));
    let origin_y = pointer_y.wrapping_sub(i32::from(bm.hot_y));
    let cl = origin_x.max(0);
    let ct = origin_y.max(0);
    let cr = origin_x.wrapping_add(DG_CURSOR_SIZE as i32).min(stage_w);
    let cb = origin_y.wrapping_add(DG_CURSOR_SIZE as i32).min(stage_h);
    if cr > cl && cb > ct {
        unsafe {
            (*c).cursor_rect = [cl, ct, cr, cb];
            (*c).cursor_rect_valid = true;
        }
    }
    let mut pixels = [0u16; 256];
    dg_cursor_pixels(bm, &mut pixels);
    let dst = unsafe { target(c) };
    for row in 0..CURSOR_SIZE {
        for column in 0..CURSOR_SIZE {
            let px = origin_x.wrapping_add(column as i32);
            let py = origin_y.wrapping_add(row as i32);
            let pixel = pixels[row * CURSOR_SIZE + column];
            if (pixel & 1) != 0 && px >= 0 && py >= 0 && px < stage_w && py < stage_h {
                unsafe {
                    *dst.add((py as usize) * stage_w_usize + (px as usize)) = from5551(pixel);
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_gpu_cursor_build(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    cursor: dg_cursor_t,
    pointer_x: c_int,
    pointer_y: c_int,
    out: *mut wc_gpu_cursor_t,
) {
    let out = unsafe { &mut *out };
    out.active = false;
    if cursor.image == 0 && cursor.resource == 200 {
        return;
    }
    if cursor.image == 0
        && (0..32).contains(&cursor.resource)
        && (unsafe { (*d).profile.source_cursor_mask } & (1u32 << (cursor.resource as u32))) != 0
    {
        let source = unsafe { wc_source_cursor(c, (*d).values, cursor.resource as u32) };
        if source.is_null() {
            return;
        }
        let src = unsafe { &*source };
        if src.width > 64 || src.height > 64 {
            return;
        }
        out.active = true;
        out.x = pointer_x.wrapping_sub(src.hot_x as i32);
        out.y = pointer_y.wrapping_sub(src.hot_y as i32);
        out.width = src.width;
        out.height = src.height;
        let key = 0x1_0000_0000u64 | u64::from(wc_resource_cursor_hash(src));
        if out.key != key {
            out.key = key;
            let count = (src.width as usize) * (src.height as usize);
            for i in 0..count {
                out.pixels[i] = match src.pixels[i] {
                    0 => 0xff00_0000,
                    1 => 0xffff_ffff,
                    3 => 0x8000_0000,
                    _ => 0,
                };
            }
        }
        return;
    }
    let mut builtin = zero_cursor_bitmap();
    let bitmap = unsafe { cursor_bitmap(c, d, cursor, &mut builtin) };
    if bitmap.is_null() {
        return;
    }
    let bm = unsafe { &*bitmap };
    out.active = true;
    out.x = pointer_x.wrapping_sub(i32::from(bm.hot_x));
    out.y = pointer_y.wrapping_sub(i32::from(bm.hot_y));
    out.width = DG_CURSOR_SIZE;
    out.height = DG_CURSOR_SIZE;
    let mut raw = [0u16; 256];
    dg_cursor_pixels(bm, &mut raw);
    let mut key: u64 = 14_695_981_039_346_656_037;
    for &w in &raw {
        key ^= u64::from(w);
        key = key.wrapping_mul(1_099_511_628_211);
    }
    if key == 0 {
        key = 1;
    }
    if out.key != key {
        out.key = key;
        for i in 0..256 {
            out.pixels[i] = if (raw[i] & 1) != 0 {
                from5551(raw[i])
            } else {
                0
            };
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_cursor_bitmap(
    c: *mut wc_t,
    v: *mut lv_runtime_t,
    m: *const dg_member_t,
    mask: *const dg_member_t,
    out: *mut dg_cursor_bitmap_t,
) -> bool {
    let mut pixels = [0u16; 256];
    let mut coverage = [0u16; 256];
    if !unsafe { native_cursor_plane(c, v, m, &mut pixels) }
        || (!mask.is_null() && !unsafe { native_cursor_plane(c, v, mask, &mut coverage) })
    {
        return false;
    }
    let color_cursor = unsafe { cursor_is_color(m) };
    let out_ref = unsafe { &mut *out };
    let ok = if color_cursor {
        unsafe {
            dg_cursor_color(
                out_ref,
                &pixels,
                u32::from((*m).width),
                u32::from((*m).height),
                i32::from((*m).reg_x),
                i32::from((*m).reg_y),
            )
        }
    } else {
        unsafe {
            dg_cursor_compose(
                out_ref,
                &pixels,
                u32::from((*m).width),
                u32::from((*m).height),
                if !mask.is_null() { Some(&coverage) } else { None },
                if !mask.is_null() {
                    u32::from((*mask).width)
                } else {
                    0
                },
                if !mask.is_null() {
                    u32::from((*mask).height)
                } else {
                    0
                },
                i32::from((*m).reg_x),
                i32::from((*m).reg_y),
            )
        }
    };
    if !ok {
        unsafe { lv_fail(v, c"unsupported color cursor bitmap".as_ptr()) };
    }
    ok
}
