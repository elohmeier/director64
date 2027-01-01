//! Text, rich-text, text-box chrome, selection, native buttons, and member
//! image/text readback for the software compositor.
//!
//! Replaces `runtime/compositor/compositor_text.c`.

use core::cell::UnsafeCell;
use core::ffi::{c_char, c_int, c_uint};
use core::ptr;

use crate::c_abi::{
    DG_BUTTON_CHECK, DG_BUTTON_PUSH, DG_FIELD_COLOR_ROOT, DG_FIELD_TEXT_ROOT,
    DG_TEXT_CLASSIC_FIELD, DG_TEXT_NO_WRAP, LV_COLOR, LV_VOID, WC_TEXT_SLOTS, dg_button_hilite,
    dg_button_kind, dg_film_transform_t, dg_member, dg_member_t, dg_pixel_image_t, dg_quad_uv,
    dg_runtime_t, dg_text_box_settings, dg_text_box_settings_t, dg_text_dimensions, dg_text_extra,
    dg_text_extra_t,
    dg_text_format_t, dg_text_formats, dg_text_style_t, lv_cstr, lv_fail, lv_integer,
    wc_alloc_gpu_id, wc_gpu_bitmap_t, wc_gpu_flush_cpu, wc_gpu_prepare_cpu, wc_image, wc_render,
    wc_t, wc_text_run_t, wc_text_style_t, wc_text_t,
};
use crate::c_alloc::{c_calloc, c_free, c_malloc};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ptr, dg_p_cap_text_box, dg_p_d85, dg_p_modern, lv_type,
};
use crate::director::imaging::{dg_rgba_blend, dg_stage_palette};

// ---------------------------------------------------------------------------
// Module-local static scratch buffers (mirroring C file/function statics)
// ---------------------------------------------------------------------------

struct SyncCell<T>(UnsafeCell<T>);
unsafe impl<T> Sync for SyncCell<T> {}

impl<T> SyncCell<T> {
    const fn new(value: T) -> Self {
        Self(UnsafeCell::new(value))
    }
    #[inline]
    fn get(&self) -> *mut T {
        self.0.get()
    }
}

const WC_LAYOUT_CHARS: usize = 4096;

const ZERO_TEXT_FORMAT: dg_text_format_t = dg_text_format_t {
    offset: 0,
    rgb: 0,
    font: 0,
    size: 0,
    face: 0,
    align: 0,
    ascent: 0,
    line_height: 0,
    char_spacing: 0,
    layout_flags: 0,
};

static UTF8_CONVERTED: SyncCell<[c_char; 8192]> = SyncCell::new([0; 8192]);
static LAYOUT_BOXES: SyncCell<[i16; WC_LAYOUT_CHARS * 4]> =
    SyncCell::new([0; WC_LAYOUT_CHARS * 4]);
static CHANGED_FORMATS: SyncCell<[dg_text_format_t; 4096]> =
    SyncCell::new([ZERO_TEXT_FORMAT; 4096]);
static SINGLE_FORMAT: SyncCell<dg_text_format_t> = SyncCell::new(ZERO_TEXT_FORMAT);
static ADJUSTED_FORMATS: SyncCell<[dg_text_format_t; 4096]> =
    SyncCell::new([ZERO_TEXT_FORMAT; 4096]);

// ---------------------------------------------------------------------------
// Inline compositor & film-transform helpers
// (from compositor_internal.h and film_transform.h)
// ---------------------------------------------------------------------------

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
unsafe fn wc_clip_rect(
    c: *const wc_t,
    l: &mut c_int,
    t: &mut c_int,
    r: &mut c_int,
    b: &mut c_int,
) {
    unsafe {
        let cl = (*c).clip_l;
        let ct = (*c).clip_t;
        let cr = (*c).clip_r;
        let cb = (*c).clip_b;
        if *l < cl {
            *l = cl;
        }
        if *t < ct {
            *t = ct;
        }
        if *r > cr {
            *r = cr;
        }
        if *b > cb {
            *b = cb;
        }
    }
}

#[inline]
const fn rgba(r: u32, g: u32, b: u32, a: u32) -> u32 {
    r | (g << 8) | (b << 16) | (a << 24)
}

#[inline]
const fn opaque_rgb(rgb: u32) -> u32 {
    rgba(rgb >> 16, (rgb >> 8) & 255, rgb & 255, 255)
}

#[inline]
unsafe fn blend(d: *mut u32, s: u32, alpha: u32) {
    unsafe {
        *d = dg_rgba_blend(*d, s, alpha);
    }
}

#[inline]
unsafe fn dg_film_transform_point(
    stack: *const dg_film_transform_t,
    count: u32,
    mut x: f32,
    mut y: f32,
    local_x: &mut f32,
    local_y: &mut f32,
) -> bool {
    for i in 0..(count as usize) {
        let t = unsafe { &*stack.add(i) };
        let mut u: f32 = 0.0;
        let mut v: f32 = 0.0;
        if unsafe { !dg_quad_uv(t.quad.as_ptr(), x, y, &mut u, &mut v) } {
            return false;
        }
        if t.flip_h {
            u = 1.0 - u;
        }
        if t.flip_v {
            v = 1.0 - v;
        }
        x = t.left + u * t.width;
        y = t.top + v * t.height;
    }
    *local_x = x;
    *local_y = y;
    true
}

#[inline]
unsafe fn dg_film_transform_bounds(
    outer: *const dg_film_transform_t,
    left: &mut c_int,
    top: &mut c_int,
    right: &mut c_int,
    bottom: &mut c_int,
) {
    let o = unsafe { &*outer };
    let mut l = o.quad[0];
    let mut t = o.quad[1];
    let mut r = l;
    let mut b = t;
    let mut i = 2usize;
    while i < 8 {
        if o.quad[i] < l {
            l = o.quad[i];
        }
        if o.quad[i] > r {
            r = o.quad[i];
        }
        if o.quad[i + 1] < t {
            t = o.quad[i + 1];
        }
        if o.quad[i + 1] > b {
            b = o.quad[i + 1];
        }
        i += 2;
    }
    *left = l.floor() as c_int;
    *top = t.floor() as c_int;
    *right = r.ceil() as c_int;
    *bottom = b.ceil() as c_int;
}

#[inline]
fn dg_film_transform_raster_aligned(t: &dg_film_transform_t) -> bool {
    !t.flip_h
        && !t.flip_v
        && t.left.floor() == t.left
        && t.top.floor() == t.top
        && t.width.floor() == t.width
        && t.height.floor() == t.height
        && t.quad[0].floor() == t.quad[0]
        && t.quad[1].floor() == t.quad[1]
        && t.quad[2] == t.quad[0] + t.width
        && t.quad[3] == t.quad[1]
        && t.quad[4] == t.quad[2]
        && t.quad[5] == t.quad[1] + t.height
        && t.quad[6] == t.quad[0]
        && t.quad[7] == t.quad[5]
}

#[inline]
unsafe fn dg_film_transform_separable(stack: *const dg_film_transform_t, count: u32) -> bool {
    for i in 0..(count as usize) {
        let t = unsafe { &*stack.add(i) };
        if !dg_film_transform_raster_aligned(t)
            || t.left.abs() > 65536.0
            || t.top.abs() > 65536.0
            || t.quad[0].abs() > 65536.0
            || t.quad[1].abs() > 65536.0
            || !(t.width > 0.0 && t.width <= 16384.0 && t.height > 0.0 && t.height <= 16384.0)
        {
            return false;
        }
    }
    true
}

#[inline]
unsafe fn film_destination_bounds(
    c: *const wc_t,
    l: &mut c_int,
    t: &mut c_int,
    r: &mut c_int,
    b: &mut c_int,
) {
    unsafe {
        if (*c).film_transform_count != 0 {
            dg_film_transform_bounds((*c).film_transform.as_ptr(), l, t, r, b);
        }
        wc_clip_rect(c, l, t, r, b);
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
unsafe fn wc_film_separable_rect(
    c: *const wc_t,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
    dx_out: &mut c_int,
    dy_out: &mut c_int,
    cl_out: &mut c_int,
    ct_out: &mut c_int,
    cr_out: &mut c_int,
    cb_out: &mut c_int,
) -> bool {
    unsafe {
        if (*c).film_transform_count == 0 {
            *dx_out = 0;
            *dy_out = 0;
            *cl_out = l;
            *ct_out = t;
            *cr_out = r;
            *cb_out = b;
            wc_clip_rect(c, cl_out, ct_out, cr_out, cb_out);
            return true;
        }
        if !dg_film_transform_separable((*c).film_transform.as_ptr(), (*c).film_transform_count) {
            return false;
        }
        let mut dx: i64 = 0;
        let mut dy: i64 = 0;
        let mut fl: i64 = i64::from(l);
        let mut ft: i64 = i64::from(t);
        let mut fr: i64 = i64::from(r);
        let mut fb: i64 = i64::from(b);
        let mut i = (*c).film_transform_count as usize;
        while i > 0 {
            i -= 1;
            let f = &(*c).film_transform[i];
            let sx = (f.quad[0] as i64) - (f.left as i64);
            let sy = (f.quad[1] as i64) - (f.top as i64);
            dx += sx;
            dy += sy;
            fl += sx;
            fr += sx;
            ft += sy;
            fb += sy;
            if fl < (f.quad[0] as i64) {
                fl = f.quad[0] as i64;
            }
            if ft < (f.quad[1] as i64) {
                ft = f.quad[1] as i64;
            }
            if fr > (f.quad[4] as i64) {
                fr = f.quad[4] as i64;
            }
            if fb > (f.quad[5] as i64) {
                fb = f.quad[5] as i64;
            }
        }
        if fl < i64::from((*c).clip_l) {
            fl = i64::from((*c).clip_l);
        }
        if ft < i64::from((*c).clip_t) {
            ft = i64::from((*c).clip_t);
        }
        if fr > i64::from((*c).clip_r) {
            fr = i64::from((*c).clip_r);
        }
        if fb > i64::from((*c).clip_b) {
            fb = i64::from((*c).clip_b);
        }
        *dx_out = dx as c_int;
        *dy_out = dy as c_int;
        *cl_out = fl as c_int;
        *ct_out = ft as c_int;
        *cr_out = fr as c_int;
        *cb_out = fb as c_int;
        true
    }
}

/// Concatenate byte slices into a NUL-terminated fixed C `char` buffer, truncating safely.
fn write_c_parts(dst: &mut [c_char], parts: &[&[u8]]) {
    if dst.is_empty() {
        return;
    }
    let cap = dst.len() - 1;
    let mut pos = 0usize;
    for part in parts {
        let take = part.len().min(cap - pos);
        for i in 0..take {
            dst[pos + i] = part[i] as c_char;
        }
        pos += take;
        if pos == cap {
            break;
        }
    }
    dst[pos] = 0;
}

// ---------------------------------------------------------------------------
// UTF-8 normalization, hashing, and layout queries
// ---------------------------------------------------------------------------

unsafe fn text_is_utf8(text: *const c_char) -> bool {
    let mut s = text as *const u8;
    unsafe {
        while *s != 0 {
            let b = *s;
            if b < 0x80 {
                s = s.add(1);
                continue;
            }
            let extra: usize = if (b & 0xe0) == 0xc0 {
                1
            } else if (b & 0xf0) == 0xe0 {
                2
            } else if (b & 0xf8) == 0xf0 {
                3
            } else {
                0
            };
            if extra == 0 {
                return false;
            }
            for i in 1..=extra {
                if (*s.add(i) & 0xc0) != 0x80 {
                    return false;
                }
            }
            s = s.add(extra + 1);
        }
    }
    true
}

unsafe fn text_key(
    text: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
) -> u32 {
    let mut hash: u32 = 2166136261;
    let mut p = text as *const u8;
    unsafe {
        while *p != 0 {
            hash = (hash ^ u32::from(*p)).wrapping_mul(16777619);
            p = p.add(1);
        }
        hash = (hash ^ (width as u32)).wrapping_mul(16777619);
        hash = (hash ^ (height as u32)).wrapping_mul(16777619);
        if !style.is_null() {
            let st = &*style;
            hash = (hash ^ st.font).wrapping_mul(16777619);
            hash = (hash ^ st.size).wrapping_mul(16777619);
            hash = (hash ^ st.align).wrapping_mul(16777619);
            hash = (hash ^ (st.ascent as u32)).wrapping_mul(16777619);
            hash = (hash ^ (st.line_height as u32)).wrapping_mul(16777619);
            hash = (hash ^ st.face).wrapping_mul(16777619);
        }
    }
    hash
}

/// Recovered text is UTF-8; legacy FileIO/key strings use Windows-1252.
/// Preserve its Euro/punctuation mappings rather than treating bytes 0x80..0x9f
/// as Latin-1 controls when a selected CAR file contains those characters.
unsafe fn utf8_text(text: *const c_char) -> *const c_char {
    const WESTERN: [u16; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
        0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
    ];
    if text.is_null() {
        return c"".as_ptr();
    }
    unsafe {
        if text_is_utf8(text) {
            return text;
        }
        let converted = &mut *UTF8_CONVERTED.get();
        let mut at = 0usize;
        let mut p = text as *const u8;
        while *p != 0 && at + 3 < converted.len() {
            let b = *p;
            let cp: u32 = if (0x80..0xa0).contains(&b) {
                u32::from(WESTERN[(b - 0x80) as usize])
            } else {
                u32::from(b)
            };
            if cp < 0x80 {
                converted[at] = cp as c_char;
                at += 1;
            } else if cp < 0x800 {
                converted[at] = (0xc0 | (cp >> 6)) as u8 as c_char;
                at += 1;
                converted[at] = (0x80 | (cp & 0x3f)) as u8 as c_char;
                at += 1;
            } else {
                converted[at] = (0xe0 | (cp >> 12)) as u8 as c_char;
                at += 1;
                converted[at] = (0x80 | ((cp >> 6) & 0x3f)) as u8 as c_char;
                at += 1;
                converted[at] = (0x80 | (cp & 0x3f)) as u8 as c_char;
                at += 1;
            }
            p = p.add(1);
        }
        converted[at] = 0;
        converted.as_ptr()
    }
}

unsafe fn text_layout(
    c: *mut wc_t,
    text: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
) -> c_int {
    unsafe {
        let Some(layout_fn) = (*c).host.layout else {
            return 0;
        };
        let boxes = (*LAYOUT_BOXES.get()).as_mut_ptr();
        let count = layout_fn(
            (*c).host.ctx,
            text,
            width,
            height,
            style,
            boxes,
            WC_LAYOUT_CHARS as c_int,
        );
        if count < 0 {
            0
        } else if count > WC_LAYOUT_CHARS as c_int {
            WC_LAYOUT_CHARS as c_int
        } else {
            count
        }
    }
}

// ---------------------------------------------------------------------------
// Text drawing & caching
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_draw_text(
    c: *mut wc_t,
    mut text: *const c_char,
    style: *const wc_text_style_t,
    color: u32,
    alpha: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
    runs: *const wc_text_run_t,
    run_count: c_uint,
    mut scroll: c_int,
) -> bool {
    unsafe {
        let width = r - l;
        let visible_height = b - t;
        if scroll < 0 {
            scroll = 0;
        }
        if scroll > 4096 {
            return false;
        }
        let height = visible_height + scroll;
        if text.is_null() || *text == 0 || width <= 0 || height <= 0 {
            return true;
        }
        let Some(host_text) = (*c).host.text else {
            return false;
        };
        if width > 4096 || height > 4096 {
            return false;
        }
        text = utf8_text(text);
        let mut key = text_key(text, width, height, style);
        for i in 0..(run_count as usize) {
            key = (key ^ (*runs.add(i)).offset).wrapping_mul(16777619);
        }
        key = (key ^ run_count).wrapping_mul(16777619);

        let mut slot: *mut wc_text_t = ptr::null_mut();
        let mut oldest: *mut wc_text_t = (*c).texts.as_mut_ptr();
        for i in 0..(WC_TEXT_SLOTS as usize) {
            let entry = (*c).texts.as_mut_ptr().add(i);
            if !(*entry).coverage.is_null()
                && (*entry).key == key
                && (*entry).width == width
                && (*entry).height == height
            {
                slot = entry;
                break;
            }
            if ((*entry).coverage.is_null() && (*entry).rgba.is_null())
                || (*entry).last < (*oldest).last
            {
                oldest = entry;
            }
        }
        if slot.is_null() {
            slot = oldest;
            if (*slot).gpu_id != 0
                && let Some(evict) = (*c).gpu.evict_texture
            {
                evict((*c).gpu.ctx, (*slot).gpu_id);
            }
            c_free((*slot).coverage);
            c_free((*slot).runs);
            c_free((*slot).rgba as *mut u8);
            (*slot).rgba = ptr::null_mut();
            c_free((*slot).gpu_rgba as *mut u8);
            (*slot).gpu_rgba = ptr::null_mut();
            (*slot).gpu_id = 0;
            (*slot).gpu_color = 0;
            (*slot).runs = ptr::null_mut();
            let total = (width as usize) * (height as usize);
            (*slot).coverage = c_calloc(total, 1);
            if (*slot).coverage.is_null()
                || !host_text((*c).host.ctx, text, width, height, style, (*slot).coverage)
            {
                c_free((*slot).coverage);
                (*slot).coverage = ptr::null_mut();
                return false;
            }
            (*slot).key = key;
            (*slot).width = width;
            (*slot).height = height;
            // Colour runs: each character's box takes its run's colour.
            let count = if run_count != 0 {
                text_layout(c, text, width, height, style)
            } else {
                0
            };
            if count != 0 {
                (*slot).runs = c_calloc(total, 1);
                if !(*slot).runs.is_null() {
                    let boxes = &*LAYOUT_BOXES.get();
                    let mut run: u32 = 0;
                    for i in 0..count {
                        while run + 1 < run_count && (*runs.add((run + 1) as usize)).offset <= i as u32
                        {
                            run += 1;
                        }
                        if (*runs.add(run as usize)).offset > i as u32 {
                            continue;
                        }
                        let base = (i as usize) * 4;
                        let bx = c_int::from(boxes[base]);
                        let by = c_int::from(boxes[base + 1]);
                        let bw = c_int::from(boxes[base + 2]);
                        let bh = c_int::from(boxes[base + 3]);
                        let y_start = if by < 0 { 0 } else { by };
                        let y_end = (by + bh).min(height);
                        let x_start = if bx < 0 { 0 } else { bx };
                        let x_end = (bx + bw).min(width);
                        for y in y_start..y_end {
                            for x in x_start..x_end {
                                *(*slot).runs.add((y as usize) * (width as usize) + (x as usize)) =
                                    (run + 1) as u8;
                            }
                        }
                    }
                }
            }
        }
        (*slot).last = (*c).serial;
        if (*c).gpu_scene_open
            && (*c).target.is_null()
            && let Some(draw_bitmap) = (*c).gpu.draw_bitmap
        {
            let (mut fdx, mut fdy, mut cl, mut ct, mut cr, mut cb) = (0, 0, l, t, r, b);
            if wc_film_separable_rect(
                c, l, t, r, b, &mut fdx, &mut fdy, &mut cl, &mut ct, &mut cr, &mut cb,
            ) {
                if cr <= cl || cb <= ct {
                    return true;
                }
                let mut color_sig = color & 0x00ff_ffff;
                if run_count != 0 {
                    let mut h = color_sig ^ 0x9e37_79b9;
                    for i in 0..(run_count as usize) {
                        h = (h ^ (*runs.add(i)).rgb).wrapping_mul(16777619);
                    }
                    color_sig = h | 0x0100_0000;
                }
                if (*slot).gpu_rgba.is_null() || (*slot).gpu_color != color_sig {
                    let total = (width as usize) * (height as usize);
                    if (*slot).gpu_rgba.is_null() {
                        (*slot).gpu_rgba =
                            c_malloc(total * core::mem::size_of::<u32>()) as *mut u32;
                    }
                    if !(*slot).gpu_rgba.is_null() {
                        if (*slot).gpu_id != 0
                            && let Some(evict) = (*c).gpu.evict_texture
                        {
                            evict((*c).gpu.ctx, (*slot).gpu_id);
                        }
                        (*slot).gpu_id = wc_alloc_gpu_id(c);
                        (*slot).gpu_color = color_sig;
                        let cov = (*slot).coverage;
                        let rp = (*slot).runs;
                        let dst = (*slot).gpu_rgba;
                        for i in 0..total {
                            let cv = u32::from(*cov.add(i));
                            if cv == 0 {
                                *dst.add(i) = 0;
                            } else {
                                let run = if !rp.is_null() {
                                    u32::from(*rp.add(i))
                                } else {
                                    0
                                };
                                let rgb = if run != 0 && run <= run_count {
                                    (*runs.add((run - 1) as usize)).rgb
                                } else {
                                    color
                                };
                                *dst.add(i) = (rgb & 0x00ff_ffff) | (cv << 24);
                            }
                        }
                    }
                }
                if !(*slot).gpu_rgba.is_null() {
                    let cmd = wc_gpu_bitmap_t {
                        tex_id: (*slot).gpu_id,
                        pixels: (*slot).gpu_rgba,
                        width: width as c_uint,
                        height: height as c_uint,
                        stride: width as c_uint,
                        source_width: width as c_uint,
                        source_height: visible_height as c_uint,
                        source_x: 0,
                        source_y: -scroll,
                        dst_l: l + fdx,
                        dst_t: t + fdy,
                        dst_r: r + fdx,
                        dst_b: b + fdy,
                        clip_l: cl,
                        clip_t: ct,
                        clip_r: cr,
                        clip_b: cb,
                        ink: 8,
                        opacity: if alpha >= 255 {
                            100
                        } else {
                            (alpha * 100 + 127) / 255
                        },
                        fore_rgb: 0,
                        back_rgb: 0x00ff_ffff,
                        ink36_key_rgb: 0,
                        ink36_fore_rgb: 0,
                        depth: 0,
                        d85: false,
                        force_opaque: false,
                        is_ink36: false,
                        colorize: false,
                        flip_h: false,
                        flip_v: false,
                        has_quad: false,
                        quad: [0.0; 8],
                    };
                    wc_gpu_flush_cpu(c);
                    if draw_bitmap((*c).gpu.ctx, &cmd) {
                        return true;
                    }
                }
                wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
            }
        }
        if (*c).film_transform_count != 0 {
            let (mut cl, mut ct, mut cr, mut cb) = (l, t, r, b);
            film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
            wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
            let dst_base = target(c);
            let stage_w = (*c).width as usize;
            let cov = (*slot).coverage;
            let rp = (*slot).runs;
            for y in ct..cb {
                for x in cl..cr {
                    let mut px = 0.0f32;
                    let mut py = 0.0f32;
                    if !dg_film_transform_point(
                        (*c).film_transform.as_ptr(),
                        (*c).film_transform_count,
                        (x as f32) + 0.5,
                        (y as f32) + 0.5,
                        &mut px,
                        &mut py,
                    ) || px < l as f32
                        || py < t as f32
                        || px >= r as f32
                        || py >= b as f32
                    {
                        continue;
                    }
                    let sx = (px - l as f32) as u32;
                    let sy = ((py - t as f32) as u32).wrapping_add(scroll as u32);
                    let idx = (sy as usize) * (width as usize) + (sx as usize);
                    let coverage = u32::from(*cov.add(idx));
                    let run = if !rp.is_null() {
                        u32::from(*rp.add(idx))
                    } else {
                        0
                    };
                    if coverage != 0 {
                        let rgb = if run != 0 && run <= run_count {
                            (*runs.add((run - 1) as usize)).rgb
                        } else {
                            color
                        };
                        blend(
                            dst_base.add((y as usize) * stage_w + (x as usize)),
                            rgb,
                            coverage * alpha / 255,
                        );
                    }
                }
            }
            return true;
        }
        let dst_base = target(c);
        let stage_w = (*c).width as usize;
        let cov = (*slot).coverage;
        let rp = (*slot).runs;
        let y_start = (0).max((*c).clip_t - t);
        let y_end = visible_height.min((*c).clip_b - t);
        let x_start = (0).max((*c).clip_l - l);
        let x_end = width.min((*c).clip_r - l);
        if y_start < y_end && x_start < x_end {
            for y in y_start..y_end {
                let src_row = ((y + scroll) as usize) * (width as usize);
                let dst_row = ((t + y) as usize) * stage_w;
                for x in x_start..x_end {
                    let idx = src_row + (x as usize);
                    let coverage = u32::from(*cov.add(idx));
                    if coverage != 0 {
                        let run = if !rp.is_null() {
                            u32::from(*rp.add(idx))
                        } else {
                            0
                        };
                        let rgb = if run != 0 && run <= run_count {
                            (*runs.add((run - 1) as usize)).rgb
                        } else {
                            color
                        };
                        let eff = if alpha == 255 {
                            coverage
                        } else {
                            crate::director::imaging::dg_div255(coverage * alpha)
                        };
                        blend(dst_base.add(dst_row + ((l + x) as usize)), rgb, eff);
                    }
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Font resolution & member text style / formats
// ---------------------------------------------------------------------------

unsafe fn text_font_name(a: *const c_char, b: *const c_char) -> bool {
    unsafe {
        let mut ab = cstr_bytes(a);
        let mut bb = cstr_bytes(b);
        while let Some(&last) = ab.last() {
            if last == b' ' || last == b'*' {
                ab = &ab[..ab.len() - 1];
            } else {
                break;
            }
        }
        while let Some(&last) = bb.last() {
            if last == b' ' || last == b'*' {
                bb = &bb[..bb.len() - 1];
            } else {
                break;
            }
        }
        if ab.len() != bb.len() {
            return false;
        }
        ab.eq_ignore_ascii_case(bb)
    }
}

unsafe fn text_font_style(
    d: *mut dg_runtime_t,
    name: *const c_char,
    size: c_uint,
) -> *const dg_text_style_t {
    if d.is_null() {
        return ptr::null();
    }
    let mut best: *const dg_text_style_t = ptr::null();
    let mut distance: u32 = u32::MAX;
    unsafe {
        for file in 0..((*d).loaded_count as usize) {
            let movie = (*d).loaded[file];
            if movie.is_null() {
                continue;
            }
            for i in 0..usize::from((*movie).member_count) {
                let candidate = (*movie).members.add(i);
                let styles = [(*candidate).text_style, (*candidate).text_insert_style];
                for st in styles {
                    if !st.is_null()
                        && (*st).font_id != 0
                        && !(*st).font_name.is_null()
                        && text_font_name((*st).font_name, name)
                    {
                        let delta = u32::from((*st).size).abs_diff(size);
                        if delta < distance {
                            best = st;
                            distance = delta;
                        }
                    }
                }
            }
        }
    }
    best
}

unsafe fn fallback_font_style(d: *mut dg_runtime_t, size: c_uint) -> *const dg_text_style_t {
    unsafe {
        let matched = text_font_style(d, c"Arial".as_ptr(), size);
        if !matched.is_null() {
            return matched;
        }
        if d.is_null() {
            return ptr::null();
        }
        let mut best: *const dg_text_style_t = ptr::null();
        let mut distance: u32 = u32::MAX;
        for file in 0..((*d).loaded_count as usize) {
            let movie = (*d).loaded[file];
            if movie.is_null() {
                continue;
            }
            for i in 0..usize::from((*movie).member_count) {
                let candidate = (*movie).members.add(i);
                let styles = [(*candidate).text_style, (*candidate).text_insert_style];
                for st in styles {
                    if !st.is_null() && (*st).font_id != 0 {
                        let delta = u32::from((*st).size).abs_diff(size);
                        if delta < distance {
                            best = st;
                            distance = delta;
                        }
                    }
                }
            }
        }
        best
    }
}

/// The style a text member sets in: its authored one, or NULL for the
/// builtin monospace font.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_member_text_style(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    authored: *mut wc_text_style_t,
    scroll: *mut c_int,
) -> *const wc_text_style_t {
    unsafe {
        *scroll = 0;
        if d.is_null() || !dg_p_modern(&(*d).profile) {
            return ptr::null();
        }
        let mut st = (*m).text_style;
        let mut font: *const c_char = ptr::null();
        let mut size: c_uint = 0;
        let mut align: c_uint = 0;
        let mut face: c_uint = if (*m).text_format_count != 0 {
            c_uint::from((*(*m).text_formats).face)
        } else {
            0
        };
        for j in 0..((*d).field_count as usize) {
            if (*d).field_members[j] == (*m).id {
                *scroll = (*d).field_scroll[j];
                font = if (*d).field_font_changed[j] {
                    (*d).field_fonts[j].as_ptr()
                } else {
                    ptr::null()
                };
                size = if (*d).field_size_changed[j] {
                    if (*d).field_sizes[j] != 0 {
                        c_uint::from((*d).field_sizes[j])
                    } else {
                        12
                    }
                } else {
                    0
                };
                align = c_uint::from((*d).field_align[j]);
                if (*d).field_face_changed[j] {
                    face = c_uint::from((*d).field_faces[j]);
                } else if (*d).field_text_changed[j] && (*m).text_format_count != 0 {
                    face = c_uint::from(
                        (*(*m).text_formats.add(usize::from((*m).text_format_count) - 1)).face,
                    );
                }
                if (*d).field_text_changed[j] && !(*m).text_insert_style.is_null() {
                    st = (*m).text_insert_style;
                }
                break;
            }
        }
        if !st.is_null() || !font.is_null() || size != 0 || align != 0 || face != 0 {
            *authored = if !st.is_null() {
                wc_text_style_t {
                    font: c_uint::from((*st).font_id),
                    size: c_uint::from((*st).size),
                    align: c_uint::from((*st).align),
                    ascent: c_int::from((*st).ascent),
                    line_height: c_int::from((*st).line_height),
                    face,
                }
            } else {
                wc_text_style_t {
                    font: 0,
                    size: 12,
                    align: 0,
                    ascent: 12,
                    line_height: 15,
                    face,
                }
            };
            if size != 0 {
                let old = if (*authored).size != 0 {
                    (*authored).size
                } else {
                    12
                };
                (*authored).ascent =
                    (((*authored).ascent as u32).wrapping_mul(size).wrapping_add(old / 2) / old)
                        as c_int;
                (*authored).line_height = (((*authored).line_height as u32)
                    .wrapping_mul(size)
                    .wrapping_add(old / 2)
                    / old) as c_int;
                (*authored).size = size;
            }
            if align != 0 {
                (*authored).align = align - 1;
            }
            for j in 0..((*d).field_count as usize) {
                if (*d).field_members[j] == (*m).id && (*d).field_line_space[j] > 0 {
                    (*authored).line_height = c_int::from((*d).field_line_space[j]);
                }
            }
            if !font.is_null() && *font != 0 {
                let mut matched = text_font_style(d, font, (*authored).size);
                // Original 8.5 retains an unavailable requested .font while rendering its
                // Windows Arial fallback. Use that recovered face, never an unrelated
                // member's previous font or the host browser's implicit fallback.
                if matched.is_null() && dg_p_d85(&(*d).profile) {
                    matched = text_font_style(d, c"Arial".as_ptr(), (*authored).size);
                    if !matched.is_null()
                        && let Some(trace_fn) = (*d).platform.trace
                    {
                        let mut note = [0 as c_char; 160];
                        write_c_parts(
                            &mut note,
                            &[b"TEXT_FONT_FALLBACK requested=", cstr_bytes(font), b" rendered=Arial"],
                        );
                        trace_fn((*d).context, note.as_ptr());
                    }
                }
                if matched.is_null() || (*matched).font_id == 0 {
                    let mut message = [0 as c_char; 160];
                    write_c_parts(
                        &mut message,
                        &[
                            b"requested text font is absent from the recovered font inventory: ",
                            cstr_bytes(font),
                        ],
                    );
                    lv_fail((*d).values, message.as_ptr());
                    (*authored).font = 0;
                } else {
                    let base: c_int = if (*matched).size != 0 {
                        c_int::from((*matched).size)
                    } else {
                        12
                    };
                    (*authored).font = c_uint::from((*matched).font_id);
                    (*authored).ascent =
                        (c_int::from((*matched).ascent) * ((*authored).size as c_int) + base / 2)
                            / base;
                    (*authored).line_height = (c_int::from((*matched).line_height)
                        * ((*authored).size as c_int)
                        + base / 2)
                        / base;
                }
            }
            if (*authored).font == 0 && !(*(*d).values).failed {
                // Unembedded system fonts (e.g. Comic Sans MS in Loewenzahn Advent) carry
                // font_id 0; resolve them to the movie's recovered Arial/embedded face
                // rather than passing invalid font id 0 to the host rasterizer.
                let fb = fallback_font_style(d, (*authored).size);
                if !fb.is_null() && (*fb).font_id != 0 {
                    (*authored).font = c_uint::from((*fb).font_id);
                    if !st.is_null()
                        && !(*st).font_name.is_null()
                        && let Some(trace_fn) = (*d).platform.trace
                    {
                        let mut note = [0 as c_char; 160];
                        let rendered = if !(*fb).font_name.is_null() {
                            cstr_bytes((*fb).font_name)
                        } else {
                            b"embedded"
                        };
                        write_c_parts(
                            &mut note,
                            &[
                                b"TEXT_FONT_FALLBACK requested=",
                                cstr_bytes((*st).font_name),
                                b" rendered=",
                                rendered,
                            ],
                        );
                        trace_fn((*d).context, note.as_ptr());
                    }
                } else {
                    return ptr::null();
                }
            }
            return authored;
        }
        ptr::null()
    }
}

/// Whole-field style mutations retain the other initial character styles.
/// Replacing the text adopts its insertion style and no longer uses the old
/// character ranges. Hosts receive the same normalized styles for images,
/// stage rendering and character geometry.
unsafe fn member_text_formats_base(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
    base: *const wc_text_style_t,
    count: *mut c_uint,
) -> *const dg_text_format_t {
    unsafe {
        let live = dg_text_formats(d, (*m).id, count);
        if !live.is_null() {
            return live;
        }
        *count = c_uint::from((*m).text_format_count);
        if (*m).text_formats.is_null()
            || (*m).text_format_count == 0
            || (*m).text_format_count > 4096
            || (*m).text.is_null()
            || text.is_null()
            || !cstr_eq_ptr((*m).text, text)
        {
            return ptr::null();
        }
        for j in 0..((*d).field_count as usize) {
            if (*d).field_members[j] == (*m).id {
                if (*d).field_text_changed[j] {
                    return ptr::null();
                }
                let color = (*(*d).values).roots[(DG_FIELD_COLOR_ROOT as usize) + j];
                if !(*d).field_font_changed[j]
                    && !(*d).field_size_changed[j]
                    && (*d).field_align[j] == 0
                    && !(*d).field_face_changed[j]
                    && lv_type(color) == LV_VOID
                {
                    return (*m).text_formats;
                }
                let n_fmt = usize::from((*m).text_format_count);
                let changed = &mut *CHANGED_FORMATS.get();
                ptr::copy_nonoverlapping((*m).text_formats, changed.as_mut_ptr(), n_fmt);
                for f in &mut changed[..n_fmt] {
                    let old: c_int = if f.size != 0 { c_int::from(f.size) } else { 12 };
                    if (*d).field_size_changed[j] {
                        f.size = (*d).field_sizes[j];
                        let effective: c_int = if f.size != 0 { c_int::from(f.size) } else { 12 };
                        f.ascent = ((c_int::from(f.ascent) * effective + old / 2) / old) as i16;
                        f.line_height =
                            ((c_int::from(f.line_height) * effective + old / 2) / old) as i16;
                    }
                    if (*d).field_font_changed[j] && !base.is_null() {
                        let n: c_int = if (*base).size != 0 {
                            (*base).size as c_int
                        } else {
                            12
                        };
                        f.font = (*base).font as u8;
                        let effective: c_int = if f.size != 0 { c_int::from(f.size) } else { 12 };
                        f.ascent = (((*base).ascent * effective + n / 2) / n) as i16;
                        f.line_height = (((*base).line_height * effective + n / 2) / n) as i16;
                    }
                    if (*d).field_align[j] != 0 {
                        f.align = (*d).field_align[j] - 1;
                    }
                    if (*d).field_face_changed[j] {
                        f.face = (*d).field_faces[j];
                    }
                    if lv_type(color) != LV_VOID {
                        let n = lv_integer((*d).values, color) as u32;
                        let palette = dg_stage_palette(d);
                        f.rgb = if lv_type(color) == LV_COLOR || n > 255 || palette.is_null() {
                            n
                        } else {
                            *palette.add(n as usize)
                        };
                    }
                }
                return changed.as_ptr();
            }
        }
        (*m).text_formats
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_member_text_formats(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
    base: *const wc_text_style_t,
    count: *mut c_uint,
) -> *const dg_text_format_t {
    unsafe {
        let mut formats = member_text_formats_base(d, m, text, base, count);
        let mut flags: u32 = 0;
        if dg_p_cap_text_box(&(*d).profile) {
            let mut box_cfg: dg_text_box_settings_t = core::mem::zeroed();
            flags = if (*m).text_box_present {
                DG_TEXT_CLASSIC_FIELD
            } else {
                0
            };
            if dg_text_box_settings(d, (*m).id, &mut box_cfg) && !box_cfg.wrap {
                flags |= DG_TEXT_NO_WRAP;
            }
            if flags != 0 && formats.is_null() && !base.is_null() && (*base).font != 0 {
                let source = if !(*m).text_insert_style.is_null() {
                    (*m).text_insert_style
                } else {
                    (*m).text_style
                };
                let mut rgb = if !source.is_null() { (*source).color } else { 0 };
                for i in 0..((*d).field_count as usize) {
                    if (*d).field_members[i] == (*m).id {
                        let color = (*(*d).values).roots[(DG_FIELD_COLOR_ROOT as usize) + i];
                        if lv_type(color) != LV_VOID {
                            let n = lv_integer((*d).values, color) as u32;
                            let palette = dg_stage_palette(d);
                            rgb = if lv_type(color) == LV_COLOR || n > 255 || palette.is_null() {
                                n
                            } else {
                                *palette.add(n as usize)
                            };
                        }
                        break;
                    }
                }
                let single = SINGLE_FORMAT.get();
                *single = dg_text_format_t {
                    offset: 0,
                    rgb,
                    font: (*base).font as u8,
                    size: (*base).size as u8,
                    face: (*base).face as u8,
                    align: (*base).align as u8,
                    ascent: (*base).ascent as i16,
                    line_height: (*base).line_height as i16,
                    char_spacing: 0,
                    layout_flags: 0,
                };
                formats = single;
                *count = 1;
            }
        }
        if formats.is_null() || *count == 0 || *count > 4096 {
            return formats;
        }
        let n_fmt = *count as usize;
        let mut need_font = false;
        for i in 0..n_fmt {
            if (*formats.add(i)).font == 0 {
                need_font = true;
                break;
            }
        }
        if flags == 0 && !need_font {
            return formats;
        }
        let adjusted = &mut *ADJUSTED_FORMATS.get();
        ptr::copy_nonoverlapping(formats, adjusted.as_mut_ptr(), n_fmt);
        let mut cached_sz: c_uint = 0;
        let mut cached_font: u8 = 0;
        for f in &mut adjusted[..n_fmt] {
            if flags != 0 {
                f.layout_flags |= flags as u16;
            }
            if f.font == 0 {
                let sz = if f.size != 0 { c_uint::from(f.size) } else { 12 };
                if sz == cached_sz && cached_font != 0 {
                    f.font = cached_font;
                } else {
                    let fb = fallback_font_style(d, sz);
                    if fb.is_null() || (*fb).font_id == 0 {
                        *count = 0;
                        return ptr::null();
                    }
                    cached_sz = sz;
                    cached_font = (*fb).font_id;
                    f.font = cached_font;
                }
            }
        }
        adjusted.as_ptr()
    }
}

unsafe fn member_layout(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
    width: c_int,
    height: c_int,
    style: *const wc_text_style_t,
) -> c_int {
    unsafe {
        let mut format_count: c_uint = 0;
        let formats = wc_member_text_formats(d, m, text, style, &mut format_count);
        if formats.is_null() {
            return text_layout(c, utf8_text(text), width, height, style);
        }
        let Some(rich_layout) = (*c).host.rich_layout else {
            lv_fail((*d).values, c"formatted text layout service unavailable".as_ptr());
            return 0;
        };
        let boxes = (*LAYOUT_BOXES.get()).as_mut_ptr();
        let n = rich_layout(
            (*c).host.ctx,
            utf8_text(text),
            width,
            height,
            formats,
            format_count,
            boxes,
            WC_LAYOUT_CHARS as c_int,
        );
        if n < 0 {
            0
        } else if n > WC_LAYOUT_CHARS as c_int {
            WC_LAYOUT_CHARS as c_int
        } else {
            n
        }
    }
}

// ---------------------------------------------------------------------------
// Text-box chrome (background, border, drop shadow)
// ---------------------------------------------------------------------------

unsafe fn text_box_plane(
    c: *mut wc_t,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
    rgb: u32,
    alpha: c_uint,
) {
    unsafe {
        let (mut cl, mut ct, mut cr, mut cb) = (l, t, r, b);
        film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
        if cr <= cl || cb <= ct {
            return;
        }
        if (*c).gpu_scene_open && (*c).target.is_null() {
            let (mut fdx, mut fdy, mut gcl, mut gct, mut gcr, mut gcb) = (0, 0, cl, ct, cr, cb);
            if wc_film_separable_rect(
                c, l, t, r, b, &mut fdx, &mut fdy, &mut gcl, &mut gct, &mut gcr, &mut gcb,
            ) {
                if gcr <= gcl || gcb <= gct {
                    return;
                }
                if alpha >= 255
                    && let Some(clear_rect) = (*c).gpu.clear_rect
                {
                    wc_gpu_flush_cpu(c);
                    clear_rect(
                        (*c).gpu.ctx,
                        gcl,
                        gct,
                        gcr,
                        gcb,
                        (rgb & 0x00ff_ffff) | 0xff00_0000,
                    );
                    return;
                }
                if alpha > 0
                    && let Some(draw_bitmap) = (*c).gpu.draw_bitmap
                {
                    let solid = (rgb & 0x00ff_ffff) | ((alpha & 255) << 24);
                    let cmd = wc_gpu_bitmap_t {
                        tex_id: 0,
                        pixels: &solid,
                        width: 1,
                        height: 1,
                        stride: 1,
                        source_width: 1,
                        source_height: 1,
                        source_x: 0,
                        source_y: 0,
                        dst_l: gcl,
                        dst_t: gct,
                        dst_r: gcr,
                        dst_b: gcb,
                        clip_l: gcl,
                        clip_t: gct,
                        clip_r: gcr,
                        clip_b: gcb,
                        ink: 8,
                        opacity: 100,
                        fore_rgb: 0,
                        back_rgb: 0x00ff_ffff,
                        ink36_key_rgb: 0,
                        ink36_fore_rgb: 0,
                        depth: 0,
                        d85: false,
                        force_opaque: false,
                        is_ink36: false,
                        colorize: false,
                        flip_h: false,
                        flip_v: false,
                        has_quad: false,
                        quad: [0.0; 8],
                    };
                    wc_gpu_flush_cpu(c);
                    if draw_bitmap((*c).gpu.ctx, &cmd) {
                        return;
                    }
                }
            }
            wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
        }
        let dst_base = target(c);
        let stage_w = (*c).width as usize;
        for y in ct..cb {
            for x in cl..cr {
                let mut px = (x as f32) + 0.5;
                let mut py = (y as f32) + 0.5;
                if (*c).film_transform_count != 0
                    && !dg_film_transform_point(
                        (*c).film_transform.as_ptr(),
                        (*c).film_transform_count,
                        px,
                        py,
                        &mut px,
                        &mut py,
                    )
                {
                    continue;
                }
                if px >= l as f32 && px < r as f32 && py >= t as f32 && py < b as f32 {
                    blend(
                        dst_base.add((y as usize) * stage_w + (x as usize)),
                        rgb,
                        alpha,
                    );
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_draw_text_box(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    ink: c_uint,
    alpha: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
) {
    unsafe {
        let mut box_cfg: dg_text_box_settings_t = core::mem::zeroed();
        if !dg_text_box_settings(d, (*m).id, &mut box_cfg) || !box_cfg.present {
            return;
        }
        // The original field's rect/pageHeight measure its text area, independent
        // of chrome. Horizontal gutters surround it; vertical gutter is shared
        // above/below. The border and positive shadow lie outside that area.
        let gl = box_cfg.margin as c_int;
        let gt = (box_cfg.margin as c_int) / 2;
        let gb = (box_cfg.margin as c_int) - gt;
        let n = box_cfg.border as c_int;
        let s = box_cfg.shadow as c_int;
        let left = l - gl - n;
        let top = t - gt - n;
        let right = r + gl + n;
        let bottom = b + gb + n;
        if s != 0 {
            text_box_plane(c, left + s, top + s, right + s, bottom + s, 0, alpha);
        }
        if ink == 0 || ink == 32 || box_cfg.bg_rgb != 0x00ff_ffff {
            text_box_plane(
                c,
                left,
                top,
                right,
                bottom,
                opaque_rgb(box_cfg.bg_rgb) & 0x00ff_ffff,
                alpha,
            );
        }
        if n != 0 {
            text_box_plane(c, left, top, right, top + n, 0, alpha);
            text_box_plane(c, left, bottom - n, right, bottom, 0, alpha);
            text_box_plane(c, left, top + n, left + n, bottom - n, 0, alpha);
            text_box_plane(c, right - n, top + n, right, bottom - n, 0, alpha);
        }
    }
}

// ---------------------------------------------------------------------------
// Formatted (rich) text drawing & caching
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_draw_formatted_text(
    c: *mut wc_t,
    text: *const c_char,
    formats: *const dg_text_format_t,
    count: c_uint,
    alpha: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
    mut scroll: c_int,
) -> bool {
    unsafe {
        let width = r - l;
        let visible = b - t;
        if scroll < 0 {
            scroll = 0;
        }
        if text.is_null() || *text == 0 || width <= 0 || visible <= 0 {
            return true;
        }
        let Some(host_rich_text) = (*c).host.rich_text else {
            return false;
        };
        if width > 4096 || visible > 4096 - scroll {
            return false;
        }
        let height = visible + scroll;
        let utf8 = utf8_text(text);
        let mut key = text_key(utf8, width, height, ptr::null()) ^ 0x5249_4348;
        for i in 0..(count as usize) {
            let f = &*formats.add(i);
            let parts: [u32; 10] = [
                f.offset,
                f.rgb,
                u32::from(f.font),
                u32::from(f.size),
                u32::from(f.face),
                u32::from(f.align),
                u32::from(f.ascent as u16),
                u32::from(f.line_height as u16),
                u32::from(f.char_spacing as u16),
                u32::from(f.layout_flags),
            ];
            for part in parts {
                key = (key ^ part).wrapping_mul(16777619);
            }
        }
        let mut slot: *mut wc_text_t = ptr::null_mut();
        let mut oldest: *mut wc_text_t = (*c).texts.as_mut_ptr();
        for i in 0..(WC_TEXT_SLOTS as usize) {
            let e = (*c).texts.as_mut_ptr().add(i);
            if !(*e).rgba.is_null()
                && (*e).key == key
                && (*e).width == width
                && (*e).height == height
            {
                slot = e;
                break;
            }
            if ((*e).coverage.is_null() && (*e).rgba.is_null()) || (*e).last < (*oldest).last {
                oldest = e;
            }
        }
        if slot.is_null() {
            slot = oldest;
            if (*slot).gpu_id != 0
                && let Some(evict) = (*c).gpu.evict_texture
            {
                evict((*c).gpu.ctx, (*slot).gpu_id);
            }
            c_free((*slot).coverage);
            c_free((*slot).runs);
            c_free((*slot).rgba as *mut u8);
            c_free((*slot).gpu_rgba as *mut u8);
            (*slot).coverage = ptr::null_mut();
            (*slot).runs = ptr::null_mut();
            (*slot).gpu_rgba = ptr::null_mut();
            (*slot).gpu_id = 0;
            (*slot).gpu_color = 0;
            (*slot).rgba = c_calloc(
                (width as usize) * (height as usize),
                core::mem::size_of::<u32>(),
            ) as *mut u32;
            if (*slot).rgba.is_null()
                || !host_rich_text(
                    (*c).host.ctx,
                    utf8,
                    width,
                    height,
                    formats,
                    count,
                    (*slot).rgba,
                )
            {
                c_free((*slot).rgba as *mut u8);
                (*slot).rgba = ptr::null_mut();
                return false;
            }
            (*slot).key = key;
            (*slot).width = width;
            (*slot).height = height;
        }
        (*slot).last = (*c).serial;
        let (mut cl, mut ct, mut cr, mut cb) = (l, t, r, b);
        film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
        if cr <= cl || cb <= ct {
            return true;
        }
        if (*c).gpu_scene_open && (*c).target.is_null() {
            if let Some(draw_bitmap) = (*c).gpu.draw_bitmap {
                let (mut fdx, mut fdy, mut gcl, mut gct, mut gcr, mut gcb) =
                    (0, 0, cl, ct, cr, cb);
                if wc_film_separable_rect(
                    c, l, t, r, b, &mut fdx, &mut fdy, &mut gcl, &mut gct, &mut gcr, &mut gcb,
                ) {
                    if gcr <= gcl || gcb <= gct {
                        return true;
                    }
                    if (*slot).gpu_id == 0 {
                        (*slot).gpu_id = wc_alloc_gpu_id(c);
                    }
                    let cmd = wc_gpu_bitmap_t {
                        tex_id: (*slot).gpu_id,
                        pixels: (*slot).rgba,
                        width: width as c_uint,
                        height: height as c_uint,
                        stride: width as c_uint,
                        source_width: width as c_uint,
                        source_height: visible as c_uint,
                        source_x: 0,
                        source_y: -scroll,
                        dst_l: l + fdx,
                        dst_t: t + fdy,
                        dst_r: r + fdx,
                        dst_b: b + fdy,
                        clip_l: gcl,
                        clip_t: gct,
                        clip_r: gcr,
                        clip_b: gcb,
                        ink: 8,
                        opacity: if alpha >= 255 {
                            100
                        } else {
                            (alpha * 100 + 127) / 255
                        },
                        fore_rgb: 0,
                        back_rgb: 0x00ff_ffff,
                        ink36_key_rgb: 0,
                        ink36_fore_rgb: 0,
                        depth: 0,
                        d85: false,
                        force_opaque: false,
                        is_ink36: false,
                        colorize: false,
                        flip_h: false,
                        flip_v: false,
                        has_quad: false,
                        quad: [0.0; 8],
                    };
                    wc_gpu_flush_cpu(c);
                    if draw_bitmap((*c).gpu.ctx, &cmd) {
                        return true;
                    }
                }
            }
            wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
        }
        let dst_base = target(c);
        let stage_w = (*c).width as usize;
        let rgba_buf = (*slot).rgba;
        for y in ct..cb {
            for x in cl..cr {
                let mut px = (x as f32) + 0.5;
                let mut py = (y as f32) + 0.5;
                if (*c).film_transform_count != 0
                    && !dg_film_transform_point(
                        (*c).film_transform.as_ptr(),
                        (*c).film_transform_count,
                        px,
                        py,
                        &mut px,
                        &mut py,
                    )
                {
                    continue;
                }
                if px < l as f32 || px >= r as f32 || py < t as f32 || py >= b as f32 {
                    continue;
                }
                let sy = ((py - t as f32) as c_int) + scroll;
                let sx = (px - l as f32) as c_int;
                let p = *rgba_buf.add((sy as usize) * (width as usize) + (sx as usize));
                if (p >> 24) != 0 {
                    blend(
                        dst_base.add((y as usize) * stage_w + (x as usize)),
                        p & 0x00ff_ffff,
                        (p >> 24) * alpha / 255,
                    );
                }
            }
        }
        true
    }
}

// ---------------------------------------------------------------------------
// Text selection highlight
// ---------------------------------------------------------------------------

unsafe fn selection_plane(
    c: *mut wc_t,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
    alpha: c_uint,
) {
    unsafe {
        let (mut cl, mut ct, mut cr, mut cb) = (l, t, r, b);
        film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
        wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
        let dst_base = target(c);
        let stage_w = (*c).width as usize;
        for y in ct..cb {
            for x in cl..cr {
                let mut px = (x as f32) + 0.5;
                let mut py = (y as f32) + 0.5;
                if (*c).film_transform_count != 0
                    && !dg_film_transform_point(
                        (*c).film_transform.as_ptr(),
                        (*c).film_transform_count,
                        px,
                        py,
                        &mut px,
                        &mut py,
                    )
                {
                    continue;
                }
                if px >= l as f32 && px < r as f32 && py >= t as f32 && py < b as f32 {
                    let pixel = dst_base.add((y as usize) * stage_w + (x as usize));
                    blend(pixel, (*pixel ^ 0x00ff_ffff) & 0x00ff_ffff, alpha);
                }
            }
        }
    }
}

#[derive(Copy, Clone)]
struct SelRow {
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_draw_text_selection(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
    style: *const wc_text_style_t,
    mut scroll: c_int,
    alpha: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
) {
    unsafe {
        if (*d).hilite_member != (*m).id
            || (*d).hilite_start >= (*d).hilite_end
            || text.is_null()
            || r <= l
            || b <= t
        {
            return;
        }
        if scroll < 0 {
            scroll = 0;
        }
        if scroll > 4096 || b - t > 4096 - scroll {
            return;
        }
        let count = member_layout(c, d, m, text, r - l, b - t + scroll, style);
        let end = (*d).hilite_end.min(count as u32);
        let boxes = &*LAYOUT_BOXES.get();
        let mut rows: Vec<SelRow> = Vec::new();
        for i in (*d).hilite_start..end {
            let base = (i as usize) * 4;
            let bx = c_int::from(boxes[base]);
            let by = c_int::from(boxes[base + 1]);
            let bw = c_int::from(boxes[base + 2]);
            let bh = c_int::from(boxes[base + 3]);
            if bh <= 0 {
                continue;
            }
            let mut left = bx;
            let mut right = bx + bw;
            if right < left {
                core::mem::swap(&mut left, &mut right);
            }
            if right == left {
                right += 1;
            }
            if let Some(last) = rows.last_mut()
                && last.t == by
            {
                if left < last.l {
                    last.l = left;
                }
                if right > last.r {
                    last.r = right;
                }
                if by + bh > last.b {
                    last.b = by + bh;
                }
            } else {
                rows.push(SelRow {
                    l: left,
                    t: by,
                    r: right,
                    b: by + bh,
                });
            }
        }
        // A selected paragraph separator extends that row through the field's
        // right edge, as the authored dropdown's line range requests.
        let mut unit: u32 = 0;
        let mut p = utf8_text(text) as *const u8;
        while *p != 0 && unit < end {
            let lead = *p;
            p = p.add(1);
            let units: u32 = if lead >= 0xf0 { 2 } else { 1 };
            if (lead == b'\r' || lead == b'\n') && unit >= (*d).hilite_start && unit > 0 {
                let mut previous = (unit as c_int) - 1;
                while previous >= 0 && boxes[(previous as usize) * 4 + 3] <= 0 {
                    previous -= 1;
                }
                if previous >= 0 {
                    let prev_y = c_int::from(boxes[(previous as usize) * 4 + 1]);
                    for row in &mut rows {
                        if row.t == prev_y {
                            row.r = r - l;
                        }
                    }
                }
            }
            while (*p & 0xc0) == 0x80 {
                p = p.add(1);
            }
            unit += units;
        }
        for row in rows {
            let mut left = l + row.l;
            let mut top = t + row.t - scroll;
            let mut right = l + row.r;
            let mut bottom = t + row.b - scroll;
            if left < l {
                left = l;
            }
            if top < t {
                top = t;
            }
            if right > r {
                right = r;
            }
            if bottom > b {
                bottom = b;
            }
            if right > left && bottom > top {
                selection_plane(c, left, top, right, bottom, alpha);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Portable native button controls
// ---------------------------------------------------------------------------

/// Portable native controls. Their geometry and state are source/runtime data;
/// these pixels do not claim parity with a particular Windows theme.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_draw_native_button(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    alpha: c_uint,
    l: c_int,
    t: c_int,
    r: c_int,
    b: c_int,
) {
    unsafe {
        let kind = dg_button_kind(m);
        let selected = dg_button_hilite(d, (*m).id);
        let width = r - l;
        let height = b - t;
        if width <= 0 || height <= 0 {
            return;
        }
        let side = if height < 13 { height } else { 13 };
        let mark_top = (height - side) / 2;
        let (mut cl, mut ct, mut cr, mut cb) = (l, t, r, b);
        film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
        let dst_base = target(c);
        let stage_w = (*c).width as usize;
        for y in ct..cb {
            for x in cl..cr {
                let mut px = (x as f32) + 0.5;
                let mut py = (y as f32) + 0.5;
                if (*c).film_transform_count != 0
                    && !dg_film_transform_point(
                        (*c).film_transform.as_ptr(),
                        (*c).film_transform_count,
                        px,
                        py,
                        &mut px,
                        &mut py,
                    )
                {
                    continue;
                }
                if px < l as f32 || px >= r as f32 || py < t as f32 || py >= b as f32 {
                    continue;
                }
                let u = (px - l as f32) as c_int;
                let mut v = (py - t as f32) as c_int;
                let mut color: u32 = 0;
                let mut paint = true;
                if kind == DG_BUTTON_PUSH {
                    color = if selected { 0x00a0_a0a0 } else { 0x00c0_c0c0 };
                    if u == 0 || v == 0 || u == width - 1 || v == height - 1 {
                        color = 0;
                    } else if u == 1 || v == 1 {
                        color = if selected { 0x0060_6060 } else { 0x00ff_ffff };
                    } else if u == width - 2 || v == height - 2 {
                        color = if selected { 0x00ff_ffff } else { 0x0060_6060 };
                    }
                } else if u >= side || v < mark_top || v >= mark_top + side {
                    paint = false;
                } else {
                    v -= mark_top;
                    color = 0x00ff_ffff;
                    if kind == DG_BUTTON_CHECK {
                        if u == 0 || v == 0 || u == side - 1 || v == side - 1 {
                            color = 0;
                        } else if selected {
                            let a = u * 13 / side;
                            let z = v * 13 / side;
                            if ((2..=5).contains(&a) && (z - (a + 3)).abs() <= 1)
                                || ((5..=10).contains(&a) && (z - (13 - a)).abs() <= 1)
                            {
                                color = 0;
                            }
                        }
                    } else {
                        let center = (side as f32) * 0.5;
                        let dx = (u as f32) + 0.5 - center;
                        let dy = (v as f32) + 0.5 - center;
                        let distance = dx * dx + dy * dy;
                        let radius = (side as f32) * 0.5;
                        if distance > radius * radius {
                            paint = false;
                        } else if distance >= (radius - 1.0) * (radius - 1.0)
                            || (selected && distance <= radius * radius * 0.20)
                        {
                            color = 0;
                        }
                    }
                }
                if paint {
                    blend(
                        dst_base.add((y as usize) * stage_w + (x as usize)),
                        color,
                        alpha,
                    );
                }
            }
        }
        let mut text = (*m).text;
        let mut label_color = if !(*m).text_style.is_null() {
            (*(*m).text_style).color
        } else {
            0
        };
        for i in 0..((*d).field_count as usize) {
            if (*d).field_members[i] == (*m).id {
                text = lv_cstr(
                    (*d).values,
                    (*(*d).values).roots[(DG_FIELD_TEXT_ROOT as usize) + i],
                );
                let color = (*(*d).values).roots[(DG_FIELD_COLOR_ROOT as usize) + i];
                if lv_type(color) != LV_VOID {
                    let n = lv_integer((*d).values, color) as u32;
                    let palette = dg_stage_palette(d);
                    label_color = if lv_type(color) == LV_COLOR || n > 255 || palette.is_null() {
                        n
                    } else {
                        *palette.add(n as usize)
                    };
                }
            }
        }
        if text.is_null() || *text == 0 {
            return;
        }
        let mut authored: wc_text_style_t = core::mem::zeroed();
        let mut scroll: c_int = 0;
        let mut style = wc_member_text_style(d, m, &mut authored, &mut scroll);
        if (*(*d).values).failed {
            return;
        }
        let mut left = if kind == DG_BUTTON_PUSH {
            l + 2
        } else {
            l + side + 4
        };
        let pitch = if !style.is_null() && (*style).line_height > 0 {
            (*style).line_height
        } else {
            13
        };
        let mut top = t + if height > pitch { (height - pitch) / 2 } else { 0 };
        let mut right = r - if kind == DG_BUTTON_PUSH { 2 } else { 0 };
        if !style.is_null() {
            authored = *style;
            authored.align = if kind == DG_BUTTON_PUSH { 1 } else { 0 };
            style = &authored;
        }
        if kind == DG_BUTTON_PUSH && selected {
            left += 1;
            top += 1;
            right += 1;
        }
        if right > left
            && !wc_draw_text(
                c,
                text,
                style,
                label_color,
                alpha,
                left,
                top,
                right,
                b,
                ptr::null(),
                0,
                0,
            )
        {
            lv_fail((*d).values, c"native button label rasterization failed".as_ptr());
        }
    }
}

// ---------------------------------------------------------------------------
// Color runs & text geometry queries
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_member_color_runs(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
) -> *const dg_text_extra_t {
    unsafe {
        if (*m).text.is_null() || text.is_null() || !cstr_eq_ptr(text, (*m).text) {
            return ptr::null();
        }
        for j in 0..((*d).field_count as usize) {
            if (*d).field_members[j] == (*m).id
                && ((*d).field_text_changed[j]
                    || lv_type((*(*d).values).roots[(DG_FIELD_COLOR_ROOT as usize) + j]) != LV_VOID)
            {
                return ptr::null();
            }
        }
        dg_text_extra(d, (*m).id)
    }
}

/// The character at `(x, y)` of a text member set in a `width x height` box, as
/// the host laid it out: 0-based in Unicode characters, -1 for none.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_text_char_at(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    mut text: *const c_char,
    width: c_int,
    height: c_int,
    x: c_int,
    mut y: c_int,
) -> c_int {
    unsafe {
        if m.is_null() || text.is_null() || *text == 0 || width <= 0 || height <= 0 {
            return -1;
        }
        let mut authored: wc_text_style_t = core::mem::zeroed();
        let mut scroll: c_int = 0;
        let style = wc_member_text_style(d, m, &mut authored, &mut scroll);
        text = utf8_text(text);
        if scroll < 0 {
            scroll = 0;
        }
        if scroll > 4096 || height > 4096 - scroll {
            return -1;
        }
        y += scroll;
        let count = if dg_p_modern(&(*d).profile) {
            member_layout(c, d, m, text, width, height + scroll, style)
        } else {
            text_layout(c, text, width, height + scroll, style)
        };
        let boxes = &*LAYOUT_BOXES.get();
        for i in 0..count {
            let base = (i as usize) * 4;
            let bx = c_int::from(boxes[base]);
            let by = c_int::from(boxes[base + 1]);
            let bw = c_int::from(boxes[base + 2]);
            let bh = c_int::from(boxes[base + 3]);
            let mut left = bx;
            let mut right = bx + bw;
            if right < left {
                core::mem::swap(&mut left, &mut right);
            }
            if right == left {
                right += 1;
            }
            if x >= left && x < right && y >= by && y < by + bh {
                return i;
            }
        }
        -1
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn wc_text_position(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
    width: c_int,
    position: c_int,
    x: *mut c_int,
    y: *mut c_int,
) -> bool {
    unsafe {
        if m.is_null() || text.is_null() || !(1..=4096).contains(&width) || (*c).host.layout.is_none()
        {
            return false;
        }
        let mut authored: wc_text_style_t = core::mem::zeroed();
        let mut scroll: c_int = 0;
        let style = wc_member_text_style(d, m, &mut authored, &mut scroll);
        if (*(*d).values).failed {
            return false;
        }
        let utf8 = utf8_text(text);
        let count = if dg_p_modern(&(*d).profile) {
            member_layout(c, d, m, text, width, 4096, style)
        } else {
            text_layout(c, utf8, width, 4096, style)
        };
        if *utf8 != 0 && count == 0 {
            return false;
        }
        let boxes = &*LAYOUT_BOXES.get();
        let index = if position > 0 { position - 1 } else { 0 };
        if index < count && boxes[(index as usize) * 4 + 3] > 0 {
            let base = (index as usize) * 4;
            *x = c_int::from(boxes[base]);
            *y = c_int::from(boxes[base + 1]) + c_int::from(boxes[base + 3]) - 1;
            return true;
        }
        // A caret at/past the final character remains at its final line end.
        // Newline records have no glyph box, so find the preceding visible cell.
        let mut previous = if index < count { index - 1 } else { count - 1 };
        while previous >= 0 {
            let base = (previous as usize) * 4;
            if boxes[base + 3] > 0 {
                *x = c_int::from(boxes[base]) + c_int::from(boxes[base + 2]);
                *y = c_int::from(boxes[base + 1]) + c_int::from(boxes[base + 3]) - 1;
                return true;
            }
            previous -= 1;
        }
        *x = if !style.is_null() && (*style).align == 1 {
            width / 2
        } else if !style.is_null() && (*style).align == 2 {
            width
        } else {
            0
        };
        *y = if !style.is_null() && (*style).line_height > 0 {
            (*style).line_height - 1
        } else {
            12
        };
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_text_height(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    text: *const c_char,
    width: c_int,
) -> c_int {
    unsafe {
        if m.is_null() || text.is_null() || !(0..=4096).contains(&width) || (*c).host.layout.is_none()
        {
            return -1;
        }
        let mut authored: wc_text_style_t = core::mem::zeroed();
        let mut scroll: c_int = 0;
        let style = wc_member_text_style(d, m, &mut authored, &mut scroll);
        if (*(*d).values).failed {
            return -1;
        }
        let mut line = if !style.is_null() && (*style).line_height > 0 {
            (*style).line_height
        } else {
            13
        };
        if width == 0 || (*m).text_box_present {
            let mut probe = [0i16; 8];
            let mut n: c_int = 0;
            let mut count: c_uint = 0;
            let formats = wc_member_text_formats(d, m, text, style, &mut count);
            if !formats.is_null()
                && count != 0
                && let Some(rich_layout) = (*c).host.rich_layout
            {
                let mut first = *formats;
                first.offset = 0;
                n = rich_layout(
                    (*c).host.ctx,
                    c"\nX".as_ptr(),
                    4096,
                    4096,
                    &first,
                    1,
                    probe.as_mut_ptr(),
                    2,
                );
            } else if let Some(layout_fn) = (*c).host.layout {
                n = layout_fn(
                    (*c).host.ctx,
                    c"\nX".as_ptr(),
                    4096,
                    4096,
                    style,
                    probe.as_mut_ptr(),
                    2,
                );
            }
            if n == 2 && probe[5] > 0 {
                line = c_int::from(probe[5]);
            }
            if width == 0 {
                return if line > 0 && line <= 4096 { line } else { -1 };
            }
        }
        let utf8 = utf8_text(text);
        let count = member_layout(c, d, m, text, width, 4096, style);
        let mut height = line;
        let boxes = &*LAYOUT_BOXES.get();
        for i in 0..count {
            let base = (i as usize) * 4;
            let bottom = c_int::from(boxes[base + 1])
                + if (*m).text_box_present {
                    line
                } else {
                    c_int::from(boxes[base + 3])
                };
            if bottom > height {
                height = bottom;
            }
        }
        let bytes = cstr_bytes(utf8);
        let mut end = bytes.len();
        while end > 0 && (bytes[end - 1] == b'\r' || bytes[end - 1] == b'\n') {
            end -= 1;
            let last = bytes[end];
            if last == b'\n' && end > 0 && bytes[end - 1] == b'\r' {
                end -= 1;
            }
            height += line;
        }
        if height <= 4096 { height } else { -1 }
    }
}

// ---------------------------------------------------------------------------
// Member & stage image readback
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_read_image(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    member: u32,
    out: *mut dg_pixel_image_t,
) -> bool {
    unsafe {
        ptr::write_bytes(out, 0, 1);
        if member == 0 && !(*d).window_parent.is_null() {
            return super::core::wc_read_window(c, d, out);
        }
        let m = if member != 0 {
            dg_member(d, member)
        } else {
            ptr::null()
        };
        let mut width: c_uint = if !m.is_null() {
            c_uint::from((*m).width)
        } else {
            800
        };
        let mut height: c_uint = if !m.is_null() {
            c_uint::from((*m).height)
        } else {
            600
        };
        if !m.is_null() && dg_p_cap_text_box(&(*d).profile) {
            dg_text_dimensions(d, (*m).id, false, &mut width, &mut height);
        }
        if (member != 0 && m.is_null()) || width == 0 || height == 0 || width > 4096 || height > 4096
        {
            return false;
        }
        let pixel_count = (width as usize) * (height as usize);
        let pixels = c_malloc(pixel_count * core::mem::size_of::<u32>()) as *mut u32;
        if pixels.is_null() {
            return false;
        }
        *out = dg_pixel_image_t {
            width,
            height,
            depth: 32,
            reg_x: 0,
            reg_y: 0,
            pixels,
            use_alpha: true,
            grayscale: false,
        };
        if member == 0 {
            wc_render(c, d, 0, 0, false, (*c).externals);
            let ch = (*c).height as usize;
            let cw = (*c).width as usize;
            let w = width as usize;
            let h = height as usize;
            for y in 0..h {
                for x in 0..w {
                    *pixels.add(y * w + x) = (*c).scene[(y * ch / h) * cw + (x * cw / w)];
                }
            }
            return !(*(*d).values).failed;
        }
        if (*m).type_ == 1 || (*m).type_ == 5 || (*m).type_ == 12 {
            let sw = c_uint::from((*m).width);
            let sh = c_uint::from((*m).height);
            let image = wc_image(c, (*d).values, (*m).asset, sw, sh, 8);
            if !image.is_null() {
                let iw = (*image).width as usize;
                let ih = (*image).height as usize;
                let w = width as usize;
                let h = height as usize;
                for y in 0..h {
                    for x in 0..w {
                        *pixels.add(y * w + x) =
                            *(*image).pixels.add((y * ih / h) * iw + (x * iw / w));
                    }
                }
                (*out).depth = if (*image).depth != 0 {
                    (*image).depth
                } else {
                    32
                };
                return true;
            }
        } else if (*m).type_ == 3 || (*m).type_ == 7 {
            let coverage = c_calloc(pixel_count, 1);
            let mut text = (*m).text;
            for j in 0..((*d).field_count as usize) {
                if (*d).field_members[j] == member {
                    text = lv_cstr(
                        (*d).values,
                        (*(*d).values).roots[(DG_FIELD_TEXT_ROOT as usize) + j],
                    );
                }
            }
            let mut authored: wc_text_style_t = core::mem::zeroed();
            let mut scroll: c_int = 0;
            let style = wc_member_text_style(d, m, &mut authored, &mut scroll);
            if dg_p_modern(&(*d).profile) {
                let mut format_count: c_uint = 0;
                let formats = wc_member_text_formats(d, m, text, style, &mut format_count);
                if !formats.is_null() {
                    let rich_ok = if let Some(host_rich_text) = (*c).host.rich_text {
                        host_rich_text(
                            (*c).host.ctx,
                            utf8_text(text),
                            width as c_int,
                            height as c_int,
                            formats,
                            format_count,
                            pixels,
                        )
                    } else {
                        false
                    };
                    c_free(coverage);
                    if rich_ok {
                        return true;
                    }
                    c_free(pixels as *mut u8);
                    ptr::write_bytes(out, 0, 1);
                    lv_fail(
                        (*d).values,
                        c"formatted text rasterization service unavailable or failed".as_ptr(),
                    );
                    return false;
                }
            }
            let ok = !(*(*d).values).failed
                && !coverage.is_null()
                && !text.is_null()
                && if let Some(host_text) = (*c).host.text {
                    host_text(
                        (*c).host.ctx,
                        utf8_text(text),
                        width as c_int,
                        height as c_int,
                        style,
                        coverage,
                    )
                } else {
                    false
                };
            if ok {
                let mut rgb = if !(*m).text_style.is_null() {
                    (*(*m).text_style).color
                } else {
                    0
                };
                for j in 0..((*d).field_count as usize) {
                    if (*d).field_members[j] == member {
                        if (*d).field_text_changed[j] && !(*m).text_insert_style.is_null() {
                            rgb = (*(*m).text_insert_style).color;
                        }
                        let value = (*(*d).values).roots[(DG_FIELD_COLOR_ROOT as usize) + j];
                        if lv_type(value) != LV_VOID {
                            let n = lv_integer((*d).values, value) as u32;
                            let palette = dg_stage_palette(d);
                            rgb = if lv_type(value) == LV_COLOR || n > 255 || palette.is_null() {
                                n
                            } else {
                                *palette.add(n as usize)
                            };
                        }
                    }
                }
                let color = opaque_rgb(rgb) & 0x00ff_ffff;
                for i in 0..pixel_count {
                    let cv = u32::from(*coverage.add(i));
                    *pixels.add(i) = if cv != 0 {
                        color | (cv << 24)
                    } else {
                        0x00ff_ffff
                    };
                }
                if dg_p_d85(&(*d).profile) {
                    let extra = wc_member_color_runs(d, m, text);
                    if !extra.is_null() && (*extra).run_count != 0 {
                        let count = text_layout(
                            c,
                            utf8_text(text),
                            width as c_int,
                            height as c_int,
                            style,
                        );
                        let boxes = &*LAYOUT_BOXES.get();
                        let run_count = u32::from((*extra).run_count);
                        let mut run: u32 = 0;
                        for i in 0..count {
                            while run + 1 < run_count
                                && (*(*extra).runs.add((run + 1) as usize)).offset <= i as u32
                            {
                                run += 1;
                            }
                            if (*(*extra).runs.add(run as usize)).offset > i as u32 {
                                continue;
                            }
                            let run_rgb =
                                opaque_rgb((*(*extra).runs.add(run as usize)).rgb) & 0x00ff_ffff;
                            let base = (i as usize) * 4;
                            let bx = c_int::from(boxes[base]);
                            let by = c_int::from(boxes[base + 1]);
                            let bw = c_int::from(boxes[base + 2]);
                            let bh = c_int::from(boxes[base + 3]);
                            let y_start = if by < 0 { 0 } else { by };
                            let y_end = (by + bh).min(height as c_int);
                            let x_start = if bx < 0 { 0 } else { bx };
                            let x_end = (bx + bw).min(width as c_int);
                            for y in y_start..y_end {
                                for x in x_start..x_end {
                                    let p = (y as usize) * (width as usize) + (x as usize);
                                    let cv = u32::from(*coverage.add(p));
                                    if cv != 0 {
                                        *pixels.add(p) = run_rgb | (cv << 24);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            c_free(coverage);
            if ok {
                return true;
            }
        }
        c_free(pixels as *mut u8);
        ptr::write_bytes(out, 0, 1);
        false
    }
}
