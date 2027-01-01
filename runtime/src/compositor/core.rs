//! Software and hybrid-GPU stage compositor core.
//!
//! Replaces `runtime/compositor/compositor.c` along with its header-only
//! helpers (`compositor_film.h`, `compositor_prefix.h`, `compositor_damage.h`,
//! `compositor_transitions.h`, `compositor_internal.h`, `film_bounds.h`,
//! `film_transform.h`, and `flash_render.h`).

#![allow(unsafe_op_in_unsafe_fn)]

use core::cell::RefCell;
use core::ffi::{c_char, c_int, c_uint, c_void};
use core::fmt::Write as _;
use core::mem::{MaybeUninit, size_of, zeroed};
use core::ptr;

use crate::compositor::simd;

use crate::c_abi::{
    DG_FIELD_COLOR_ROOT, DG_FIELD_TEXT_ROOT, DG_FLASH_ROOT, DG_HAS_BLEND, DG_SPRITES, LV_COLOR,
    LV_NUMBER, LV_PROPLIST, LV_STRING, LV_VOID, WC_IMAGE_SLOTS, WC_INVERSE_SCAN_RATIO,
    WC_MAX_HEIGHT, WC_MAX_WIDTH, WC_TEXT_SLOTS, dg_avm1_get, dg_avm1_truth, dg_avm1_values,
    dg_button_hilite, dg_button_kind, dg_cursor_current, dg_cursor_t, dg_draw_order,
    dg_film_asset, dg_film_frame_t, dg_film_layer_t, dg_film_leaf_safe_t, dg_film_storage_pose,
    dg_film_transform_t, dg_film_visual_state, dg_flash_field_find, dg_flash_field_t,
    dg_flash_field_wrap, dg_flash_graphics, dg_flash_instance, dg_flash_instance_t,
    dg_flash_layer_view_t, dg_flash_object,
    dg_flash_path_t, dg_flash_plane_t, dg_flash_point_t, dg_flash_root, dg_flash_view,
    dg_flash_view_t, dg_flash_vm, dg_image_matte, dg_linked_begin, dg_linked_end, dg_member,
    dg_member_image, dg_member_pattern, dg_member_t, dg_pixel_image_t, dg_quad_uv, dg_runtime_t, dg_shape_texture,
    dg_sprite_bounds, dg_sprite_quad, dg_sprite_t, dg_stage_image, dg_text_box_settings,
    dg_text_box_settings_t, dg_text_style_t, dg_update_stage, dg_window_begin, dg_window_end,
    lv_cstr, lv_fail, lv_get, lv_integer, lv_t, lv_truth, wc_apply_mask,
    wc_draw_cursor, wc_draw_formatted_text, wc_draw_native_button, wc_draw_text, wc_draw_text_box,
    wc_draw_text_selection, wc_evict_image, wc_film_leaf_safe, wc_gpu_bitmap_t,
    wc_gpu_cursor_build, wc_gpu_t, wc_gpu_video_yuv_t, wc_host_t, wc_image, wc_image_coverage,
    wc_image_t, wc_inverse_work_t, wc_mask_pair, wc_masked_image, wc_member_color_runs,
    wc_member_text_formats, wc_member_text_style, wc_plane_evict, wc_plane_find, wc_plane_keep,
    wc_scene_item, wc_t, wc_text_run_t, wc_text_style_t, wc_video_yuv_t,
};
use crate::c_alloc::{c_calloc, c_free, c_malloc, c_realloc};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ptr, dg_p_cap_text_box, dg_p_d5, dg_p_d7, dg_p_d10, dg_p_d85, dg_p_modern,
    lv_id, lv_numeric, lv_type, write_c_buf,
};
use crate::director::film_children::{
    dg_film_container_effects, dg_film_container_sprite, dg_film_driven, dg_film_frame_resolve,
    dg_film_layer_sprite, dg_flash_field_plane, dg_sprite_opacity,
};
use crate::director::imaging::{
    dg_blended_copy_matte_v, dg_div255, dg_ink_arithmetic, dg_ink_colorize_channel,
    dg_ink_whole_rect_v, dg_rgba_blend, dg_rgba_ink_v, dg_rgba_mask_ink_w, dg_rgba_shape_v,
    dg_shape_ink_channel_v, dg_shape_ink_visible_v, dg_stage_palette,
};
use crate::director::linked_windows::dg_linked_uv;
use crate::director::shape::{dg_shape_contains, dg_shape_pattern, dg_shape_spans};

#[cfg(not(target_arch = "wasm32"))]
const WC_PARALLEL_PIXELS: u64 = 32768;
const WC_DAMAGE_RECTS: usize = 4;

thread_local! {
    static VIDEO_FRAME: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

// ---------------------------------------------------------------------------
// Portable inline helpers (compositor_internal.h, director.h, cursor.h)
// ---------------------------------------------------------------------------

#[inline]
pub(crate) unsafe fn wc_stage_bytes(c: *const wc_t) -> usize {
    ((*c).width as usize) * ((*c).height as usize) * size_of::<u32>()
}

#[inline]
pub(crate) unsafe fn target(c: *mut wc_t) -> *mut u32 {
    if !(*c).target.is_null() {
        (*c).target
    } else {
        (*c).pixels.as_mut_ptr()
    }
}

#[inline]
pub(crate) unsafe fn wc_clip_rect(
    c: *const wc_t,
    l: &mut i32,
    t: &mut i32,
    r: &mut i32,
    b: &mut i32,
) {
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

#[inline]
pub(crate) const fn rgba(r: u32, g: u32, b: u32, a: u32) -> u32 {
    r | (g << 8) | (b << 16) | (a << 24)
}

#[inline]
pub(crate) const fn five(v: u32) -> u32 {
    (v << 3) | (v >> 2)
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn from5551(v: u16) -> u32 {
    rgba(
        five(((v >> 11) & 31) as u32),
        five(((v >> 6) & 31) as u32),
        five(((v >> 1) & 31) as u32),
        if (v & 1) != 0 { 255 } else { 0 },
    )
}

#[allow(dead_code)]
#[inline]
pub(crate) const fn from8888(v: u32) -> u32 {
    rgba(v >> 24, (v >> 16) & 255, (v >> 8) & 255, v & 255)
}

#[inline]
pub(crate) const fn opaque_rgb(rgb: u32) -> u32 {
    rgba(rgb >> 16, (rgb >> 8) & 255, rgb & 255, 255)
}

#[inline]
pub(crate) fn blend(d: &mut u32, s: u32, alpha: u32) {
    *d = dg_rgba_blend(*d, s, alpha);
}

#[inline]
unsafe fn dg_is_video(m: *const dg_member_t) -> bool {
    !m.is_null()
        && ((*m).type_ == 10
            || ((*m).type_ == 15 && ((*m).source_xtra == 3 || (*m).source_xtra == 4)))
}

#[inline]
const fn dg_cursor_equal(a: dg_cursor_t, b: dg_cursor_t) -> bool {
    a.resource == b.resource && a.image == b.image && a.mask == b.mask
}

// ---------------------------------------------------------------------------
// Film transform helpers (runtime/director/film_transform.h)
// ---------------------------------------------------------------------------

unsafe fn dg_film_transform_init(
    d: *mut dg_runtime_t,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
    ox: i32,
    oy: i32,
    scale: f32,
    out: *mut dg_film_transform_t,
) {
    dg_sprite_quad(d, sprite, (*out).quad.as_mut_ptr());
    let mut point = 0usize;
    while point < 8 {
        (*out).quad[point] = ((*out).quad[point] + ox as f32) * scale;
        (*out).quad[point + 1] = ((*out).quad[point + 1] + oy as f32) * scale;
        point += 2;
    }
    (*out).left = f32::from((*member).film_left) * scale;
    (*out).top = f32::from((*member).film_top) * scale;
    (*out).width = f32::from((*member).width) * scale;
    (*out).height = f32::from((*member).height) * scale;
    (*out).flip_h = (*sprite).custom_quad && (*sprite).flip_h;
    (*out).flip_v = (*sprite).custom_quad && (*sprite).flip_v;
}

unsafe fn dg_film_transform_point(
    stack: *const dg_film_transform_t,
    count: u32,
    mut x: f32,
    mut y: f32,
    local_x: &mut f32,
    local_y: &mut f32,
) -> bool {
    for i in 0..count as usize {
        let t = &*stack.add(i);
        let mut u = 0.0f32;
        let mut v = 0.0f32;
        if !dg_quad_uv(t.quad.as_ptr(), x, y, &mut u, &mut v) {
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

fn dg_film_transform_bounds(
    outer: &dg_film_transform_t,
    left: &mut i32,
    top: &mut i32,
    right: &mut i32,
    bottom: &mut i32,
) {
    let mut l = outer.quad[0];
    let mut t = outer.quad[1];
    let mut r = l;
    let mut b = t;
    let mut i = 2usize;
    while i < 8 {
        if outer.quad[i] < l {
            l = outer.quad[i];
        }
        if outer.quad[i] > r {
            r = outer.quad[i];
        }
        if outer.quad[i + 1] < t {
            t = outer.quad[i + 1];
        }
        if outer.quad[i + 1] > b {
            b = outer.quad[i + 1];
        }
        i += 2;
    }
    *left = l.floor() as i32;
    *top = t.floor() as i32;
    *right = r.ceil() as i32;
    *bottom = b.ceil() as i32;
}

#[inline]
fn dg_film_transform_full_identity(t: &dg_film_transform_t, width: u32, height: u32) -> bool {
    let w = width as f32;
    let h = height as f32;
    !t.flip_h
        && !t.flip_v
        && t.left == 0.0
        && t.top == 0.0
        && t.width == w
        && t.height == h
        && t.quad[0] == 0.0
        && t.quad[1] == 0.0
        && t.quad[2] == w
        && t.quad[3] == 0.0
        && t.quad[4] == w
        && t.quad[5] == h
        && t.quad[6] == 0.0
        && t.quad[7] == h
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

fn dg_film_transform_separable(stack: &[dg_film_transform_t]) -> bool {
    for t in stack {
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

unsafe fn dg_film_transform_x(
    stack: &[dg_film_transform_t],
    mut x: f32,
    local_x: &mut f32,
) -> bool {
    for t in stack {
        let mut u = 0.0f32;
        let mut v = 0.0f32;
        if !dg_quad_uv(t.quad.as_ptr(), x, t.quad[1], &mut u, &mut v) {
            return false;
        }
        x = t.left + u * t.width;
    }
    *local_x = x;
    true
}

unsafe fn dg_film_transform_y(
    stack: &[dg_film_transform_t],
    mut y: f32,
    local_y: &mut f32,
) -> bool {
    for t in stack {
        let mut u = 0.0f32;
        let mut v = 0.0f32;
        if !dg_quad_uv(t.quad.as_ptr(), t.quad[0], y, &mut u, &mut v) {
            return false;
        }
        y = t.top + v * t.height;
    }
    *local_y = y;
    true
}

#[inline]
const fn dg_film_independent_ink(ink: u32, opacity: u32) -> bool {
    opacity == 100 && matches!(ink, 0 | 4 | 8 | 9 | 32 | 36 | 40 | 41)
}

unsafe fn dg_film_isolated_safe(
    d: *mut dg_runtime_t,
    parent: u32,
    _member: *const dg_member_t,
    frame: *const dg_film_frame_t,
    leaf: dg_film_leaf_safe_t,
    context: *mut c_void,
    depth: u32,
) -> bool {
    if depth >= 8 {
        return false;
    }
    let Some(leaf_fn) = leaf else {
        return false;
    };
    for i in 0..usize::from((*frame).count) {
        let layer = (*frame).layers.add(i);
        let mut child: dg_sprite_t = zeroed();
        if !dg_film_layer_sprite(d, parent, layer, &mut child) {
            continue;
        }
        if !child.visible || child.value.type_ == 0 {
            continue;
        }
        let source = dg_member(d, child.value.member);
        let direct = !(*layer).asset.is_null() && *(*layer).asset != 0;
        if !direct && source.is_null() && !(*layer).name.is_null() && *(*layer).name != 0 {
            return false;
        }
        if !direct
            && dg_film_container_effects(d, source)
            && (!(*source).film_tracks.is_null() || !(*source).film_frames.is_null())
        {
            let mut nested: dg_film_frame_t = zeroed();
            let owned = dg_film_frame_resolve(d, DG_SPRITES, &child, source, &mut nested);
            if owned.is_null() {
                return false;
            }
            let safe =
                dg_film_isolated_safe(d, DG_SPRITES, source, &nested, leaf, context, depth + 1);
            c_free(owned as *mut u8);
            if !safe {
                return false;
            }
            continue;
        }
        if !direct && dg_film_container_effects(d, source) {
            dg_film_container_sprite(&mut child, &child);
        }
        if dg_sprite_opacity(d, &child) == 0 {
            continue;
        }
        if !direct && source.is_null() && child.value.type_ >= 16 {
            continue;
        }
        if !dg_film_independent_ink(u32::from(child.value.ink), dg_sprite_opacity(d, &child))
            || !leaf_fn(context, d, &child, source, layer)
        {
            return false;
        }
    }
    !(*(*d).values).failed
}

#[inline]
pub(crate) unsafe fn film_destination_bounds(
    c: *const wc_t,
    l: &mut i32,
    t: &mut i32,
    r: &mut i32,
    b: &mut i32,
) {
    if (*c).film_transform_count != 0 {
        dg_film_transform_bounds(&(*c).film_transform[0], l, t, r, b);
    }
    wc_clip_rect(c, l, t, r, b);
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn wc_film_separable_rect(
    c: *const wc_t,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    dx_out: &mut i32,
    dy_out: &mut i32,
    cl_out: &mut i32,
    ct_out: &mut i32,
    cr_out: &mut i32,
    cb_out: &mut i32,
) -> bool {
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
    let stack = core::slice::from_raw_parts(
        ptr::addr_of!((*c).film_transform) as *const dg_film_transform_t,
        (*c).film_transform_count as usize,
    );
    if !dg_film_transform_separable(stack) {
        return false;
    }
    let mut dx: i64 = 0;
    let mut dy: i64 = 0;
    let mut fl = i64::from(l);
    let mut ft = i64::from(t);
    let mut fr = i64::from(r);
    let mut fb = i64::from(b);
    for f in stack.iter().rev() {
        let sx = (f.quad[0] as i64) - (f.left as i64);
        let sy = (f.quad[1] as i64) - (f.top as i64);
        dx += sx;
        dy += sy;
        fl += sx;
        fr += sx;
        ft += sy;
        fb += sy;
        if fl < f.quad[0] as i64 {
            fl = f.quad[0] as i64;
        }
        if ft < f.quad[1] as i64 {
            ft = f.quad[1] as i64;
        }
        if fr > f.quad[4] as i64 {
            fr = f.quad[4] as i64;
        }
        if fb > f.quad[5] as i64 {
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
    *dx_out = dx as i32;
    *dy_out = dy as i32;
    *cl_out = fl as i32;
    *ct_out = ft as i32;
    *cr_out = fr as i32;
    *cb_out = fb as i32;
    true
}

// ---------------------------------------------------------------------------
// Film bounds (runtime/director/film_bounds.h)
// ---------------------------------------------------------------------------

#[derive(Copy, Clone, Default)]
struct DgFilmBounds {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

unsafe fn dg_film_bounds(
    d: *mut dg_runtime_t,
    channel: u32,
    member: *const dg_member_t,
    frame: *const dg_film_frame_t,
    full_width: u32,
    full_height: u32,
) -> DgFilmBounds {
    let full = DgFilmBounds {
        left: 0,
        top: 0,
        width: full_width,
        height: full_height,
    };
    if full_width == 0 || full_height == 0 {
        return DgFilmBounds::default();
    }
    if member.is_null()
        || frame.is_null()
        || (*member).source_xtra != 0
        || (*member).flash_field_count != 0
        || (*member).flash_clip_count != 0
    {
        return full;
    }
    let mut left = i64::from(full_width);
    let mut top = i64::from(full_height);
    let mut right: i64 = 0;
    let mut bottom: i64 = 0;
    for i in 0..usize::from((*frame).count) {
        let layer = (*frame).layers.add(i);
        if (*layer).affine || (!(*layer).name.is_null() && *(*layer).name != 0) {
            return full;
        }
        if (*layer).value.type_ == 0 {
            continue;
        }
        let mut child: dg_sprite_t = zeroed();
        if !dg_film_layer_sprite(d, channel, layer, &mut child) {
            if (*(*d).values).failed {
                return full;
            }
            continue;
        }
        let source = dg_member(d, child.value.member);
        let direct = !(*layer).asset.is_null() && *(*layer).asset != 0;
        if !child.visible
            || (dg_sprite_opacity(d, &child) == 0
                && (direct || !dg_film_container_effects(d, source)))
        {
            continue;
        }
        if !direct && !source.is_null() {
            let ty = (*source).type_;
            if matches!(ty, 4 | 6 | 11 | 14) {
                continue;
            }
            if (*source).source_xtra != 0
                || (*source).flash_field_count != 0
                || (*source).flash_clip_count != 0
            {
                return full;
            }
            if !matches!(ty, 1 | 2 | 3 | 5 | 7 | 8 | 9 | 10 | 12) {
                return full;
            }
        } else if !direct && source.is_null() && child.value.type_ >= 16 {
            continue;
        }
        let mut l = 0;
        let mut t = 0;
        let mut r = 0;
        let mut b = 0;
        dg_sprite_bounds(d, &child, &mut l, &mut t, &mut r, &mut b);
        if r <= l || b <= t {
            continue;
        }
        let pad: i64 = if child.custom_quad || child.value.rotation != 0 || child.value.skew != 0 {
            1
        } else {
            0
        };
        let fl = i32::from((*member).film_left);
        let ft = i32::from((*member).film_top);
        let mut cl = i64::from(l - fl) - pad;
        let mut ct = i64::from(t - ft) - pad;
        let mut cr = i64::from(r - fl) + pad;
        let mut cb = i64::from(b - ft) + pad;
        if cl < 0 {
            cl = 0;
        }
        if ct < 0 {
            ct = 0;
        }
        if cr > i64::from(full_width) {
            cr = i64::from(full_width);
        }
        if cb > i64::from(full_height) {
            cb = i64::from(full_height);
        }
        if cr <= cl || cb <= ct {
            continue;
        }
        if cl < left {
            left = cl;
        }
        if ct < top {
            top = ct;
        }
        if cr > right {
            right = cr;
        }
        if cb > bottom {
            bottom = cb;
        }
    }
    if right <= left || bottom <= top {
        return DgFilmBounds::default();
    }
    DgFilmBounds {
        left: left as u32,
        top: top as u32,
        width: (right - left) as u32,
        height: (bottom - top) as u32,
    }
}

// ---------------------------------------------------------------------------
// Flash display-list renderer (runtime/flash/flash_render.h)
// ---------------------------------------------------------------------------

#[derive(Copy, Clone)]
struct DgFlashRaster {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    pixels: *mut u32,
}

impl Default for DgFlashRaster {
    fn default() -> Self {
        Self {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
            pixels: ptr::null_mut(),
        }
    }
}

struct DgFlashRasterHost {
    context: *mut c_void,
    scale: f32,
    asset: Option<unsafe fn(*mut c_void, *const dg_film_layer_t, *mut DgFlashRaster) -> bool>,
    text: Option<
        unsafe fn(
            *mut c_void,
            *mut dg_flash_instance_t,
            *const dg_flash_field_t,
            *mut DgFlashRaster,
        ) -> bool,
    >,
}

#[derive(Copy, Clone)]
struct DgFlashRasterLayer {
    source: DgFlashRaster,
    matrix: [f32; 6],
    inv: [f32; 4],
    has_inv: bool,
    clip: [i32; 4],
    depth: u32,
    mask_end: u32,
    color: bool,
    cxform: [i16; 8],
    alpha: f32,
}

impl Default for DgFlashRasterLayer {
    fn default() -> Self {
        Self {
            source: DgFlashRaster::default(),
            matrix: [0.0; 6],
            inv: [0.0; 4],
            has_inv: false,
            clip: [0; 4],
            depth: 0,
            mask_end: 0,
            color: false,
            cxform: [0; 8],
            alpha: 0.0,
        }
    }
}

unsafe fn dg_flash_field_snapshot(
    d: *mut dg_runtime_t,
    instance: *mut dg_flash_instance_t,
    field: *const dg_flash_field_t,
    out: *mut dg_flash_field_t,
    style: *mut dg_text_style_t,
) -> bool {
    if (*field).style.is_null() {
        lv_fail(
            (*d).values,
            c"Flash text field is missing its font descriptor".as_ptr(),
        );
        return false;
    }
    *out = *field;
    *style = *(*field).style;
    (*out).style = style;
    let vm = dg_flash_vm(instance);
    let object = dg_flash_object(instance);
    let mut view: dg_flash_view_t = zeroed();
    dg_flash_view(instance, &mut view);
    (*out).x = 0;
    (*out).y = 0;
    (*out).width = view.bounds[2].ceil() as i32 as i16;
    (*out).height = view.bounds[3].ceil() as i32 as i16;
    let mut wanted = u32::from((*style).size);
    let mut value = dg_avm1_get(vm, object, c"size".as_ptr());
    if lv_type(value) == LV_NUMBER && lv_numeric(value) > 0.0 && lv_numeric(value) <= 255.0 {
        wanted = lv_numeric(value) as u32;
    }
    value = dg_avm1_get(vm, object, c"font".as_ptr());
    if lv_type(value) == LV_STRING {
        let name = lv_cstr((*d).values, value);
        let mut matched: *const dg_text_style_t = ptr::null();
        if !(*style).font_name.is_null()
            && cstr_eq_ptr(name, (*style).font_name)
            && (*style).font_id != 255
            && u32::from((*style).size) == wanted
        {
            matched = (*field).style;
        }
        for loaded in 0..(*d).loaded_count as usize {
            if !matched.is_null() {
                break;
            }
            let movie = (*d).loaded[loaded];
            if movie.is_null() {
                continue;
            }
            for n in 0..usize::from((*movie).member_count) {
                if !matched.is_null() {
                    break;
                }
                let member = (*movie).members.add(n);
                let mut candidate = (*member).text_style;
                if !candidate.is_null()
                    && !(*candidate).font_name.is_null()
                    && u32::from((*candidate).size) == wanted
                    && (*candidate).font_id != 255
                    && cstr_eq_ptr(name, (*candidate).font_name)
                {
                    matched = candidate;
                }
                for f in 0..usize::from((*member).flash_field_count) {
                    if !matched.is_null() {
                        break;
                    }
                    candidate = (*(*member).flash_fields.add(f)).style;
                    if !candidate.is_null()
                        && !(*candidate).font_name.is_null()
                        && u32::from((*candidate).size) == wanted
                        && (*candidate).font_id != 255
                        && cstr_eq_ptr(name, (*candidate).font_name)
                    {
                        matched = candidate;
                    }
                }
                for f in 0..usize::from((*member).flash_font_count) {
                    if !matched.is_null() {
                        break;
                    }
                    candidate = *(*member).flash_fonts.add(f);
                    if !candidate.is_null()
                        && !(*candidate).font_name.is_null()
                        && u32::from((*candidate).size) == wanted
                        && (*candidate).font_id != 255
                        && cstr_eq_ptr(name, (*candidate).font_name)
                    {
                        matched = candidate;
                    }
                }
            }
        }
        if !matched.is_null() {
            let color = (*style).color;
            *style = *matched;
            (*style).color = color;
        } else {
            (*style).font_id = 255;
        }
    }
    value = dg_avm1_get(vm, object, c"textColor".as_ptr());
    if lv_type(value) == LV_NUMBER {
        (*style).color = (lv_numeric(value) as i64 as u32) & 0xffffff;
    }
    value = dg_avm1_get(vm, object, c"wordWrap".as_ptr());
    if lv_type(value) != LV_VOID {
        (*out).word_wrap = u8::from(dg_avm1_truth(vm, value));
    }
    value = dg_avm1_get(vm, object, c"multiline".as_ptr());
    if lv_type(value) != LV_VOID {
        (*out).multiline = u8::from(dg_avm1_truth(vm, value));
    }
    value = dg_avm1_get(vm, object, c"text".as_ptr());
    if lv_type(value) == LV_STRING {
        (*out).text = lv_cstr(dg_avm1_values(vm), value);
    }
    if !(*out).text.is_null() && *(*out).text != 0 && (*style).font_id == 255 {
        lv_fail(
            (*d).values,
            c"live Flash text font is absent from recovered font inventory".as_ptr(),
        );
        return false;
    }
    true
}

unsafe fn dg_flash_raster_allocate(
    d: *mut dg_runtime_t,
    out: *mut DgFlashRaster,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
) -> bool {
    if r <= l || b <= t {
        *out = DgFlashRaster::default();
        return true;
    }
    let width = (r - l) as u32;
    let height = (b - t) as u32;
    if width > 32767 || height > 32767 || u64::from(width) * u64::from(height) > 16 * 1024 * 1024 {
        lv_fail(
            (*d).values,
            c"Flash display-list raster dimensions exceeded".as_ptr(),
        );
        return false;
    }
    let pixels = c_calloc(
        (width as usize) * (height as usize),
        size_of::<u32>(),
    ) as *mut u32;
    if pixels.is_null() {
        lv_fail((*d).values, c"Flash display-list RGBA allocation".as_ptr());
        return false;
    }
    *out = DgFlashRaster {
        left: l,
        top: t,
        width,
        height,
        pixels,
    };
    true
}

#[inline]
unsafe fn dg_flash_raster_sample(layer: &DgFlashRasterLayer, mut x: f32, mut y: f32) -> u32 {
    if !layer.has_inv {
        return 0;
    }
    x -= layer.matrix[4];
    y -= layer.matrix[5];
    let u = layer.inv[0] * x + layer.inv[1] * y - layer.source.left as f32;
    let v = layer.inv[2] * x + layer.inv[3] * y - layer.source.top as f32;
    if u < 0.0 || v < 0.0 || u >= layer.source.width as f32 || v >= layer.source.height as f32 {
        return 0;
    }
    let pixel = *layer
        .source
        .pixels
        .add((v as u32 as usize) * (layer.source.width as usize) + (u as u32 as usize));
    if !layer.color {
        if layer.alpha == 100.0 {
            return pixel;
        }
        let a = (((pixel >> 24) as f32) * layer.alpha / 100.0) as u32;
        return (pixel & 0xffffff) | (a << 24);
    }
    let mut bytes = [
        pixel & 255,
        (pixel >> 8) & 255,
        (pixel >> 16) & 255,
        pixel >> 24,
    ];
    for n in 0..4 {
        let value =
            (bytes[n] as i32) * i32::from(layer.cxform[n]) / 256 + i32::from(layer.cxform[n + 4]);
        bytes[n] = value.clamp(0, 255) as u32;
    }
    bytes[3] = ((bytes[3] as f32) * layer.alpha / 100.0) as u32;
    bytes[0] | (bytes[1] << 8) | (bytes[2] << 16) | (bytes[3] << 24)
}

unsafe fn dg_flash_path_fill(points: *const dg_flash_point_t, count: u32, x: f32, y: f32) -> bool {
    let mut inside = false;
    if count < 3 {
        return false;
    }
    let mut previous = count - 1;
    for n in 0..count {
        let pn = *points.add(n as usize);
        let pp = *points.add(previous as usize);
        if (pn.y > y) != (pp.y > y) && x < (pp.x - pn.x) * (y - pn.y) / (pp.y - pn.y) + pn.x {
            inside = !inside;
        }
        previous = n;
    }
    inside
}

unsafe fn dg_flash_path_line(
    points: *const dg_flash_point_t,
    count: u32,
    x: f32,
    y: f32,
    radius: f32,
) -> bool {
    for n in 1..count {
        let pa = *points.add((n - 1) as usize);
        let pb = *points.add(n as usize);
        let dx = pb.x - pa.x;
        let dy = pb.y - pa.y;
        let length = dx * dx + dy * dy;
        let mut t = if length != 0.0 {
            ((x - pa.x) * dx + (y - pa.y) * dy) / length
        } else {
            0.0
        };
        t = t.clamp(0.0, 1.0);
        let xx = x - pa.x - t * dx;
        let yy = y - pa.y - t * dy;
        if xx * xx + yy * yy <= radius * radius {
            return true;
        }
    }
    false
}

unsafe fn dg_flash_raster_graphics(
    d: *mut dg_runtime_t,
    instance: *mut dg_flash_instance_t,
    scale: f32,
    geometric: bool,
    out: *mut DgFlashRaster,
) -> bool {
    let mut paths: *const dg_flash_path_t = ptr::null();
    let mut points: *const dg_flash_point_t = ptr::null();
    let count = dg_flash_graphics(instance, &mut paths, &mut points);
    *out = DgFlashRaster::default();
    let mut bounds = [0.0f32; 4];
    let mut any = false;
    for p in 0..count as usize {
        let path = &*paths.add(p);
        if geometric && !path.filled {
            continue;
        }
        let margin = if path.stroked && !geometric {
            path.line_width.max(1.0 / scale) / 2.0
        } else {
            0.0
        };
        for n in 0..path.count as usize {
            let pt = *points.add(path.first as usize + n);
            if !any {
                bounds[0] = pt.x - margin;
                bounds[1] = pt.y - margin;
                bounds[2] = pt.x + margin;
                bounds[3] = pt.y + margin;
                any = true;
            } else {
                bounds[0] = bounds[0].min(pt.x - margin);
                bounds[1] = bounds[1].min(pt.y - margin);
                bounds[2] = bounds[2].max(pt.x + margin);
                bounds[3] = bounds[3].max(pt.y + margin);
            }
        }
    }
    if !any {
        return true;
    }
    if !dg_flash_raster_allocate(
        d,
        out,
        (bounds[0] * scale).floor() as i32,
        (bounds[1] * scale).floor() as i32,
        (bounds[2] * scale).ceil() as i32,
        (bounds[3] * scale).ceil() as i32,
    ) {
        return false;
    }
    let out_ref = &*out;
    for p in 0..count as usize {
        let path = &*paths.add(p);
        if geometric && !path.filled {
            continue;
        }
        if path.count == 0 {
            continue;
        }
        let pts = points.add(path.first as usize);
        let radius = path.line_width.max(1.0 / scale) / 2.0;
        let margin = if path.stroked && !geometric {
            radius
        } else {
            0.0
        };
        let pt0 = *pts;
        let mut pmin_x = pt0.x;
        let mut pmin_y = pt0.y;
        let mut pmax_x = pt0.x;
        let mut pmax_y = pt0.y;
        for n in 1..path.count as usize {
            let pt = *pts.add(n);
            pmin_x = pmin_x.min(pt.x);
            pmin_y = pmin_y.min(pt.y);
            pmax_x = pmax_x.max(pt.x);
            pmax_y = pmax_y.max(pt.y);
        }
        let x0 = (((pmin_x - margin) * scale).floor() as i32 - out_ref.left)
            .clamp(0, out_ref.width as i32) as u32;
        let y0 = (((pmin_y - margin) * scale).floor() as i32 - out_ref.top)
            .clamp(0, out_ref.height as i32) as u32;
        let x1 = (((pmax_x + margin) * scale).ceil() as i32 - out_ref.left)
            .clamp(0, out_ref.width as i32) as u32;
        let y1 = (((pmax_y + margin) * scale).ceil() as i32 - out_ref.top)
            .clamp(0, out_ref.height as i32) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                let mut fill_n = 0u32;
                let mut line_n = 0u32;
                for sy in 0..4u32 {
                    let py = (out_ref.top as f32 + y as f32 + (sy as f32 + 0.5) / 4.0) / scale;
                    for sx in 0..4u32 {
                        let px = (out_ref.left as f32 + x as f32 + (sx as f32 + 0.5) / 4.0) / scale;
                        if path.filled && dg_flash_path_fill(pts, path.count, px, py) {
                            fill_n += 1;
                        }
                        if !geometric
                            && path.stroked
                            && dg_flash_path_line(pts, path.count, px, py, radius)
                        {
                            line_n += 1;
                        }
                    }
                }
                let at = (y as usize) * (out_ref.width as usize) + (x as usize);
                if fill_n != 0 {
                    let a = (if geometric { 255 } else { path.fill >> 24 }) * fill_n / 16;
                    *out_ref.pixels.add(at) = dg_rgba_blend(*out_ref.pixels.add(at), path.fill, a);
                }
                if line_n != 0 {
                    let a = (path.line >> 24) * line_n / 16;
                    *out_ref.pixels.add(at) = dg_rgba_blend(*out_ref.pixels.add(at), path.line, a);
                }
            }
        }
    }
    true
}

unsafe fn dg_flash_raster_instance(
    d: *mut dg_runtime_t,
    instance: *mut dg_flash_instance_t,
    host: &DgFlashRasterHost,
    out: *mut DgFlashRaster,
    nesting: u32,
    root: bool,
    geometric: bool,
) -> bool {
    *out = DgFlashRaster::default();
    let mut view: dg_flash_view_t = zeroed();
    if !dg_flash_view(instance, &mut view) || (!geometric && (!view.visible || view.alpha <= 0.0)) {
        return true;
    }
    if nesting >= 32 {
        lv_fail((*d).values, c"Flash display-list nesting exceeded".as_ptr());
        return false;
    }
    if !view.field.is_null() {
        let vm = dg_flash_vm(instance);
        if geometric
            && !dg_avm1_truth(
                vm,
                dg_avm1_get(vm, dg_flash_object(instance), c"embedFonts".as_ptr()),
            )
        {
            return true;
        }
        let Some(text_fn) = host.text else {
            lv_fail((*d).values, c"Flash text raster provider unavailable".as_ptr());
            return false;
        };
        return text_fn(host.context, instance, view.field, out);
    }
    let mut paths: *const dg_flash_path_t = ptr::null();
    let mut points: *const dg_flash_point_t = ptr::null();
    let graphics: u32 = if dg_flash_graphics(instance, &mut paths, &mut points) != 0 {
        1
    } else {
        0
    };
    let mut flash_views = Vec::new();
    crate::flash::runtime::dg_flash_layers(instance, &mut flash_views);
    let count = (flash_views.len() as u32) + graphics;
    let mut layers = vec![DgFlashRasterLayer::default(); count.max(1) as usize];
    let mut left = 0i32;
    let mut top = 0i32;
    let mut right = 0i32;
    let mut bottom = 0i32;
    let mut any = false;
    let mut ok = true;
    for n in 0..count {
        if !ok {
            break;
        }
        let item: dg_flash_layer_view_t = if n >= graphics {
            flash_views[(n - graphics) as usize]
        } else {
            zeroed()
        };
        let layer = &mut layers[n as usize];
        let p = item.layer;
        let mut child: dg_flash_view_t = zeroed();
        let live = !item.instance.is_null() && dg_flash_view(item.instance, &mut child);
        layer.depth = item.depth;
        layer.mask_end = if !p.is_null() {
            u32::from((*p).clip_depth)
        } else {
            0
        };
        let mask = geometric || layer.mask_end != 0;
        layer.alpha = if live && !mask { child.alpha } else { 100.0 };
        if live && !child.visible && !mask {
            continue;
        }
        layer.matrix[0] = 1.0;
        layer.matrix[3] = 1.0;
        if live {
            layer.matrix = child.matrix;
        } else if !p.is_null() && (*p).affine {
            for k in 0..6 {
                layer.matrix[k] = (*p).matrix[k] as f32 / 65536.0;
            }
        }
        layer.matrix[4] *= host.scale;
        layer.matrix[5] *= host.scale;
        if !mask && !p.is_null() && (*p).has_cxform {
            layer.color = true;
            layer.cxform = (*p).cxform;
        }
        if !mask && live && child.has_cxform {
            layer.color = true;
            layer.cxform = child.cxform;
        }
        if graphics != 0 && n == 0 {
            ok = dg_flash_raster_graphics(d, instance, host.scale, mask, &mut layer.source);
        } else if live
            && (p.is_null() || (*p).clip_id != 0 || (*p).button_id != 0 || (*p).field_id != 0)
        {
            ok = dg_flash_raster_instance(
                d,
                item.instance,
                host,
                &mut layer.source,
                nesting + 1,
                false,
                mask,
            );
        } else if !p.is_null() && !(*p).asset.is_null() && *(*p).asset != 0 {
            let mut raster = *p;
            if mask {
                if (*p).mask_asset.is_null() || *(*p).mask_asset == 0 {
                    lv_fail((*d).values, c"Flash geometric mask asset is missing".as_ptr());
                    ok = false;
                    continue;
                }
                raster.asset = (*p).mask_asset;
            }
            if let Some(asset_fn) = host.asset {
                ok = asset_fn(host.context, &raster, &mut layer.source);
            } else {
                ok = false;
            }
        } else if !p.is_null() && ((*p).clip_id != 0 || (*p).field_id != 0 || (*p).button_id != 0) {
            lv_fail(
                (*d).values,
                c"Flash display-list instance missing at render".as_ptr(),
            );
            ok = false;
        }
        if !ok || layer.source.pixels.is_null() {
            continue;
        }
        let s = layer.source;
        let m = layer.matrix;
        let det = m[0] * m[3] - m[1] * m[2];
        if det.abs() >= 0.0000001f32 {
            let inv_det = 1.0f32 / det;
            layer.inv[0] = m[3] * inv_det;
            layer.inv[1] = -m[2] * inv_det;
            layer.inv[2] = -m[1] * inv_det;
            layer.inv[3] = m[0] * inv_det;
            layer.has_inv = true;
        }
        let px = [
            s.left as f32,
            s.left as f32 + s.width as f32,
            s.left as f32 + s.width as f32,
            s.left as f32,
        ];
        let py = [
            s.top as f32,
            s.top as f32,
            s.top as f32 + s.height as f32,
            s.top as f32 + s.height as f32,
        ];
        let mut ll = 0i32;
        let mut lt = 0i32;
        let mut lr = 0i32;
        let mut lb = 0i32;
        for k in 0..4 {
            let x = m[0] * px[k] + m[2] * py[k] + m[4];
            let y = m[1] * px[k] + m[3] * py[k] + m[5];
            if !x.is_finite() || !y.is_finite() || x.abs() > 1_000_000.0 || y.abs() > 1_000_000.0 {
                lv_fail((*d).values, c"invalid Flash raster transform".as_ptr());
                ok = false;
                break;
            }
            let l = x.floor() as i32;
            let t = y.floor() as i32;
            let r = x.ceil() as i32;
            let b = y.ceil() as i32;
            if k == 0 {
                ll = l;
                lr = r;
                lt = t;
                lb = b;
            } else {
                if l < ll {
                    ll = l;
                }
                if r > lr {
                    lr = r;
                }
                if t < lt {
                    lt = t;
                }
                if b > lb {
                    lb = b;
                }
            }
            if !any {
                left = l;
                right = r;
                top = t;
                bottom = b;
                any = true;
            } else {
                if l < left {
                    left = l;
                }
                if r > right {
                    right = r;
                }
                if t < top {
                    top = t;
                }
                if b > bottom {
                    bottom = b;
                }
            }
        }
        layer.clip = [ll, lt, lr, lb];
    }
    if root {
        left = 0;
        top = 0;
        right = (f32::from((*view.member).width) * host.scale).ceil() as i32;
        bottom = (f32::from((*view.member).height) * host.scale).ceil() as i32;
        any = true;
    }
    if ok && any {
        ok = dg_flash_raster_allocate(d, out, left, top, right, bottom);
    }
    if ok && !(*out).pixels.is_null() {
        let out_ref = &*out;
        for n in 0..count as usize {
            let layer = &layers[n];
            if layer.source.pixels.is_null() || layer.mask_end != 0 || !layer.has_inv {
                continue;
            }
            let x0 = (layer.clip[0] - out_ref.left).max(0);
            let y0 = (layer.clip[1] - out_ref.top).max(0);
            let x1 = (layer.clip[2] - out_ref.left).min(out_ref.width as i32);
            let y1 = (layer.clip[3] - out_ref.top).min(out_ref.height as i32);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let mut has_masks = false;
            for mask in 0..n {
                if layers[mask].mask_end >= layer.depth && layers[mask].mask_end != 0 {
                    has_masks = true;
                    break;
                }
            }
            for y in y0..y1 {
                let py = out_ref.top as f32 + y as f32 + 0.5;
                let dst_row = out_ref.pixels.add((y as usize) * (out_ref.width as usize));
                for x in x0..x1 {
                    let px = out_ref.left as f32 + x as f32 + 0.5;
                    let source = dg_flash_raster_sample(layer, px, py);
                    let mut alpha = source >> 24;
                    if alpha == 0 {
                        continue;
                    }
                    if has_masks {
                        for mask in 0..n {
                            if alpha == 0 {
                                break;
                            }
                            if layers[mask].mask_end >= layer.depth && layers[mask].mask_end != 0 {
                                alpha = dg_div255(
                                    alpha * (dg_flash_raster_sample(&layers[mask], px, py) >> 24),
                                );
                            }
                        }
                    }
                    if alpha != 0 {
                        let dst = dst_row.add(x as usize);
                        *dst = dg_rgba_blend(*dst, source, alpha);
                    }
                }
            }
        }
    }
    for n in 0..count as usize {
        c_free(layers[n].source.pixels as *mut u8);
    }
    if !ok {
        c_free((*out).pixels as *mut u8);
        *out = DgFlashRaster::default();
    }
    ok
}

unsafe fn dg_flash_render(
    d: *mut dg_runtime_t,
    sprite: u32,
    host: &DgFlashRasterHost,
    out: *mut DgFlashRaster,
) -> bool {
    *out = DgFlashRaster::default();
    let root = dg_flash_root(d, sprite);
    if root.is_null() {
        lv_fail((*d).values, c"Flash root instance missing at render".as_ptr());
        return false;
    }
    dg_flash_raster_instance(d, root, host, out, 0, true, false)
}

// ---------------------------------------------------------------------------
// Film-loop cache keys (runtime/compositor/compositor_film.h)
// ---------------------------------------------------------------------------

struct WcFilmKey {
    data: *mut u8,
    count: usize,
    capacity: usize,
    identity_bytes: usize,
    valid: bool,
}

impl Default for WcFilmKey {
    fn default() -> Self {
        Self {
            data: ptr::null_mut(),
            count: 0,
            capacity: 0,
            identity_bytes: 0,
            valid: false,
        }
    }
}

unsafe fn film_key_add(key: &mut WcFilmKey, data: *const u8, bytes: usize) {
    if !key.valid {
        return;
    }
    if bytes > 1024 * 1024 - key.count {
        key.valid = false;
        return;
    }
    if key.count + bytes > key.capacity {
        let mut capacity = if key.capacity != 0 {
            key.capacity * 2
        } else {
            2048
        };
        if capacity < key.count + bytes {
            capacity = key.count + bytes;
        }
        let grown = c_realloc(key.data, capacity);
        if grown.is_null() {
            key.valid = false;
            return;
        }
        key.data = grown;
        key.capacity = capacity;
    }
    if bytes != 0 {
        ptr::copy_nonoverlapping(data, key.data.add(key.count), bytes);
        key.count += bytes;
    }
}

#[inline]
unsafe fn film_key_val<T>(key: &mut WcFilmKey, val: &T) {
    film_key_add(key, (val as *const T) as *const u8, size_of::<T>());
}

unsafe fn film_key_string(key: &mut WcFilmKey, text: *const c_char) {
    if text.is_null() {
        let nul: u8 = 0;
        film_key_add(key, &nul, 1);
    } else {
        let bytes = cstr_bytes(text);
        film_key_add(key, bytes.as_ptr(), bytes.len() + 1);
    }
}

unsafe fn film_key_member(key: &mut WcFilmKey, d: *mut dg_runtime_t, m: *const dg_member_t) {
    film_key_add(key, m as *const u8, size_of::<dg_member_t>());
    film_key_string(key, (*m).asset);
    let pattern = dg_member_pattern(d, m);
    film_key_val(key, &pattern);
    let shape_kind = crate::director::core::dg_member_shape_kind(d, m);
    let line_dir = crate::director::core::dg_member_line_direction(d, m);
    film_key_val(key, &shape_kind);
    film_key_val(key, &line_dir);
    let mutable = dg_member_image(d, (*m).id);
    film_key_val(key, &mutable);
    if !mutable.is_null() {
        film_key_add(key, mutable as *const u8, size_of::<crate::c_abi::dg_pixel_image_t>());
        film_key_val(key, &(*d).visual_revision);
    }
    if (*m).type_ == 3 || (*m).type_ == 7 {
        film_key_string(key, (*m).text);
        film_key_val(key, &(*d).visual_revision);
    }
}

unsafe fn film_key_frame(
    key: &mut WcFilmKey,
    d: *mut dg_runtime_t,
    parent: u32,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
    frame: *const dg_film_frame_t,
    depth: u32,
) {
    if !key.valid {
        return;
    }
    if depth >= 8
        || (*member).source_xtra != 0
        || (*member).flash_field_count != 0
        || (*member).flash_clip_count != 0
    {
        key.valid = false;
        return;
    }
    let mut instance = 0u32;
    let mut revision = 0u32;
    if !dg_film_visual_state(d, parent, sprite, member, &mut instance, &mut revision) {
        key.valid = false;
        return;
    }
    film_key_val(key, &instance);
    film_key_val(key, &revision);
    film_key_member(key, d, member);
    film_key_val(key, &(*frame).count);
    for i in 0..usize::from((*frame).count) {
        if !key.valid {
            break;
        }
        let layer = (*frame).layers.add(i);
        if (*layer).affine || (!(*layer).name.is_null() && *(*layer).name != 0) {
            key.valid = false;
            break;
        }
        let mut child: dg_sprite_t = zeroed();
        if !dg_film_layer_sprite(d, parent, layer, &mut child) {
            continue;
        }
        film_key_val(key, &(*layer).channel);
        film_key_val(key, &child.value);
        film_key_string(key, (*layer).asset);
        let m = dg_member(d, child.value.member);
        if m.is_null() {
            continue;
        }
        if (*m).type_ == 9
            || dg_is_video(m)
            || (*m).source_xtra != 0
            || (*m).flash_field_count != 0
            || (*m).flash_clip_count != 0
        {
            key.valid = false;
            break;
        }
        film_key_member(key, d, m);
        if child.value.ink == 9 {
            let mask = dg_member(d, (*m).id + 1);
            film_key_val(key, &mask);
            if !mask.is_null() {
                film_key_member(key, d, mask);
            }
        }
        if (*m).type_ == 2 && ((*m).film_track_count != 0 || !(*m).film_frames.is_null()) {
            let mut nested: dg_film_frame_t = zeroed();
            let owned = dg_film_frame_resolve(d, DG_SPRITES, &child, m, &mut nested);
            if owned.is_null() {
                key.valid = false;
                break;
            }
            film_key_frame(key, d, DG_SPRITES, &child, m, &nested, depth + 1);
            c_free(owned as *mut u8);
        } else if (*m).type_ == 2 {
            film_key_string(key, dg_film_asset(m, &child));
        }
    }
}

unsafe fn film_key(
    d: *mut dg_runtime_t,
    parent: u32,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
    frame: *const dg_film_frame_t,
) -> WcFilmKey {
    let mut key = WcFilmKey {
        valid: true,
        ..Default::default()
    };
    film_key_val(&mut key, &d);
    film_key_val(&mut key, &(*d).movie);
    let mut instance = 0u32;
    let mut revision = 0u32;
    if !dg_film_visual_state(d, parent, sprite, member, &mut instance, &mut revision) {
        key.valid = false;
    }
    film_key_val(&mut key, &instance);
    key.identity_bytes = key.count;
    let palette = dg_stage_palette(d);
    if !palette.is_null() {
        film_key_add(&mut key, palette as *const u8, 256 * size_of::<u32>());
    }
    film_key_frame(&mut key, d, parent, sprite, member, frame, 0);
    let masked = (*sprite).value.ink == 9 && !dg_film_container_effects(d, member);
    film_key_val(&mut key, &masked);
    if masked {
        let mask = dg_member(d, (*member).id + 1);
        film_key_val(&mut key, &mask);
        if !mask.is_null() {
            film_key_member(&mut key, d, mask);
        }
    }
    key
}

// ---------------------------------------------------------------------------
// Scene prefix caching (runtime/compositor/compositor_prefix.h)
// ---------------------------------------------------------------------------

unsafe fn prefix_member(
    key: &mut WcFilmKey,
    d: *mut dg_runtime_t,
    member: *const dg_member_t,
) -> bool {
    if member.is_null()
        || (*member).source_xtra != 0
        || (*member).flash_field_count != 0
        || (*member).flash_clip_count != 0
        || (*member).flash_direct_to_stage != 0
        || !dg_member_image(d, (*member).id).is_null()
    {
        return false;
    }
    if !matches!((*member).type_, 1 | 5 | 8 | 12) {
        return false;
    }
    film_key_member(key, d, member);
    if (*member).type_ == 8 {
        film_key_string(key, dg_shape_texture(d, member, dg_member_pattern(d, member)));
    }
    key.valid
}

unsafe fn prefix_key(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    order: *const u16,
    count: u32,
    end: &mut u32,
) -> WcFilmKey {
    let mut key = WcFilmKey {
        valid: true,
        ..Default::default()
    };
    *end = 0;
    let palette = dg_stage_palette(d);
    if (*d).movie.is_null()
        || palette.is_null()
        || (*c).image_budget < wc_stage_bytes(c)
        || (*d).trail_count != 0
    {
        key.valid = false;
        return key;
    }
    film_key_val(&mut key, &d);
    film_key_val(&mut key, &(*d).movie);
    key.identity_bytes = key.count;
    film_key_val(&mut key, &(*d).stage_color);
    film_key_add(&mut key, palette as *const u8, 256 * size_of::<u32>());
    let mut area: u64 = 0;
    let mut providers: u32 = 0;
    for draw in 0..count {
        let channel = u32::from(*order.add(draw as usize));
        let sprite = &(*d).sprites[channel as usize];
        let member = dg_member(d, sprite.value.member);
        let accepted = key.count;
        if !prefix_member(&mut key, d, member) {
            key.count = accepted;
            break;
        }
        if sprite.value.ink == 9 {
            let mask = dg_member(d, (*member).id + 1);
            film_key_val(&mut key, &mask);
            if !mask.is_null() && (*mask).type_ == 1 && !prefix_member(&mut key, d, mask) {
                key.count = accepted;
                break;
            }
        }
        film_key_val(&mut key, &channel);
        film_key_val(&mut key, sprite);
        let mut l = 0;
        let mut t = 0;
        let mut r = 0;
        let mut b = 0;
        dg_sprite_bounds(d, sprite, &mut l, &mut t, &mut r, &mut b);
        if l < 0 {
            l = 0;
        }
        if t < 0 {
            t = 0;
        }
        if r > (*c).width as i32 {
            r = (*c).width as i32;
        }
        if b > (*c).height as i32 {
            b = (*c).height as i32;
        }
        if r > l && b > t {
            area += (r - l) as u64 * (b - t) as u64;
            providers += 1;
        }
        *end = draw + 1;
    }
    if providers < 2 || area < (u64::from((*c).width) * u64::from((*c).height)) / 2 {
        key.valid = false;
    }
    key
}

unsafe fn prefix_capture(c: *mut wc_t, key: &WcFilmKey, pixels: *const u32) {
    let bytes = wc_stage_bytes(c);
    let copy = c_malloc(bytes) as *mut u32;
    if copy.is_null() {
        return;
    }
    ptr::copy_nonoverlapping(pixels as *const u8, copy as *mut u8, bytes);
    let mut image: wc_image_t = zeroed();
    image.width = (*c).width;
    image.height = (*c).height;
    image.cover_r = (*c).width;
    image.cover_b = (*c).height;
    image.pixels = copy;
    image.follow_alpha = true;
    if !wc_plane_keep(
        c,
        3,
        key.data as *const c_void,
        key.count,
        key.identity_bytes,
        &image,
    )
    .is_null()
    {
        (*c).prefix_builds += 1;
    } else {
        c_free(copy as *mut u8);
    }
}

// ---------------------------------------------------------------------------
// Damage-rectangle tracking (runtime/compositor/compositor_damage.h)
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Copy, Clone, Default)]
struct WcRect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct WcSceneItem {
    channel: u16,
    direct: u8,
    sprite_type: u8,
    member_id: u32,
    member: *const dg_member_t,
    mask: *const dg_member_t,
    x: i16,
    y: i16,
    width: i16,
    height: i16,
    loc_z: i16,
    ink: u8,
    blend: u8,
    flags: u8,
    fore: u8,
    back: u8,
    thickness: u8,
    spec_stretch: u8,
    fore_rgb: u32,
    back_rgb: u32,
    rotation: i32,
    skew: i32,
    stretch: bool,
    flip_h: bool,
    flip_v: bool,
    custom_quad: bool,
    quad: [f32; 8],
    film_frame: u32,
    film_instance: u16,
    flash_variant: u8,
    flash_clock: u8,
    pattern: u32,
    button_hilite: bool,
    film_sig: [u64; 2],
    bounds: WcRect,
    dynamic: bool,
}

#[inline]
const fn damage_rect_empty(r: WcRect) -> bool {
    r.r <= r.l || r.b <= r.t
}

#[inline]
const fn damage_rect_area(r: WcRect) -> u64 {
    if damage_rect_empty(r) {
        0
    } else {
        (r.r - r.l) as u64 * (r.b - r.t) as u64
    }
}

#[inline]
const fn damage_rect_union(a: WcRect, b: WcRect) -> WcRect {
    WcRect {
        l: if a.l < b.l { a.l } else { b.l },
        t: if a.t < b.t { a.t } else { b.t },
        r: if a.r > b.r { a.r } else { b.r },
        b: if a.b > b.b { a.b } else { b.b },
    }
}

#[inline]
const fn damage_rect_touches(a: WcRect, b: WcRect) -> bool {
    a.l <= b.r && b.l <= a.r && a.t <= b.b && b.t <= a.b
}

unsafe fn damage_member_static(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    ink: u32,
    depth: u32,
) -> bool {
    if m.is_null() {
        return true;
    }
    if depth > 4
        || (*m).source_xtra != 0
        || (*m).flash_clip_count != 0
        || (*m).flash_field_count != 0
        || (*m).flash_direct_to_stage != 0
        || dg_is_video(m)
        || !dg_member_image(d, (*m).id).is_null()
    {
        return false;
    }
    if ink == 9 {
        let mask = dg_member(d, (*m).id + 1);
        if !mask.is_null() && (*mask).type_ == 1 && !dg_member_image(d, (*mask).id).is_null() {
            return false;
        }
    }
    if depth > 0 && dg_button_kind(m) != 0 {
        return false;
    }
    if matches!((*m).type_, 1 | 5 | 12) {
        return dg_button_kind(m) == 0;
    }
    if (*m).type_ == 8 {
        return true;
    }
    if (*m).type_ == 3 || (*m).type_ == 7 {
        if (*d).hilite_member == (*m).id {
            return false;
        }
        for j in 0..(*d).field_count as usize {
            if (*d).field_members[j] == (*m).id {
                return false;
            }
        }
        for j in 0..usize::from((*d).text_format_count) {
            if (*d).text_format_members[j] == (*m).id {
                return false;
            }
        }
        return true;
    }
    false
}

unsafe fn damage_sig_bytes(sig: &mut [u64; 2], data: *const u8, len: usize) {
    let slice = core::slice::from_raw_parts(data, len);
    for &b in slice {
        sig[0] = (sig[0] ^ u64::from(b)).wrapping_mul(1099511628211u64);
        sig[1] = sig[1]
            .wrapping_mul(6364136223846793005u64)
            .wrapping_add(u64::from(b))
            .wrapping_add(1442695040888963407u64);
    }
}

#[inline]
unsafe fn damage_sig_val<T>(sig: &mut [u64; 2], val: &T) {
    damage_sig_bytes(sig, (val as *const T) as *const u8, size_of::<T>());
}

unsafe fn damage_film_frame_static(
    d: *mut dg_runtime_t,
    frame: *const dg_film_frame_t,
    depth: u32,
    sig: &mut [u64; 2],
) -> bool {
    if frame.is_null() || depth > 4 {
        return false;
    }
    damage_sig_val(sig, &(*frame).count);
    for k in 0..usize::from((*frame).count) {
        let item = (*frame).layers.add(k);
        damage_sig_val(sig, &(*item).channel);
        damage_sig_val(sig, &(*item).film_frame);
        damage_sig_val(sig, &(*item).value);
        damage_sig_val(sig, &(*item).affine);
        if (*item).affine {
            damage_sig_val(sig, &(*item).matrix);
        }
        if !(*item).asset.is_null() {
            let bytes = cstr_bytes((*item).asset);
            damage_sig_bytes(sig, bytes.as_ptr(), bytes.len() + 1);
        }
        if (*item).value.member == 0 && ((*item).asset.is_null() || *(*item).asset == 0) {
            return false;
        }
        if !(*item).asset.is_null() && *(*item).asset != 0 {
            continue;
        }
        let lm = dg_member(d, (*item).value.member);
        if lm.is_null() {
            continue;
        }
        if (*lm).type_ == 2 {
            if (*lm).source_xtra != 0
                || (*lm).flash_clip_count != 0
                || (*lm).flash_field_count != 0
                || (*lm).flash_direct_to_stage != 0
                || (*lm).film_track_count != 0
            {
                return false;
            }
            if !(*lm).film_frames.is_null() {
                let mut child: dg_sprite_t = zeroed();
                child.value = (*item).value;
                child.film_frame = u32::from((*item).film_frame);
                let sub = (*lm)
                    .film_frames
                    .add(dg_film_storage_pose(lm, &child) as usize);
                if !damage_film_frame_static(d, sub, depth + 1, sig) {
                    return false;
                }
            }
            if (*item).value.ink == 9 {
                let mask = dg_member(d, (*lm).id + 1);
                if !mask.is_null()
                    && (*mask).type_ == 1
                    && !dg_member_image(d, (*mask).id).is_null()
                {
                    return false;
                }
            }
        } else if !damage_member_static(d, lm, u32::from((*item).value.ink), depth + 1) {
            return false;
        }
    }
    true
}

unsafe fn damage_sprite_static(
    d: *mut dg_runtime_t,
    channel: u32,
    s: *const dg_sprite_t,
    m: *const dg_member_t,
    sig: &mut [u64; 2],
) -> bool {
    sig[0] = 14695981039346656037u64;
    sig[1] = 0x9e3779b97f4a7c15u64;
    if m.is_null() {
        return true;
    }
    if (*m).type_ == 2 {
        let d10 = dg_p_d10(&(*d).profile);
        if (*m).source_xtra != 0
            || (*m).flash_clip_count != 0
            || (*m).flash_field_count != 0
            || (*m).flash_direct_to_stage != 0
            || (d10 && dg_film_driven(d, channel))
        {
            return false;
        }
        if (*s).value.ink == 9 {
            let mask = dg_member(d, (*m).id + 1);
            if !mask.is_null() && (*mask).type_ == 1 && !dg_member_image(d, (*mask).id).is_null() {
                return false;
            }
        }
        if !d10 || ((*m).film_frames.is_null() && (*m).film_track_count == 0) {
            return true;
        }
        if !(*m).film_frames.is_null() {
            let sub = (*m).film_frames.add(dg_film_storage_pose(m, s) as usize);
            return damage_film_frame_static(d, sub, 0, sig);
        }
        let mut resolved: dg_film_frame_t = zeroed();
        let layers = dg_film_frame_resolve(d, channel, s, m, &mut resolved);
        if layers.is_null() {
            return false;
        }
        let ok = damage_film_frame_static(d, &resolved, 0, sig);
        c_free(layers as *mut u8);
        return ok;
    }
    damage_member_static(d, m, u32::from((*s).value.ink), 0)
}

fn damage_item_equal(a: &WcSceneItem, b: &WcSceneItem) -> bool {
    if a.dynamic || b.dynamic {
        return false;
    }
    if a.channel != b.channel
        || a.direct != b.direct
        || a.sprite_type != b.sprite_type
        || a.member_id != b.member_id
        || a.member != b.member
        || a.mask != b.mask
        || a.x != b.x
        || a.y != b.y
        || a.width != b.width
        || a.height != b.height
        || a.loc_z != b.loc_z
        || a.ink != b.ink
        || a.blend != b.blend
        || a.flags != b.flags
        || a.fore != b.fore
        || a.back != b.back
        || a.thickness != b.thickness
        || a.spec_stretch != b.spec_stretch
        || a.fore_rgb != b.fore_rgb
        || a.back_rgb != b.back_rgb
        || a.rotation != b.rotation
        || a.skew != b.skew
        || a.stretch != b.stretch
        || a.flip_h != b.flip_h
        || a.flip_v != b.flip_v
        || a.custom_quad != b.custom_quad
        || a.film_frame != b.film_frame
        || a.film_instance != b.film_instance
        || a.flash_variant != b.flash_variant
        || a.flash_clock != b.flash_clock
        || a.pattern != b.pattern
        || a.button_hilite != b.button_hilite
        || a.film_sig[0] != b.film_sig[0]
        || a.film_sig[1] != b.film_sig[1]
        || a.bounds.l != b.bounds.l
        || a.bounds.t != b.bounds.t
        || a.bounds.r != b.bounds.r
        || a.bounds.b != b.bounds.b
    {
        return false;
    }
    if a.custom_quad {
        for k in 0..8 {
            if a.quad[k].to_bits() != b.quad[k].to_bits() {
                return false;
            }
        }
    }
    true
}

unsafe fn damage_snapshot(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    order: *const u16,
    count: u32,
    out_items: *mut *mut WcSceneItem,
    out_count: &mut u32,
    out_cap: &mut u32,
) -> bool {
    let d10 = dg_p_d10(&(*d).profile);
    let cap_text_box = dg_p_cap_text_box(&(*d).profile);
    let mut used = 0u32;
    for direct in 0..2u32 {
        if direct != 0 && !d10 {
            continue;
        }
        for draw in 0..count {
            let i = u32::from(*order.add(draw as usize));
            let s = &(*d).sprites[i as usize];
            let m = dg_member(d, s.value.member);
            if d10 && (!m.is_null() && (*m).flash_direct_to_stage != 0) != (direct != 0) {
                continue;
            }
            if !m.is_null() && matches!((*m).type_, 4 | 6 | 11 | 14) {
                continue;
            }
            if !m.is_null()
                && matches!((*m).type_, 1 | 2 | 5 | 12)
                && ((*m).width == 0 || (*m).height == 0)
                && dg_member_image(d, (*m).id).is_null()
            {
                continue;
            }
            let forced_opaque = direct != 0 || (d10 && dg_film_container_effects(d, m));
            if !s.visible || s.value.type_ == 0 || (!forced_opaque && dg_sprite_opacity(d, s) == 0)
            {
                continue;
            }
            let mut l = 0;
            let mut t = 0;
            let mut r = 0;
            let mut b = 0;
            dg_sprite_bounds(d, s, &mut l, &mut t, &mut r, &mut b);
            if d10 && !m.is_null() && (*m).flash_field_count != 0 {
                l = 0;
                t = 0;
                r = (*c).width as i32;
                b = (*c).height as i32;
            }
            if cap_text_box && !m.is_null() && ((*m).type_ == 3 || (*m).type_ == 7) {
                let mut box_s: dg_text_box_settings_t = zeroed();
                if dg_text_box_settings(d, (*m).id, &mut box_s) && box_s.present {
                    let gl = box_s.margin as i32;
                    let gt = (box_s.margin as i32) / 2;
                    let gb = (box_s.margin as i32) - gt;
                    let n = box_s.border as i32;
                    let sh = box_s.shadow as i32;
                    l -= gl + n;
                    t -= gt + n;
                    r += gl + n + if sh > 0 { sh } else { 0 };
                    b += gb + n + if sh > 0 { sh } else { 0 };
                    if sh < 0 {
                        l += sh;
                        t += sh;
                    }
                }
            }
            if l < 0 {
                l = 0;
            }
            if t < 0 {
                t = 0;
            }
            if r > (*c).width as i32 {
                r = (*c).width as i32;
            }
            if b > (*c).height as i32 {
                b = (*c).height as i32;
            }
            if r <= l || b <= t {
                continue;
            }
            if used == *out_cap {
                let next = if *out_cap != 0 { *out_cap * 2 } else { 64 };
                let grown = c_realloc(
                    *out_items as *mut u8,
                    (next as usize) * size_of::<WcSceneItem>(),
                ) as *mut WcSceneItem;
                if grown.is_null() {
                    return false;
                }
                *out_items = grown;
                *out_cap = next;
            }
            let mask = if !m.is_null() && s.value.ink == 9 {
                dg_member(d, (*m).id + 1)
            } else {
                ptr::null()
            };
            let mut film_sig = [0u64; 2];
            let is_static = damage_sprite_static(d, i, s, m, &mut film_sig);
            let mut item = WcSceneItem {
                channel: i as u16,
                direct: direct as u8,
                sprite_type: s.value.type_,
                member_id: s.value.member,
                member: m,
                mask,
                x: s.value.x,
                y: s.value.y,
                width: s.value.width,
                height: s.value.height,
                loc_z: s.value.loc_z,
                ink: s.value.ink,
                blend: s.value.blend,
                flags: s.value.flags,
                fore: s.value.fore,
                back: s.value.back,
                thickness: s.value.thickness,
                spec_stretch: s.value.stretch,
                fore_rgb: s.value.fore_rgb,
                back_rgb: s.value.back_rgb,
                rotation: s.value.rotation,
                skew: s.value.skew,
                stretch: s.stretch,
                flip_h: s.flip_h,
                flip_v: s.flip_v,
                custom_quad: s.custom_quad,
                quad: [0.0; 8],
                film_frame: s.film_frame,
                film_instance: s.film_instance,
                flash_variant: s.flash_variant,
                flash_clock: s.flash_clock,
                pattern: if !m.is_null() && (*m).type_ == 8 {
                    dg_member_pattern(d, m)
                        | (crate::director::core::dg_member_shape_kind(d, m) << 8)
                        | (u32::from(crate::director::core::dg_member_line_direction(d, m)) << 12)
                } else {
                    0
                },
                button_hilite: if !m.is_null() && dg_button_kind(m) != 0 {
                    dg_button_hilite(d, (*m).id)
                } else {
                    false
                },
                film_sig,
                bounds: WcRect { l, t, r, b },
                dynamic: !is_static,
            };
            if s.custom_quad {
                item.quad = s.quad;
            }
            *(*out_items).add(used as usize) = item;
            used += 1;
        }
    }
    *out_count = used;
    true
}

fn damage_push_rect(rects: &mut [WcRect; WC_DAMAGE_RECTS], count: &mut usize, mut r: WcRect) {
    if damage_rect_empty(r) {
        return;
    }
    loop {
        let mut merged = false;
        for i in 0..*count {
            if damage_rect_touches(rects[i], r) {
                r = damage_rect_union(rects[i], r);
                *count -= 1;
                rects[i] = rects[*count];
                merged = true;
                break;
            }
        }
        if !merged {
            break;
        }
    }
    if *count < WC_DAMAGE_RECTS {
        rects[*count] = r;
        *count += 1;
        return;
    }
    let mut all = [WcRect::default(); WC_DAMAGE_RECTS + 1];
    all[..WC_DAMAGE_RECTS].copy_from_slice(&rects[..WC_DAMAGE_RECTS]);
    all[WC_DAMAGE_RECTS] = r;
    let mut n = WC_DAMAGE_RECTS + 1;
    let mut best_waste = u64::MAX;
    let mut best_a = 0usize;
    let mut best_b = 1usize;
    for i in 0..n {
        for j in (i + 1)..n {
            let u = damage_rect_union(all[i], all[j]);
            let waste = damage_rect_area(u)
                .wrapping_sub(damage_rect_area(all[i]))
                .wrapping_sub(damage_rect_area(all[j]));
            if waste < best_waste {
                best_waste = waste;
                best_a = i;
                best_b = j;
            }
        }
    }
    let combined = damage_rect_union(all[best_a], all[best_b]);
    all[best_a] = combined;
    n -= 1;
    all[best_b] = all[n];
    *count = 0;
    for i in 0..n {
        damage_push_rect(rects, count, all[i]);
    }
}

unsafe fn damage_diff(
    c: *const wc_t,
    prev: *const WcSceneItem,
    prev_count: u32,
    cur: *const WcSceneItem,
    cur_count: u32,
    rects: &mut [WcRect; WC_DAMAGE_RECTS],
    rect_count: &mut usize,
) -> bool {
    *rect_count = 0;
    let mut q = 0u32;
    for p in 0..prev_count {
        let mut m = cur_count;
        let prev_p = &*prev.add(p as usize);
        if !prev_p.dynamic {
            for j in q..cur_count {
                if damage_item_equal(prev_p, &*cur.add(j as usize)) {
                    m = j;
                    break;
                }
            }
        }
        if m < cur_count {
            for j in q..m {
                damage_push_rect(rects, rect_count, (*cur.add(j as usize)).bounds);
            }
            q = m + 1;
        } else {
            damage_push_rect(rects, rect_count, prev_p.bounds);
        }
    }
    while q < cur_count {
        damage_push_rect(rects, rect_count, (*cur.add(q as usize)).bounds);
        q += 1;
    }
    let mut area = 0u64;
    for i in 0..*rect_count {
        area += damage_rect_area(rects[i]);
    }
    let stage = u64::from((*c).width) * u64::from((*c).height);
    area * 4 <= stage * 3
}

// ---------------------------------------------------------------------------
// Software transitions (runtime/compositor/compositor_transitions.h)
// ---------------------------------------------------------------------------

#[inline]
const fn transition_extent(total: u32, step: u32, steps: u32) -> u32 {
    ((total as u64) * (step as u64) / (steps as u64)) as u32
}

#[inline]
const fn transition_bits(mut n: u32) -> u32 {
    let mut bits = 1u32;
    loop {
        n >>= 1;
        if n == 0 {
            break;
        }
        bits += 1;
    }
    bits
}

fn transition_polynomial(bits: u32) -> u32 {
    const EXPONENTS: [[u8; 4]; 25] = [
        [0, 0, 0, 0],
        [1, 0, 0, 0],
        [2, 1, 0, 0],
        [3, 2, 0, 0],
        [4, 3, 0, 0],
        [5, 3, 0, 0],
        [6, 5, 0, 0],
        [7, 6, 0, 0],
        [8, 6, 5, 4],
        [9, 5, 0, 0],
        [10, 7, 0, 0],
        [11, 9, 0, 0],
        [12, 6, 4, 1],
        [13, 4, 3, 1],
        [14, 5, 3, 1],
        [15, 14, 0, 0],
        [16, 15, 13, 4],
        [17, 14, 0, 0],
        [18, 11, 0, 0],
        [19, 6, 2, 1],
        [20, 17, 0, 0],
        [21, 19, 0, 0],
        [22, 21, 0, 0],
        [23, 18, 0, 0],
        [24, 23, 22, 17],
    ];
    let mut polynomial = 0u32;
    let row = EXPONENTS[bits as usize];
    for &exp in &row {
        if exp == 0 {
            break;
        }
        polynomial |= 1u32 << (exp - 1);
    }
    polynomial
}

#[inline]
const fn transition_random(ty: u32) -> bool {
    (ty >= 23 && ty <= 28 && ty != 26) || ty >= 50
}

unsafe fn transition_grid(c: *mut wc_t, d: *const dg_runtime_t) {
    let width = ((*c).transition_r - (*c).transition_l) as u32;
    let height = ((*c).transition_b - (*c).transition_t) as u32;
    let chunk = (*d).transition_chunk;
    (*c).transition_cell_w = 1;
    (*c).transition_cell_h = 1;
    (*c).transition_bit_group = 8;
    if (*d).transition_type == 24 || (*d).transition_type == 25 {
        (*c).transition_cell_w = chunk;
        (*c).transition_cell_h = chunk;
        if (*d).transition_type == 24 {
            if width > height {
                (*c).transition_cell_w = width * chunk / height;
            } else {
                (*c).transition_cell_h = height * chunk / width;
            }
        }
    } else if (*d).transition_type == 27 {
        (*c).transition_cell_w = width;
        (*c).transition_cell_h = chunk;
    } else if (*d).transition_type == 28 {
        (*c).transition_cell_w = chunk;
        (*c).transition_cell_h = height;
    } else if (*d).transition_type == 50 || (*d).transition_type == 52 {
        if chunk >= 8 {
            (*c).transition_cell_w = if chunk >= 32 {
                4
            } else if chunk >= 16 {
                2
            } else {
                1
            };
        } else {
            (*c).transition_bit_group = if chunk >= 4 {
                4
            } else if chunk >= 2 {
                2
            } else {
                1
            };
        }
    }
    (*c).transition_grid_w = (width + (*c).transition_cell_w - 1) / (*c).transition_cell_w;
    (*c).transition_grid_h = (height + (*c).transition_cell_h - 1) / (*c).transition_cell_h;
    (*c).transition_grid_w *= 8 / (*c).transition_bit_group;
    let bits = transition_bits((*c).transition_grid_w) + transition_bits((*c).transition_grid_h);
    (*c).transition_polynomial = transition_polynomial(bits);
    (*c).transition_random_state = (*c).transition_polynomial;
    (*c).transition_random_done = 0;
    (*c).transition_random_total = (1u32 << bits) - 1;
}

unsafe fn transition_dissolve(c: *mut wc_t, step: u32, steps: u32) {
    let limit =
        ((u64::from((*c).transition_random_total) * u64::from(step) + u64::from(steps) - 1)
            / u64::from(steps)) as u32;
    let ybits = transition_bits((*c).transition_grid_h);
    let ymask = (1u32 << ybits) - 1;
    while (*c).transition_random_done < limit {
        let state = (*c).transition_random_state;
        let gx = (state - 1) >> ybits;
        let gy = (state - 1) & ymask;
        if gx < (*c).transition_grid_w && gy < (*c).transition_grid_h {
            let groups = 8 / (*c).transition_bit_group;
            let bit = (gx % groups) * (*c).transition_bit_group;
            let mask = ((1u32 << (*c).transition_bit_group) - 1) << bit;
            let color_mask = mask | (mask << 8) | (mask << 16);
            let l = (*c).transition_l + ((gx / groups) * (*c).transition_cell_w) as i32;
            let t = (*c).transition_t + (gy * (*c).transition_cell_h) as i32;
            let r = (l + (*c).transition_cell_w as i32).min((*c).transition_r);
            let b = (t + (*c).transition_cell_h as i32).min((*c).transition_b);
            for y in t..b {
                for x in l..r {
                    let at = (y as usize) * ((*c).width as usize) + (x as usize);
                    let prev_p = (*c).transition_previous.add(at);
                    let next_v = *(*c).transition_next.add(at);
                    *prev_p = (*prev_p & !color_mask) | (next_v & color_mask);
                }
            }
        }
        (*c).transition_random_state = (state >> 1)
            ^ if (state & 1) != 0 {
                (*c).transition_polynomial
            } else {
                0
            };
        (*c).transition_random_done += 1;
    }
}

unsafe fn transition_compose(c: *mut wc_t, d: *const dg_runtime_t) {
    let stage_bytes = wc_stage_bytes(c);
    let age = (*d).ticks.wrapping_sub((*d).transition_start);
    let duration = (*d).transition_duration;
    if duration == 0 || age >= duration {
        ptr::copy_nonoverlapping(
            (*c).transition_next as *const u8,
            target(c) as *mut u8,
            stage_bytes,
        );
        return;
    }
    let ty = (*d).transition_type;
    let l = (*c).transition_l;
    let t = (*c).transition_t;
    let r = (*c).transition_r;
    let b = (*c).transition_b;
    let w = (r - l) as u32;
    let h = (b - t) as u32;
    if w == 0 || h == 0 {
        ptr::copy_nonoverlapping(
            (*c).transition_next as *const u8,
            target(c) as *mut u8,
            stage_bytes,
        );
        return;
    }
    let mut steps = duration;
    if ty < 23 || (ty >= 29 && ty <= 49) {
        let chunk = (*d).transition_chunk;
        let mut axis = if matches!(ty, 3 | 4 | 7 | 8 | 13 | 14) {
            h
        } else {
            w
        };
        if ty == 9 || ty == 10 {
            axis = w.min(h);
        }
        let mut count = axis / chunk;
        if ty == 37 || ty == 49 {
            let stripe = (if ty == 37 { h } else { w } + 11) / 12;
            count = (stripe + chunk - 1) / chunk;
        } else if ty == 38 {
            let side = (w.max(h) + 15) / 16;
            count = 2 * ((side + chunk - 1) / chunk) + 2;
        } else if ty >= 39 && ty <= 46 {
            let inner_axis = if matches!(ty, 39 | 40 | 45 | 46) {
                h
            } else {
                w
            };
            count = 2 * ((inner_axis + chunk - 1) / chunk);
        }
        if count == 0 {
            count = 1;
        }
        if count < steps {
            steps = count;
        }
    }
    let step = transition_extent(steps, age, duration);
    if transition_random(ty) {
        transition_dissolve(c, step, steps);
        ptr::copy_nonoverlapping(
            (*c).transition_previous as *const u8,
            target(c) as *mut u8,
            stage_bytes,
        );
        return;
    }
    ptr::copy_nonoverlapping(
        (*c).transition_next as *const u8,
        target(c) as *mut u8,
        stage_bytes,
    );
    let dx = transition_extent(w, step, steps);
    let dy = transition_extent(h, step, steps);
    if (1..=10).contains(&ty) {
        let mut rx0 = l;
        let mut ry0 = t;
        let mut rx1 = r;
        let mut ry1 = b;
        let mut invert = false;
        if ty == 1 {
            rx1 = l + dx as i32;
        } else if ty == 2 {
            rx0 = r - dx as i32;
        } else if ty == 3 {
            ry1 = t + dy as i32;
        } else if ty == 4 {
            ry0 = b - dy as i32;
        } else if ty == 5 || ty == 6 {
            invert = ty == 6;
            let bw = if invert { w - dx } else { dx };
            rx0 = l + ((w - bw) / 2) as i32;
            rx1 = l + ((w + bw) / 2) as i32;
        } else if ty == 7 || ty == 8 {
            invert = ty == 8;
            let bh = if invert { h - dy } else { dy };
            ry0 = t + ((h - bh) / 2) as i32;
            ry1 = t + ((h + bh) / 2) as i32;
        } else {
            invert = ty == 10;
            let bw = if invert { w - dx } else { dx };
            let bh = if invert { h - dy } else { dy };
            rx0 = l + ((w - bw) / 2) as i32;
            rx1 = l + ((w + bw) / 2) as i32;
            ry0 = t + ((h - bh) / 2) as i32;
            ry1 = t + ((h + bh) / 2) as i32;
        }
        let tgt = target(c);
        let cw = (*c).width as usize;
        if !invert {
            for y in t..b {
                let dst = tgt.add((y as usize) * cw);
                let prev = (*c).transition_previous.add((y as usize) * cw);
                if y < ry0 || y >= ry1 {
                    ptr::copy_nonoverlapping(prev.add(l as usize), dst.add(l as usize), w as usize);
                } else {
                    if rx0 > l {
                        ptr::copy_nonoverlapping(
                            prev.add(l as usize),
                            dst.add(l as usize),
                            (rx0 - l) as usize,
                        );
                    }
                    if r > rx1 {
                        ptr::copy_nonoverlapping(
                            prev.add(rx1 as usize),
                            dst.add(rx1 as usize),
                            (r - rx1) as usize,
                        );
                    }
                }
            }
        } else if rx1 > rx0 {
            for y in ry0..ry1 {
                ptr::copy_nonoverlapping(
                    (*c).transition_previous.add((y as usize) * cw + rx0 as usize),
                    tgt.add((y as usize) * cw + rx0 as usize),
                    (rx1 - rx0) as usize,
                );
            }
        }
        return;
    }
    let mut old_dx = 0i32;
    let mut old_dy = 0i32;
    let mut new_dx = 0i32;
    let mut new_dy = 0i32;
    let slide_old = (11..=22).contains(&ty);
    let slide_new = (11..=14).contains(&ty) || (29..=36).contains(&ty);
    if slide_old {
        if matches!(ty, 11 | 20 | 21 | 22) {
            old_dx = -(dx as i32);
        }
        if matches!(ty, 12 | 16 | 17 | 18) {
            old_dx = dx as i32;
        }
        if matches!(ty, 13 | 18 | 19 | 20) {
            old_dy = dy as i32;
        }
        if matches!(ty, 14 | 15 | 16 | 22) {
            old_dy = -(dy as i32);
        }
    }
    if slide_new {
        if matches!(ty, 11 | 30 | 32 | 35) {
            new_dx = (w - dx) as i32;
        }
        if matches!(ty, 12 | 31 | 33 | 36) {
            new_dx = -((w - dx) as i32);
        }
        if matches!(ty, 13 | 29 | 30 | 31) {
            new_dy = -((h - dy) as i32);
        }
        if matches!(ty, 14 | 34 | 35 | 36) {
            new_dy = (h - dy) as i32;
        }
    }
    let tgt = target(c);
    let cw = (*c).width as usize;
    for y in t..b {
        for x in l..r {
            let xx = (x - l) as u32;
            let yy = (y - t) as u32;
            let mut reveal = false;
            if ty == 1 {
                reveal = xx < dx;
            } else if ty == 2 {
                reveal = xx >= w - dx;
            } else if ty == 3 {
                reveal = yy < dy;
            } else if ty == 4 {
                reveal = yy >= h - dy;
            } else if (5..=10).contains(&ty) {
                let bw = if (ty & 1) != 0 { dx } else { w - dx };
                let bh = if (ty & 1) != 0 { dy } else { h - dy };
                let center_x = xx >= (w - bw) / 2 && xx < (w + bw) / 2;
                let center_y = yy >= (h - bh) / 2 && yy < (h + bh) / 2;
                reveal = if ty == 5 || ty == 6 {
                    center_x
                } else if ty == 7 || ty == 8 {
                    center_y
                } else {
                    center_x && center_y
                };
                if (ty & 1) == 0 {
                    reveal = !reveal;
                }
            } else if ty == 26 {
                let mut rank = 0u32;
                for bit in 0..3u32 {
                    let a = (xx >> bit) & 1;
                    let bb = (yy >> bit) & 1;
                    rank = rank * 4 + 2 * (a ^ bb) + bb;
                }
                reveal = rank < transition_extent(64, step, steps);
            } else if ty == 37 || ty == 49 {
                let position = if ty == 37 { yy } else { xx };
                let total = if ty == 37 { h } else { w };
                let stripe = (total + 11) / 12;
                reveal = position % stripe < transition_extent(stripe, step, steps);
            } else if ty == 38 {
                let side = (w.max(h) + 15) / 16;
                let parity = (xx / side + yy / side) & 1;
                let progress = transition_extent(side * 2, step, steps);
                reveal = progress > parity * side && (yy % side) < progress - parity * side;
            } else if (39..=46).contains(&ty) {
                let vertical = matches!(ty, 39 | 40 | 45 | 46);
                let axis = if vertical { h } else { w };
                let across = if vertical { w } else { h };
                let stripe = (across + 15) / 16;
                let index = (if vertical { xx } else { yy }) / stripe;
                let reverse_order = matches!(ty, 39 | 42 | 44 | 45);
                let offset = (if reverse_order { 15 - index } else { index }) * ((axis + 15) / 16);
                let progress = transition_extent(axis * 2, step, steps);
                let mut position = if vertical { yy } else { xx };
                if matches!(ty, 39 | 40 | 43 | 44) {
                    position = axis - 1 - position;
                }
                reveal = progress > offset && position < progress - offset;
            }
            let at = (y as usize) * cw + (x as usize);
            let mut value = *(*c).transition_previous.add(at);
            if slide_old {
                let sx = x - old_dx;
                let sy = y - old_dy;
                if sx >= l && sx < r && sy >= t && sy < b {
                    value = *(*c).transition_previous.add((sy as usize) * cw + (sx as usize));
                } else {
                    value = *(*c).transition_next.add(at);
                }
            }
            if slide_new {
                let sx = x - new_dx;
                let sy = y - new_dy;
                if sx >= l && sx < r && sy >= t && sy < b {
                    value = *(*c).transition_next.add((sy as usize) * cw + (sx as usize));
                }
            } else if !slide_old && reveal {
                value = *(*c).transition_next.add(at);
            }
            *tgt.add(at) = value;
        }
    }
}

// ---------------------------------------------------------------------------
// Parallel row execution (replaces `#pragma omp parallel for`)
// ---------------------------------------------------------------------------

#[derive(Copy, Clone)]
struct SyncConstPtr<T>(*const T);
unsafe impl<T> Sync for SyncConstPtr<T> {}
unsafe impl<T> Send for SyncConstPtr<T> {}
impl<T> SyncConstPtr<T> {
    #[inline(always)]
    fn get(&self) -> *const T {
        self.0
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn omp_threads() -> usize {
    static THREADS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *THREADS.get_or_init(|| {
        std::env::var("OMP_NUM_THREADS")
            .ok()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or_else(|| {
                #[cfg(target_os = "android")]
                {
                    std::thread::available_parallelism()
                        .map(|n| n.get())
                        .unwrap_or(1)
                        .min(4)
                }
                #[cfg(not(target_os = "android"))]
                {
                    1
                }
            })
            .clamp(1, 64)
    })
}

#[cfg(not(target_arch = "wasm32"))]
mod row_pool {
    use std::sync::{Condvar, Mutex, OnceLock};

    struct Job {
        generation: u64,
        worker_count: usize,
        remaining: usize,
        run: Option<unsafe fn(usize, *const ())>,
        ctx: usize,
    }

    struct Pool {
        dispatch_lock: Mutex<()>,
        state: Mutex<Job>,
        cv_work: Condvar,
        cv_done: Condvar,
    }

    static POOL: OnceLock<Pool> = OnceLock::new();
    static WORKERS_SPAWNED: OnceLock<()> = OnceLock::new();

    fn pool() -> &'static Pool {
        POOL.get_or_init(|| Pool {
            dispatch_lock: Mutex::new(()),
            state: Mutex::new(Job {
                generation: 0,
                worker_count: 0,
                remaining: 0,
                run: None,
                ctx: 0,
            }),
            cv_work: Condvar::new(),
            cv_done: Condvar::new(),
        })
    }

    pub(super) fn dispatch<F>(nthreads: usize, max_threads: usize, f: F)
    where
        F: Fn(usize) + Sync,
    {
        let p = pool();
        WORKERS_SPAWNED.get_or_init(|| {
            let bg = max_threads.saturating_sub(1);
            for wid in 1..=bg {
                let _ = std::thread::Builder::new()
                    .name(format!("d64-comp-{wid}"))
                    .spawn(move || {
                        let mut seen = 0u64;
                        loop {
                            let (run_fn, ctx) = {
                                let mut st = p.state.lock().unwrap();
                                while st.generation == seen {
                                    st = p.cv_work.wait(st).unwrap();
                                }
                                seen = st.generation;
                                if wid <= st.worker_count {
                                    (st.run, st.ctx)
                                } else {
                                    (None, 0)
                                }
                            };
                            if let Some(run_fn) = run_fn {
                                unsafe { run_fn(wid, ctx as *const ()) };
                                let mut st = p.state.lock().unwrap();
                                st.remaining -= 1;
                                if st.remaining == 0 {
                                    p.cv_done.notify_one();
                                }
                            }
                        }
                    });
            }
        });

        unsafe fn trampoline<F: Fn(usize) + Sync>(tid: usize, ctx: *const ()) {
            unsafe {
                let f = &*(ctx as *const F);
                f(tid);
            }
        }

        let _guard = p.dispatch_lock.lock().unwrap();
        let bg_needed = nthreads - 1;
        {
            let mut st = p.state.lock().unwrap();
            st.run = Some(trampoline::<F>);
            st.ctx = (&raw const f) as usize;
            st.worker_count = bg_needed;
            st.remaining = bg_needed;
            st.generation = st.generation.wrapping_add(1);
            p.cv_work.notify_all();
        }
        f(0);
        let mut st = p.state.lock().unwrap();
        while st.remaining != 0 {
            st = p.cv_done.wait(st).unwrap();
        }
        st.run = None;
    }
}

/// Precomputed inverse bilinear/affine quad UV evaluator.
#[derive(Copy, Clone)]
struct QuadUv {
    q0: f32,
    q1: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
    ex: f32,
    ey: f32,
    inv_det: f32,
    affine: bool,
    valid: bool,
}

impl QuadUv {
    #[inline]
    fn new(q: &[f32; 8]) -> Self {
        let bx = q[2] - q[0];
        let by = q[3] - q[1];
        let cx = q[6] - q[0];
        let cy = q[7] - q[1];
        let ex = q[0] - q[2] + q[4] - q[6];
        let ey = q[1] - q[3] + q[5] - q[7];
        let det = bx * cy - by * cx;
        let valid = det.abs() >= 0.0001f32;
        Self {
            q0: q[0],
            q1: q[1],
            bx,
            by,
            cx,
            cy,
            ex,
            ey,
            inv_det: if valid { 1.0 / det } else { 0.0 },
            affine: ex == 0.0 && ey == 0.0,
            valid,
        }
    }

    #[inline(always)]
    fn eval(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        if !self.valid {
            return None;
        }
        let dx = x - self.q0;
        let dy = y - self.q1;
        let mut u = (dx * self.cy - dy * self.cx) * self.inv_det;
        let mut v = (self.bx * dy - self.by * dx) * self.inv_det;
        if !self.affine {
            for _ in 0..6 {
                let px = self.q0 + self.bx * u + self.cx * v + self.ex * u * v - x;
                let py = self.q1 + self.by * u + self.cy * v + self.ey * u * v - y;
                let ux = self.bx + self.ex * v;
                let uy = self.by + self.ey * v;
                let vx = self.cx + self.ex * u;
                let vy = self.cy + self.ey * u;
                let det = ux * vy - uy * vx;
                if det.abs() < 0.0001f32 {
                    return None;
                }
                let inv = 1.0 / det;
                u -= (px * vy - py * vx) * inv;
                v -= (ux * py - uy * px) * inv;
            }
        }
        if u >= 0.0 && u < 1.0 && v >= 0.0 && v < 1.0 {
            Some((u, v))
        } else {
            None
        }
    }
}

/// Runs `f(y, row, &mut acc)` for each row `y in ct..cb` over disjoint
/// destination row slices, parallelizing across a persistent worker pool when
/// `OMP_NUM_THREADS > 1` (on non-wasm32) and `area >= WC_PARALLEL_PIXELS`.
#[allow(clippy::too_many_arguments)]
fn for_each_row_parallel<Acc, F, R>(
    target_pixels: &mut [u32],
    stride_w: usize,
    ct: i32,
    cb: i32,
    area: u64,
    init: Acc,
    f: F,
    reduce: R,
) -> Acc
where
    Acc: Copy + Send + Sync,
    F: Fn(i32, &mut [u32], &mut Acc) + Sync,
    R: Fn(Acc, Acc) -> Acc,
{
    if cb <= ct {
        return init;
    }
    let start_row = ct as usize;
    let end_row = cb as usize;
    let rows_slice = &mut target_pixels[start_row * stride_w..end_row * stride_w];

    #[cfg(not(target_arch = "wasm32"))]
    {
        let row_count = end_row - start_row;
        let threads = omp_threads();
        if threads > 1 && area >= WC_PARALLEL_PIXELS && row_count >= 16 {
            let nthreads = threads.min((row_count + 7) / 8);
            if nthreads > 1 {
                let rows_per_thread = (row_count + nthreads - 1) / nthreads;
                let actual_chunks = (row_count + rows_per_thread - 1) / rows_per_thread;
                let mut accs = [init; 64];
                let base_ptr = rows_slice.as_mut_ptr() as usize;
                let accs_ptr = accs.as_mut_ptr() as usize;
                let f_ref = &f;
                row_pool::dispatch(actual_chunks, threads, |tid| {
                    let row_start = tid * rows_per_thread;
                    let take_rows = rows_per_thread.min(row_count.saturating_sub(row_start));
                    if take_rows == 0 {
                        return;
                    }
                    let y0 = ct + row_start as i32;
                    let chunk = unsafe {
                        core::slice::from_raw_parts_mut(
                            (base_ptr as *mut u32).add(row_start * stride_w),
                            take_rows * stride_w,
                        )
                    };
                    let mut local = init;
                    for (i, row) in chunk.chunks_exact_mut(stride_w).enumerate() {
                        f_ref(y0 + i as i32, row, &mut local);
                    }
                    unsafe {
                        *(accs_ptr as *mut Acc).add(tid) = local;
                    }
                });
                let mut total = init;
                for &a in &accs[..actual_chunks] {
                    total = reduce(total, a);
                }
                return total;
            }
        }
    }
    let _ = (area, &reduce);
    let mut total = init;
    for (i, row) in rows_slice.chunks_exact_mut(stride_w).enumerate() {
        f(ct + i as i32, row, &mut total);
    }
    total
}

// ---------------------------------------------------------------------------
// Lifecycle, GPU sync, and dirty rectangles
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_init_stage(
    c: *mut wc_t,
    host: wc_host_t,
    image_budget: usize,
    width: c_uint,
    height: c_uint,
) {
    ptr::write_bytes(c, 0, 1);
    (*c).host = host;
    (*c).image_budget = image_budget;
    (*c).width = if width != 0 && width <= WC_MAX_WIDTH {
        width
    } else {
        640
    };
    (*c).height = if height != 0 && height <= WC_MAX_HEIGHT {
        height
    } else {
        480
    };
    (*c).clip_l = 0;
    (*c).clip_t = 0;
    (*c).clip_r = (*c).width as i32;
    (*c).clip_b = (*c).height as i32;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_release(c: *mut wc_t) {
    c_free((*c).transition_previous as *mut u8);
    c_free((*c).transition_next as *mut u8);
    (*c).transition_previous = ptr::null_mut();
    (*c).transition_next = ptr::null_mut();
    c_free((*c).damage_items as *mut u8);
    c_free((*c).damage_scratch as *mut u8);
    (*c).damage_items = ptr::null_mut();
    (*c).damage_scratch = ptr::null_mut();
    (*c).damage_item_count = 0;
    (*c).damage_item_cap = 0;
    (*c).damage_scratch_cap = 0;
    (*c).damage_valid = false;
    (*c).pixels_synced = false;
    (*c).cursor_rect_valid = false;
    (*c).dirty_rect_valid = false;
    (*c).gpu_scene_open = false;
    (*c).gpu_has_scene = false;
    (*c).cpu_scene_valid = false;
    (*c).gpu_cpu_dirty = false;
    (*c).gpu_cursor.active = false;
    (*c).gpu_cursor.key = 0;
    for i in 0..8 {
        c_free((*c).film_scratch[i] as *mut u8);
        (*c).film_scratch[i] = ptr::null_mut();
    }
    (*c).target = ptr::null_mut();
    (*c).film_depth = 0;
    while !(*c).planes.is_null() {
        wc_plane_evict(c, (*c).planes);
    }
    c_free((*c).stage_snapshot.pixels as *mut u8);
    ptr::write_bytes(&mut (*c).stage_snapshot, 0, 1);
    (*c).snapshot_member = 0;
    for i in 0..WC_IMAGE_SLOTS as usize {
        if !(*c).images[i].pixels.is_null() {
            wc_evict_image(c, &mut (*c).images[i]);
        }
    }
    ptr::write_bytes((*c).image_hash.as_mut_ptr(), 0, (*c).image_hash.len());
    for i in 0..WC_TEXT_SLOTS as usize {
        if (*c).texts[i].gpu_id != 0
            && let Some(evict_tex) = (*c).gpu.evict_texture
        {
            evict_tex((*c).gpu.ctx, (*c).texts[i].gpu_id);
        }
        c_free((*c).texts[i].coverage);
        c_free((*c).texts[i].runs);
        c_free((*c).texts[i].rgba as *mut u8);
        c_free((*c).texts[i].gpu_rgba as *mut u8);
    }
    ptr::write_bytes((*c).texts.as_mut_ptr(), 0, (*c).texts.len());
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_set_gpu(c: *mut wc_t, gpu: wc_gpu_t) {
    (*c).gpu = gpu;
    (*c).gpu_scene_open = false;
    (*c).gpu_has_scene = false;
    (*c).gpu_cpu_dirty = false;
    (*c).gpu_cursor.active = false;
    (*c).gpu_cursor.key = 0;
    (*c).drawn = false;
    (*c).damage_valid = false;
    (*c).pixels_synced = false;
    (*c).cursor_rect_valid = false;
    (*c).dirty_rect_valid = false;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_gpu_rendered(c: *const wc_t) -> bool {
    (*c).gpu_has_scene
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_dirty_rect(c: *const wc_t, rect: *mut c_int) -> bool {
    if !(*c).dirty_rect_valid {
        return false;
    }
    ptr::copy_nonoverlapping((*c).dirty_rect.as_ptr(), rect, 4);
    true
}

#[inline]
unsafe fn dirty_reset(c: *mut wc_t) {
    (*c).dirty_rect_valid = false;
}

#[inline]
unsafe fn dirty_add(c: *mut wc_t, mut l: i32, mut t: i32, mut r: i32, mut b: i32) {
    if l < 0 {
        l = 0;
    }
    if t < 0 {
        t = 0;
    }
    if r > (*c).width as i32 {
        r = (*c).width as i32;
    }
    if b > (*c).height as i32 {
        b = (*c).height as i32;
    }
    if r <= l || b <= t {
        return;
    }
    if !(*c).dirty_rect_valid {
        (*c).dirty_rect = [l, t, r, b];
        (*c).dirty_rect_valid = true;
    } else {
        if l < (*c).dirty_rect[0] {
            (*c).dirty_rect[0] = l;
        }
        if t < (*c).dirty_rect[1] {
            (*c).dirty_rect[1] = t;
        }
        if r > (*c).dirty_rect[2] {
            (*c).dirty_rect[2] = r;
        }
        if b > (*c).dirty_rect[3] {
            (*c).dirty_rect[3] = b;
        }
    }
}

#[inline]
unsafe fn dirty_full(c: *mut wc_t) {
    (*c).dirty_rect = [0, 0, (*c).width as i32, (*c).height as i32];
    (*c).dirty_rect_valid = true;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_gpu_flush_cpu(c: *mut wc_t) {
    if !(*c).gpu_scene_open || !(*c).gpu_cpu_dirty {
        return;
    }
    if let Some(upload) = (*c).gpu.upload_rect {
        upload(
            (*c).gpu.ctx,
            (*c).pixels.as_ptr(),
            (*c).width,
            (*c).gpu_cpu_rect[0],
            (*c).gpu_cpu_rect[1],
            (*c).gpu_cpu_rect[2],
            (*c).gpu_cpu_rect[3],
        );
    }
    (*c).gpu_cpu_dirty = false;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_gpu_prepare_cpu(
    c: *mut wc_t,
    mut l: c_int,
    mut t: c_int,
    mut r: c_int,
    mut b: c_int,
) {
    if !(*c).gpu_scene_open || !(*c).target.is_null() {
        return;
    }
    wc_clip_rect(c, &mut l, &mut t, &mut r, &mut b);
    if r <= l || b <= t {
        return;
    }
    if (*c).gpu_cpu_dirty {
        if l >= (*c).gpu_cpu_rect[0]
            && t >= (*c).gpu_cpu_rect[1]
            && r <= (*c).gpu_cpu_rect[2]
            && b <= (*c).gpu_cpu_rect[3]
        {
            return;
        }
        wc_gpu_flush_cpu(c);
    }
    if let Some(readback) = (*c).gpu.readback_rect {
        readback(
            (*c).gpu.ctx,
            (*c).pixels.as_mut_ptr(),
            (*c).width,
            l,
            t,
            r,
            b,
        );
    }
    (*c).gpu_cpu_rect = [l, t, r, b];
    (*c).gpu_cpu_dirty = true;
}

unsafe fn wc_gpu_materialize_scene(c: *mut wc_t) {
    if !(*c).gpu_has_scene || (*c).cpu_scene_valid {
        return;
    }
    if let Some(readback) = (*c).gpu.readback_rect
        && readback(
            (*c).gpu.ctx,
            (*c).scene.as_mut_ptr(),
            (*c).width,
            0,
            0,
            (*c).width as i32,
            (*c).height as i32,
        )
    {
        (*c).cpu_scene_valid = true;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_cache_enabled(c: *mut wc_t, enabled: bool) {
    (*c).cache_disabled = !enabled;
    (*c).damage_valid = false;
    (*c).pixels_synced = false;
    (*c).cursor_rect_valid = false;
    (*c).gpu_has_scene = false;
    while !(*c).planes.is_null() {
        wc_plane_evict(c, (*c).planes);
    }
    (*c).revision = u32::MAX;
}

// ---------------------------------------------------------------------------
// Drawing primitives
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe fn film_translated_bounds(
    c: *const wc_t,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    cl: &mut i32,
    ct: &mut i32,
    cr: &mut i32,
    cb: &mut i32,
) -> bool {
    if (*c).film_transform_count == 0 {
        return false;
    }
    let mut left = i64::from(l) - 1;
    let mut top = i64::from(t) - 1;
    let mut right = i64::from(r) + 1;
    let mut bottom = i64::from(b) + 1;
    for i in (0..(*c).film_transform_count as usize).rev() {
        let f = &(*c).film_transform[i];
        if !dg_film_transform_raster_aligned(f)
            || f.left.abs() > 65536.0
            || f.top.abs() > 65536.0
            || f.quad[0].abs() > 65536.0
            || f.quad[1].abs() > 65536.0
            || !(f.width > 0.0 && f.width <= 16384.0 && f.height > 0.0 && f.height <= 16384.0)
        {
            return false;
        }
        let x = (f.quad[0] as i64) - (f.left as i64);
        let y = (f.quad[1] as i64) - (f.top as i64);
        left += x;
        right += x;
        top += y;
        bottom += y;
        if left < f.quad[0] as i64 {
            left = f.quad[0] as i64;
        }
        if top < f.quad[1] as i64 {
            top = f.quad[1] as i64;
        }
        if right > f.quad[4] as i64 {
            right = f.quad[4] as i64;
        }
        if bottom > f.quad[5] as i64 {
            bottom = f.quad[5] as i64;
        }
    }
    let w = i64::from((*c).width);
    let h = i64::from((*c).height);
    *cl = left.clamp(0, w) as i32;
    *ct = top.clamp(0, h) as i32;
    *cr = right.clamp(0, w) as i32;
    *cb = bottom.clamp(0, h) as i32;
    true
}

unsafe fn fill(c: *mut wc_t, mut l: i32, mut t: i32, mut r: i32, mut b: i32, color: u32) {
    wc_clip_rect(c, &mut l, &mut t, &mut r, &mut b);
    if r <= l || b <= t {
        return;
    }
    if (*c).gpu_scene_open
        && (*c).target.is_null()
        && let Some(clear) = (*c).gpu.clear_rect
    {
        wc_gpu_flush_cpu(c);
        clear((*c).gpu.ctx, l, t, r, b, color);
        return;
    }
    let tgt = target(c);
    let cw = (*c).width as usize;
    for y in t..b {
        let row = tgt.add((y as usize) * cw);
        for x in l..r {
            *row.add(x as usize) = color;
        }
    }
}

#[inline]
const fn arithmetic_ink(ink: u32) -> bool {
    dg_ink_arithmetic(ink)
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn arithmetic(
    d85: bool,
    d: &mut u32,
    s: u32,
    ink: u32,
    coverage: u32,
    opacity: u32,
    fore: u32,
    back: u32,
) {
    *d = dg_rgba_ink_v(d85, *d, s, ink, coverage, opacity, fore, back);
}

#[inline]
const fn rect_pixels(l: i32, t: i32, r: i32, b: i32) -> u64 {
    if r > l && b > t {
        (r - l) as u64 * (b - t) as u64
    } else {
        0
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn bitmap_work(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    sprite: *const dg_sprite_t,
    pixels: u64,
    samples: u64,
    inverse: bool,
    translated: bool,
    bounds: u64,
) {
    (*c).work.bitmap_calls += 1;
    (*c).work.bitmap_pixels += pixels;
    (*c).frame_pixels += pixels;
    if inverse {
        (*c).work.inverse_pixels += pixels;
        (*c).frame_inverse_pixels += pixels;
        let waste = pixels.saturating_sub(samples);
        let previous = (*c)
            .work
            .worst_inverse_pixels
            .saturating_sub((*c).work.worst_inverse_samples);
        if waste > previous {
            (*c).work.worst_inverse_pixels = pixels;
            (*c).work.worst_inverse_samples = samples;
            (*c).work.worst_channel = (*c).work_channel;
            (*c).work.worst_member = (*sprite).value.member;
            (*c).work.worst_frame = (*d).frame;
            write_c_buf(
                &mut (*c).work.worst_movie,
                cstr_bytes((*(*(*d).movie).code).name),
            );
        }
        let bad = &mut (*c).work.wasteful_inverse;
        if pixels > samples * u64::from(WC_INVERSE_SCAN_RATIO)
            && waste > bad.pixels.wrapping_sub(bad.sampled_pixels)
        {
            *bad = wc_inverse_work_t {
                pixels,
                sampled_pixels: samples,
                channel: (*c).work_channel,
                member: (*sprite).value.member,
                frame: (*d).frame,
                movie: [0; 40],
            };
            write_c_buf(&mut bad.movie, cstr_bytes((*(*(*d).movie).code).name));
        }
    }
    if translated {
        (*c).work.translated_pixels += pixels;
        (*c).work.translated_bounds_pixels += bounds;
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_bitmap(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    s: *const dg_sprite_t,
    image: *const wc_image_t,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    ink: u32,
    opacity: u32,
    ox: i32,
    oy: i32,
) {
    let modern = dg_p_modern(&(*d).profile);
    let d10 = dg_p_d10(&(*d).profile);
    let d85 = dg_p_d85(&(*d).profile);
    let mut transformed = false;
    let mut q = [0.0f32; 8];
    if modern {
        transformed = (*s).value.rotation != 0
            || (*s).value.skew != 0
            || (*s).flip_h
            || (*s).flip_v
            || (*s).custom_quad;
        if transformed {
            dg_sprite_quad(d, s, q.as_mut_ptr());
            let mut k = 0usize;
            while k < 8 {
                q[k] += ox as f32;
                q[k + 1] += oy as f32;
                k += 2;
            }
        }
    }
    let mut cl = l.max(0);
    let mut ct = t.max(0);
    let mut cr = r.min((*c).width as i32);
    let mut cb = b.min((*c).height as i32);
    let mut translated = false;
    let mut inverse = transformed;
    let mut translated_bounds = 0u64;
    if d10 {
        inverse |= (*c).film_transform_count != 0 || !(*image).linked_member.is_null();
        film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
        let mut tl = 0;
        let mut tt = 0;
        let mut tr = 0;
        let mut tb = 0;
        translated = film_translated_bounds(c, l, t, r, b, &mut tl, &mut tt, &mut tr, &mut tb);
        if translated {
            translated_bounds = rect_pixels(tl, tt, tr, tb);
            if !(*c).film_clip_disabled {
                cl = tl;
                ct = tt;
                cr = tr;
                cb = tb;
            }
        }
    }
    wc_clip_rect(c, &mut cl, &mut ct, &mut cr, &mut cb);
    if cr <= cl || cb <= ct {
        return;
    }
    let w = if (*image).source_width != 0 {
        (*image).source_width
    } else {
        (*image).width
    };
    let h = if (*image).source_height != 0 {
        (*image).source_height
    } else {
        (*image).height
    };
    let stride = if (*image).stride != 0 {
        (*image).stride
    } else {
        (*image).width
    };
    let source_x = if (*image).source_width != 0 {
        (*image).source_x
    } else {
        0
    };
    let source_y = if (*image).source_height != 0 {
        (*image).source_y
    } else {
        0
    };
    let span_x = i64::from(r) - i64::from(l);
    let span_y = i64::from(b) - i64::from(t);
    let mut plain = if modern {
        !transformed && !arithmetic_ink(ink) && ink != 36
    } else {
        !transformed
    };
    let mut controlled = false;
    if d85 {
        let stage_pal = dg_stage_palette(d);
        let foreground = if ((*s).value.flags & 16) != 0 {
            (*s).value.fore_rgb
        } else {
            *stage_pal.add(usize::from((*s).value.fore))
        };
        let background = if ((*s).value.flags & 32) != 0 {
            (*s).value.back_rgb
        } else {
            *stage_pal.add(usize::from((*s).value.back))
        };
        controlled = opacity < 100 || foreground != 0 || background != 0xffffff;
        if controlled || ink == 9 {
            plain = false;
        }
    }
    if d10 {
        if (*c).film_transform_count != 0 {
            plain = false;
        }
        if !(*image).linked_member.is_null() && ((*(*image).linked_member).linked_flags & 2) == 0 {
            plain = false;
        }
    }
    if (*c).gpu_scene_open
        && (*c).target.is_null()
        && let Some(gpu_draw_bitmap) = (*c).gpu.draw_bitmap
    {
        let gpu_ink_ok = !modern
            || opacity < 100
            || matches!(ink, 0 | 8 | 9 | 32 | 36 | 40 | 41);
        let quad_ok = !transformed
            || (((q[0] + q[4]) - (q[2] + q[6])).abs() < 0.05
                && ((q[1] + q[5]) - (q[3] + q[7])).abs() < 0.05);
        let mut fdx = 0;
        let mut fdy = 0;
        let mut gcl = cl;
        let mut gct = ct;
        let mut gcr = cr;
        let mut gcb = cb;
        let mut film_ok = true;
        if (*c).film_transform_count != 0 {
            let (ql, qt, qr, qb) = if transformed {
                let mut fl = q[0];
                let mut ft = q[1];
                let mut fr = q[0];
                let mut fb = q[1];
                let mut k = 2usize;
                while k < 8 {
                    if q[k] < fl {
                        fl = q[k];
                    }
                    if q[k] > fr {
                        fr = q[k];
                    }
                    if q[k + 1] < ft {
                        ft = q[k + 1];
                    }
                    if q[k + 1] > fb {
                        fb = q[k + 1];
                    }
                    k += 2;
                }
                (
                    fl.floor() as i32,
                    ft.floor() as i32,
                    fr.ceil() as i32,
                    fb.ceil() as i32,
                )
            } else {
                (l, t, r, b)
            };
            film_ok = wc_film_separable_rect(
                c, ql, qt, qr, qb, &mut fdx, &mut fdy, &mut gcl, &mut gct, &mut gcr, &mut gcb,
            );
            if film_ok && (gcr <= gcl || gcb <= gct) {
                bitmap_work(c, d, s, 0, 0, inverse, translated, translated_bounds);
                return;
            }
        }
        if gpu_ink_ok
            && quad_ok
            && film_ok
            && (*image).coverage.is_null()
            && (!d10 || (*image).linked_member.is_null())
        {
            let stage_pal = if modern {
                dg_stage_palette(d)
            } else {
                ptr::null()
            };
            let fore_px = if modern {
                opaque_rgb(if ((*s).value.flags & 16) != 0 {
                    (*s).value.fore_rgb
                } else {
                    *stage_pal.add(usize::from((*s).value.fore))
                })
            } else {
                0
            };
            let back_px = if modern {
                opaque_rgb(if ((*s).value.flags & 32) != 0 {
                    (*s).value.back_rgb
                } else {
                    *stage_pal.add(usize::from((*s).value.back))
                })
            } else {
                0xffffffff
            };
            let is_ink36 = modern && ink == 36 && !(*image).rich_text;
            let mut ink36_key = 0u32;
            let mut ink36_fore = 0u32;
            if is_ink36 {
                let mut key = if ((*s).value.flags & 32) != 0 {
                    (*s).value.back_rgb
                } else {
                    *stage_pal.add(usize::from((*s).value.back))
                };
                if (*image).rgb555 {
                    key = (five((key >> 19) & 31) << 16)
                        | (five((key >> 11) & 31) << 8)
                        | five((key >> 3) & 31);
                }
                ink36_key = opaque_rgb(key) & 0xffffff;
                if (*image).depth == 1 {
                    ink36_fore = fore_px & 0xffffff;
                }
            }
            let mut cmd = wc_gpu_bitmap_t {
                tex_id: (*image).gpu_id,
                pixels: (*image).pixels,
                width: (*image).width,
                height: (*image).height,
                stride,
                source_width: w,
                source_height: h,
                source_x,
                source_y,
                dst_l: l + fdx,
                dst_t: t + fdy,
                dst_r: r + fdx,
                dst_b: b + fdy,
                clip_l: gcl,
                clip_t: gct,
                clip_r: gcr,
                clip_b: gcb,
                ink: if modern { ink } else { 0 },
                opacity,
                fore_rgb: fore_px & 0xffffff,
                back_rgb: back_px & 0xffffff,
                ink36_key_rgb: ink36_key,
                ink36_fore_rgb: ink36_fore,
                depth: (*image).depth,
                d85,
                force_opaque: (*image).force_opaque,
                is_ink36,
                colorize: d85
                    && ((fore_px & 0xffffff) != 0 || (back_px & 0xffffff) != 0xffffff),
                flip_h: modern && (*s).custom_quad && (*s).flip_h,
                flip_v: modern && (*s).custom_quad && (*s).flip_v,
                has_quad: transformed,
                quad: [0.0; 8],
            };
            if transformed {
                let mut k = 0usize;
                while k < 8 {
                    cmd.quad[k] = q[k] + fdx as f32;
                    cmd.quad[k + 1] = q[k + 1] + fdy as f32;
                    k += 2;
                }
            }
            wc_gpu_flush_cpu(c);
            if gpu_draw_bitmap((*c).gpu.ctx, &cmd) {
                let area = rect_pixels(gcl, gct, gcr, gcb);
                bitmap_work(c, d, s, area, area, inverse, translated, translated_bounds);
                return;
            }
        }
        wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
    }

    let cw = (*c).width as usize;
    let ch = (*c).height as usize;
    let img_pixels_ptr = SyncConstPtr((*image).pixels as *const u32);
    let img_cov_ptr = SyncConstPtr((*image).coverage);
    let cover_l = (*image).cover_l;
    let cover_t = (*image).cover_t;
    let cover_r = (*image).cover_r;
    let cover_b = (*image).cover_b;
    let img_w = (*image).width;
    let img_h = (*image).height;
    let img_depth = (*image).depth;
    let has_cov = !(*image).coverage.is_null();
    let force_op = (*image).force_opaque;

    if plain {
        let mut columns = [MaybeUninit::<u32>::uninit(); WC_MAX_WIDTH as usize];
        let mut first = cr;
        let mut last = cl;
        let unit_x = span_x == i64::from(w);
        let unit_y = span_y == i64::from(h);
        let mut unit_base_x = 0u32;
        if unit_x {
            let cov_l = l + source_x + cover_l as i32;
            let cov_r = l + source_x + cover_r as i32;
            first = cl.max(cov_l);
            last = cr.min(cov_r);
            if first < last {
                unit_base_x = (first - l - source_x) as u32;
                if has_cov {
                    for x in first..last {
                        columns[x as usize].write((x - l - source_x) as u32);
                    }
                }
            }
        } else {
            for x in cl..cr {
                let mut sx =
                    ((i64::from(x - l) * 2 + 1) * i64::from(w) / (span_x * 2)) as u32;
                if sx >= w {
                    sx = w - 1;
                }
                columns[x as usize].write(sx.wrapping_sub(source_x as u32));
                if i64::from(sx) >= i64::from(source_x) + i64::from(cover_l)
                    && i64::from(sx) < i64::from(source_x) + i64::from(cover_r)
                {
                    if x < first {
                        first = x;
                    }
                    last = x + 1;
                }
            }
        }
        let columns_ref = SyncConstPtr(columns.as_ptr() as *const u32);
        let mut alpha_lut = [0u8; 256];
        if opacity < 100 {
            for k in 0..256u32 {
                alpha_lut[k as usize] = (k * opacity / 100) as u8;
            }
        }
        let full_op = opacity >= 100;
        let flat_alpha = if opacity < 100 {
            255 * opacity / 100
        } else {
            255
        };
        let area = if first < last {
            (last - first) as u64 * (cb - ct).max(0) as u64
        } else {
            0
        };
        let tgt_slice = core::slice::from_raw_parts_mut(target(c), cw * ch);
        let scanned = for_each_row_parallel(
            tgt_slice,
            cw,
            ct,
            cb,
            area,
            0u64,
            |y, row, local_scanned| {
                if first >= last {
                    return;
                }
                let mut sy = if unit_y {
                    (y - t) as u32
                } else {
                    ((i64::from(y - t) * 2 + 1) * i64::from(h) / (span_y * 2)) as u32
                };
                if sy >= h {
                    sy = h - 1;
                }
                if i64::from(sy) < i64::from(source_y) + i64::from(cover_t)
                    || i64::from(sy) >= i64::from(source_y) + i64::from(cover_b)
                {
                    return;
                }
                sy = sy.wrapping_sub(source_y as u32);
                *local_scanned += (last - first) as u64;
                let source = unsafe { img_pixels_ptr.get().add((sy as usize) * (stride as usize)) };
                if !has_cov && unit_x {
                    let src_span = unsafe {
                        core::slice::from_raw_parts(
                            source.add(unit_base_x as usize),
                            (last - first) as usize,
                        )
                    };
                    let dst_span = &mut row[first as usize..last as usize];
                    if force_op {
                        if full_op {
                            for (dst, &src) in dst_span.iter_mut().zip(src_span.iter()) {
                                *dst = src | 0xff00_0000;
                            }
                        } else if flat_alpha != 0 {
                            simd::blend_opaque_span_const(dst_span, src_span, flat_alpha);
                        }
                    } else if full_op {
                        simd::blend_span_alpha(dst_span, src_span);
                    } else {
                        simd::blend_span_alpha_lut(dst_span, src_span, &alpha_lut);
                    }
                } else if !has_cov && force_op && full_op {
                    let cols = columns_ref.get();
                    for x in first..last {
                        let sx = unsafe { *cols.add(x as usize) } as usize;
                        row[x as usize] = unsafe { *source.add(sx) } | 0xff00_0000;
                    }
                } else if !has_cov && !force_op && full_op {
                    let cols = columns_ref.get();
                    for x in first..last {
                        let sx = unsafe { *cols.add(x as usize) } as usize;
                        let pixel = unsafe { *source.add(sx) };
                        let coverage = pixel >> 24;
                        if coverage == 0 {
                            continue;
                        }
                        if coverage == 255 {
                            row[x as usize] = pixel;
                        } else {
                            row[x as usize] =
                                dg_rgba_blend(row[x as usize], pixel & 0xffffff, coverage);
                        }
                    }
                } else {
                    let cols = columns_ref.get();
                    let cov_row = if has_cov {
                        unsafe { img_cov_ptr.get().add((sy as usize) * (stride as usize)) }
                    } else {
                        ptr::null()
                    };
                    for x in first..last {
                        let sx = unsafe { *cols.add(x as usize) } as usize;
                        let pixel = unsafe { *source.add(sx) };
                        let coverage = if !cov_row.is_null() {
                            u32::from(unsafe { *cov_row.add(sx) })
                        } else if force_op {
                            255
                        } else {
                            pixel >> 24
                        };
                        if coverage == 0 {
                            continue;
                        }
                        if coverage == 255 && full_op {
                            row[x as usize] = pixel | 0xff00_0000;
                        } else {
                            blend(
                                &mut row[x as usize],
                                pixel & 0xffffff,
                                if full_op {
                                    coverage
                                } else {
                                    u32::from(alpha_lut[coverage as usize])
                                },
                            );
                        }
                    }
                }
            },
            |a, b| a + b,
        );
        bitmap_work(c, d, s, scanned, scanned, inverse, translated, translated_bounds);
        return;
    }

    let mut columns = [MaybeUninit::<u32>::uninit(); WC_MAX_WIDTH as usize];
    let mut mapped = !transformed;
    if d10 && (!(*image).linked_member.is_null() || (*c).film_transform_count != 0) {
        mapped = false;
    }
    let mapped_unit_x = mapped && span_x == i64::from(w);
    let mapped_unit_y = mapped && span_y == i64::from(h);
    let mut unit_axes_x = false;
    let mut unit_base_x = 0u32;
    if mapped {
        if mapped_unit_x {
            let cov_l = l + source_x + cover_l as i32;
            let cov_r = l + source_x + cover_r as i32;
            let img_l = l + source_x;
            let img_r = l + source_x + img_w as i32;
            cl = cl.max(cov_l).max(img_l);
            cr = cr.min(cov_r).min(img_r);
            if cl < cr {
                unit_axes_x = true;
                unit_base_x = (cl - l - source_x) as u32;
                let need_cols = !(modern && d85 && ink == 9 && opacity > 0 && !has_cov && !force_op);
                if need_cols {
                    for x in cl..cr {
                        columns[x as usize].write((x - l - source_x) as u32);
                    }
                }
            }
        } else {
            let mut first = cr;
            let mut last = cl;
            for x in cl..cr {
                let mut sx = ((i64::from(x - l) * 2 + 1) * i64::from(w) / (span_x * 2)) as u32;
                if sx >= w {
                    sx = w - 1;
                }
                columns[x as usize].write(sx);
                if i64::from(sx) >= i64::from(source_x) + i64::from(cover_l)
                    && i64::from(sx) < i64::from(source_x) + i64::from(cover_r)
                {
                    if x < first {
                        first = x;
                    }
                    last = x + 1;
                }
            }
            cl = first;
            cr = last;
        }
    }
    let mut film_rows = [MaybeUninit::<u32>::uninit(); WC_MAX_HEIGHT as usize];
    let film_stack_count = (*c).film_transform_count;
    let mut film_stack_copy: [dg_film_transform_t; 16] = zeroed();
    if film_stack_count != 0 {
        ptr::copy_nonoverlapping(
            (*c).film_transform.as_ptr(),
            film_stack_copy.as_mut_ptr(),
            film_stack_count as usize,
        );
    }
    let film_axes = d10
        && film_stack_count != 0
        && !transformed
        && (*image).linked_member.is_null()
        && !(*c).film_clip_disabled
        && dg_film_transform_separable(&film_stack_copy[..film_stack_count as usize]);
    if film_axes {
        let stack = &film_stack_copy[..film_stack_count as usize];
        let mut first = cr;
        let mut last = cl;
        for x in cl..cr {
            let mut sample_x = 0.0f32;
            columns[x as usize].write(u32::MAX);
            if !dg_film_transform_x(stack, x as f32 + 0.5, &mut sample_x)
                || sample_x < l as f32
                || sample_x >= r as f32
            {
                continue;
            }
            let u = (sample_x - l as f32) / span_x as f32;
            columns[x as usize].write((u * w as f32) as u32);
            if x < first {
                first = x;
            }
            last = x + 1;
        }
        for y in ct..cb {
            let mut sample_y = 0.0f32;
            film_rows[y as usize].write(u32::MAX);
            if !dg_film_transform_y(stack, y as f32 + 0.5, &mut sample_y)
                || sample_y < t as f32
                || sample_y >= b as f32
            {
                continue;
            }
            let v = (sample_y - t as f32) / span_y as f32;
            film_rows[y as usize].write((v * h as f32) as u32);
        }
        cl = first;
        cr = last;
    }
    let axes = mapped || film_axes;
    if axes && !mapped_unit_x {
        for x in cl..cr {
            let mut sx = unsafe { columns[x as usize].assume_init() };
            if sx == u32::MAX {
                continue;
            }
            if sx >= w {
                sx = w - 1;
            }
            columns[x as usize].write(
                if i64::from(sx) < i64::from(source_x)
                    || i64::from(sx) >= i64::from(source_x) + i64::from(img_w)
                {
                    u32::MAX
                } else {
                    sx.wrapping_sub(source_x as u32)
                },
            );
        }
        if cl < cr && unsafe { columns[cl as usize].assume_init() } != u32::MAX {
            unit_axes_x = true;
            let base = unsafe { columns[cl as usize].assume_init() };
            unit_base_x = base;
            for x in (cl + 1)..cr {
                if unsafe { columns[x as usize].assume_init() } != base + (x - cl) as u32 {
                    unit_axes_x = false;
                    break;
                }
            }
        }
    }
    let columns_ref = SyncConstPtr(columns.as_ptr() as *const u32);
    let film_rows_ref = SyncConstPtr(film_rows.as_ptr() as *const u32);
    let quad_uv = if transformed {
        QuadUv::new(&q)
    } else {
        QuadUv::new(&[0.0; 8])
    };
    let stage_pal = if modern {
        dg_stage_palette(d)
    } else {
        ptr::null()
    };
    let fore = if modern {
        opaque_rgb(if ((*s).value.flags & 16) != 0 {
            (*s).value.fore_rgb
        } else {
            *stage_pal.add(usize::from((*s).value.fore))
        })
    } else {
        0
    };
    let back = if modern {
        opaque_rgb(if ((*s).value.flags & 32) != 0 {
            (*s).value.back_rgb
        } else {
            *stage_pal.add(usize::from((*s).value.back))
        })
    } else {
        0
    };
    let is_ink36 = modern && ink == 36 && !(*image).rich_text;
    let mut ink36_key_rgb = 0u32;
    let mut ink36_fore_pixel = 0u32;
    if is_ink36 {
        let mut key = if ((*s).value.flags & 32) != 0 {
            (*s).value.back_rgb
        } else {
            *stage_pal.add(usize::from((*s).value.back))
        };
        if (*image).rgb555 {
            key = (five((key >> 19) & 31) << 16)
                | (five((key >> 11) & 31) << 8)
                | five((key >> 3) & 31);
        }
        ink36_key_rgb = opaque_rgb(key) & 0xffffff;
        if img_depth == 1 {
            let fore_key = if ((*s).value.flags & 16) != 0 {
                (*s).value.fore_rgb
            } else {
                *stage_pal.add(usize::from((*s).value.fore))
            };
            ink36_fore_pixel = opaque_rgb(fore_key);
        }
    }
    let fast_mask9 = modern && d85 && ink == 9 && opacity > 0;
    let mask9_op_weight = if opacity < 100 {
        (opacity * 255 + 49) / 100
    } else {
        256
    };
    let mask9_identity_color = (fore & 0xffffff) == 0 && (back & 0xffffff) == 0xffffff;
    let use_arith = modern && (arithmetic_ink(ink) || (d85 && (controlled || ink == 9)));
    let mut alpha_lut = [0u8; 256];
    if !use_arith && !fast_mask9 && opacity < 100 {
        for k in 0..256u32 {
            alpha_lut[k as usize] = (k * opacity / 100) as u8;
        }
    }
    let linked_member_ptr = SyncConstPtr((*image).linked_member);
    let sprite_ptr = SyncConstPtr(s);
    let sprite_custom_quad = (*s).custom_quad;
    let sprite_flip_h = (*s).flip_h;
    let sprite_flip_v = (*s).flip_v;

    #[derive(Copy, Clone, Default)]
    struct GeneralWork {
        scanned: u64,
        sampled: u64,
        mask_fast: u64,
        mask_fallback: u64,
        per_pixel_film: u64,
    }

    let tgt_slice = core::slice::from_raw_parts_mut(target(c), cw * ch);
    let work = for_each_row_parallel(
        tgt_slice,
        cw,
        ct,
        cb,
        rect_pixels(cl, ct, cr, cb),
        GeneralWork::default(),
        |y, row, acc| {
            let mut row_source = 0u32;
            if mapped {
                row_source = if mapped_unit_y {
                    (y - t) as u32
                } else {
                    ((i64::from(y - t) * 2 + 1) * i64::from(h) / (span_y * 2)) as u32
                };
                if row_source >= h {
                    row_source = h - 1;
                }
                if i64::from(row_source) < i64::from(source_y) + i64::from(cover_t)
                    || i64::from(row_source) >= i64::from(source_y) + i64::from(cover_b)
                {
                    return;
                }
            }
            if film_axes {
                let fr = unsafe { *film_rows_ref.get().add(y as usize) };
                if fr == u32::MAX {
                    return;
                }
                row_source = fr;
            }
            if cr > cl {
                acc.scanned += (cr - cl) as u64;
            }
            if axes {
                if row_source >= h {
                    row_source = h - 1;
                }
                if i64::from(row_source) < i64::from(source_y)
                    || i64::from(row_source) >= i64::from(source_y) + i64::from(img_h)
                {
                    return;
                }
                row_source = row_source.wrapping_sub(source_y as u32);
            }
            // Specialized contiguous Mask9 fast path (SIMD).
            if axes && fast_mask9 && !has_cov && !force_op && unit_axes_x {
                let n = (cr - cl) as usize;
                let src_span = unsafe {
                    core::slice::from_raw_parts(
                        img_pixels_ptr
                            .get()
                            .add((row_source as usize) * (stride as usize) + unit_base_x as usize),
                        n,
                    )
                };
                let dst_span = &mut row[cl as usize..cr as usize];
                acc.sampled += n as u64;
                acc.mask_fast += simd::mask9_span_fast(
                    dst_span,
                    src_span,
                    mask9_op_weight,
                    mask9_identity_color,
                    fore,
                    back,
                    opacity,
                );
                return;
            }
            // Specialized scaled/gapped axes Mask9 path.
            if axes && fast_mask9 && !has_cov && !force_op {
                let cols = columns_ref.get();
                let src_row =
                    unsafe { img_pixels_ptr.get().add((row_source as usize) * (stride as usize)) };
                for x in cl..cr {
                    let sx = unsafe { *cols.add(x as usize) };
                    if sx == u32::MAX {
                        continue;
                    }
                    acc.sampled += 1;
                    let pixel = unsafe { *src_row.add(sx as usize) };
                    let coverage = pixel >> 24;
                    if coverage == 0 {
                        continue;
                    }
                    let dst = &mut row[x as usize];
                    if (*dst >> 24) == 255 {
                        *dst = dg_rgba_mask_ink_w(
                            *dst,
                            pixel,
                            coverage,
                            mask9_op_weight,
                            mask9_identity_color,
                            fore,
                            back,
                        );
                        acc.mask_fast += 1;
                    } else {
                        arithmetic(true, dst, pixel, 9, coverage, opacity, fore, back);
                    }
                }
                return;
            }
            // Specialized axes ink 36 without arithmetic/D8.5 color controls.
            if axes && is_ink36 && !use_arith && !has_cov && img_depth != 1 {
                let cols = columns_ref.get();
                let src_row =
                    unsafe { img_pixels_ptr.get().add((row_source as usize) * (stride as usize)) };
                let full_op = opacity >= 100;
                for x in cl..cr {
                    let sx = unsafe { *cols.add(x as usize) };
                    if sx == u32::MAX {
                        continue;
                    }
                    acc.sampled += 1;
                    let pixel = unsafe { *src_row.add(sx as usize) };
                    let coverage = if force_op { 255 } else { pixel >> 24 };
                    if coverage == 0 || (pixel & 0xffffff) == ink36_key_rgb {
                        continue;
                    }
                    if coverage == 255 && full_op {
                        row[x as usize] = pixel | 0xff00_0000;
                    } else {
                        row[x as usize] = dg_rgba_blend(
                            row[x as usize],
                            pixel & 0xffffff,
                            if full_op {
                                coverage
                            } else {
                                u32::from(alpha_lut[coverage as usize])
                            },
                        );
                    }
                }
                return;
            }
            let cols = columns_ref.get();
            for x in cl..cr {
                let (sx, sy);
                if axes {
                    let col = unsafe { *cols.add(x as usize) };
                    if col == u32::MAX {
                        continue;
                    }
                    sx = col;
                    sy = row_source;
                } else {
                    let mut ux = 0u32;
                    let mut uy = row_source;
                    let mut u = 0.0f32;
                    let mut v = 0.0f32;
                    let mut sample_x = x as f32 + 0.5;
                    let mut sample_y = y as f32 + 0.5;
                    if d10 && film_stack_count != 0 {
                        acc.per_pixel_film += 1;
                        let mut lx = 0.0f32;
                        let mut ly = 0.0f32;
                        if !unsafe {
                            dg_film_transform_point(
                                film_stack_copy.as_ptr(),
                                film_stack_count,
                                sample_x,
                                sample_y,
                                &mut lx,
                                &mut ly,
                            )
                        } {
                            continue;
                        }
                        sample_x = lx;
                        sample_y = ly;
                        if !transformed {
                            if sample_x < l as f32
                                || sample_y < t as f32
                                || sample_x >= r as f32
                                || sample_y >= b as f32
                            {
                                continue;
                            }
                            u = (sample_x - l as f32) / span_x as f32;
                            v = (sample_y - t as f32) / span_y as f32;
                            ux = (u * w as f32) as u32;
                            uy = (v * h as f32) as u32;
                        }
                    }
                    if transformed {
                        let Some((uu, vv)) = quad_uv.eval(sample_x, sample_y) else {
                            continue;
                        };
                        u = uu;
                        v = vv;
                        if modern && sprite_custom_quad {
                            if sprite_flip_h {
                                u = 1.0 - u;
                            }
                            if sprite_flip_v {
                                v = 1.0 - v;
                            }
                        }
                        ux = (u * w as f32) as u32;
                        uy = (v * h as f32) as u32;
                    }
                    if d10 && !linked_member_ptr.get().is_null() {
                        if !transformed {
                            u = (sample_x - l as f32) / span_x as f32;
                            v = (sample_y - t as f32) / span_y as f32;
                        }
                        if !dg_linked_uv(
                            unsafe { &*linked_member_ptr.get() },
                            unsafe { &*sprite_ptr.get() },
                            &mut u,
                            &mut v,
                        ) {
                            continue;
                        }
                        ux = (u * w as f32) as u32;
                        uy = (v * h as f32) as u32;
                    }
                    if ux >= w {
                        ux = w - 1;
                    }
                    if uy >= h {
                        uy = h - 1;
                    }
                    if i64::from(ux) < i64::from(source_x)
                        || i64::from(uy) < i64::from(source_y)
                        || i64::from(ux) >= i64::from(source_x) + i64::from(img_w)
                        || i64::from(uy) >= i64::from(source_y) + i64::from(img_h)
                    {
                        continue;
                    }
                    sx = ux.wrapping_sub(source_x as u32);
                    sy = uy.wrapping_sub(source_y as u32);
                }
                acc.sampled += 1;
                let idx = (sy as usize) * (stride as usize) + (sx as usize);
                let mut pixel = unsafe { *img_pixels_ptr.get().add(idx) };
                let coverage = if has_cov {
                    u32::from(unsafe { *img_cov_ptr.get().add(idx) })
                } else if force_op {
                    255
                } else {
                    pixel >> 24
                };
                if coverage == 0 {
                    continue;
                }
                if modern {
                    if is_ink36 {
                        if img_depth == 1 {
                            if (pixel & 0xffffff) != 0 {
                                continue;
                            }
                            pixel = ink36_fore_pixel;
                        } else if (pixel & 0xffffff) == ink36_key_rgb {
                            continue;
                        }
                    }
                    if fast_mask9 && (row[x as usize] >> 24) == 255 {
                        row[x as usize] = dg_rgba_mask_ink_w(
                            row[x as usize],
                            pixel,
                            coverage,
                            mask9_op_weight,
                            mask9_identity_color,
                            fore,
                            back,
                        );
                        acc.mask_fast += 1;
                        continue;
                    }
                    if use_arith {
                        if fast_mask9 && (row[x as usize] >> 24) == 255 {
                            acc.mask_fallback += 1;
                        }
                        arithmetic(d85, &mut row[x as usize], pixel, ink, coverage, opacity, fore, back);
                        continue;
                    }
                }
                blend(
                    &mut row[x as usize],
                    pixel & 0xffffff,
                    if opacity >= 100 {
                        coverage
                    } else {
                        u32::from(alpha_lut[coverage as usize])
                    },
                );
            }
        },
        |a, b| GeneralWork {
            scanned: a.scanned + b.scanned,
            sampled: a.sampled + b.sampled,
            mask_fast: a.mask_fast + b.mask_fast,
            mask_fallback: a.mask_fallback + b.mask_fallback,
            per_pixel_film: a.per_pixel_film + b.per_pixel_film,
        },
    );
    (*c).work.mask_ink_pixels += work.mask_fast;
    (*c).work.mask_ink_fallback_pixels += work.mask_fallback;
    (*c).work.per_pixel_film_pixels += work.per_pixel_film;
    bitmap_work(
        c,
        d,
        s,
        work.scanned,
        work.sampled,
        inverse,
        translated,
        translated_bounds,
    );
}

#[inline]
unsafe fn indexed_color(d: *const dg_runtime_t, index: u32) -> u32 {
    opaque_rgb(*dg_stage_palette(d).add((index & 255) as usize))
}

#[inline]
unsafe fn sprite_color(d: *const dg_runtime_t, s: *const dg_sprite_t, back: bool) -> u32 {
    let rgb = if back {
        (*s).value.back_rgb
    } else {
        (*s).value.fore_rgb
    };
    if ((*s).value.flags & if back { 32 } else { 16 }) == 0 {
        return indexed_color(d, u32::from(if back { (*s).value.back } else { (*s).value.fore }));
    }
    opaque_rgb(rgb)
}

// ---------------------------------------------------------------------------
// Flash text overlays and display-list callbacks
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe fn draw_flash_overlays(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    channel: u32,
    s: *const dg_sprite_t,
    m: *const dg_member_t,
    ox: i32,
    oy: i32,
    only: *const c_char,
    local: bool,
) {
    let values = (*d).values;
    let mut wrapped = [0 as c_char; 2048];
    if m.is_null() {
        return;
    }
    for f in 0..usize::from((*m).flash_field_count) {
        let field = (*m).flash_fields.add(f);
        if !only.is_null() && dg_flash_field_find(m, only) != field {
            continue;
        }
        let mut bag: lv_t = 0;
        for n in 0..(*d).flash_object_count as usize {
            if (*d).flash_objects[n].sprite == channel
                && (*d).flash_objects[n].member == (*m).id
                && dg_flash_field_find(m, (*d).flash_objects[n].name.as_ptr()) == field
            {
                bag = (*values).roots[DG_FLASH_ROOT as usize + n];
                break;
            }
        }
        let mut text = (*field).text;
        let mut fx = i32::from((*field).x);
        let mut fy = i32::from((*field).y);
        let mut fw = i32::from((*field).width);
        let mut fh = i32::from((*field).height);
        let mut size = u32::from((*(*field).style).size);
        let mut opacity = dg_sprite_opacity(d, s);
        let mut color = opaque_rgb((*(*field).style).color);
        if lv_type(bag) == LV_PROPLIST {
            if !lv_truth(values, lv_get(values, ptr::null_mut(), c"_visible".as_ptr(), bag)) {
                continue;
            }
            let value = lv_get(values, ptr::null_mut(), c"text".as_ptr(), bag);
            if lv_type(value) != LV_STRING {
                continue;
            }
            text = lv_cstr(values, value);
            let mut v = lv_get(values, ptr::null_mut(), c"_alpha".as_ptr(), bag);
            if lv_type(v) == LV_NUMBER {
                let alpha = lv_numeric(v);
                if !alpha.is_finite() {
                    lv_fail(values, c"invalid Flash text alpha".as_ptr());
                    return;
                }
                opacity = (f64::from(opacity) * alpha.clamp(0.0, 100.0) / 100.0) as u32;
            }
            v = lv_get(values, ptr::null_mut(), c"_x".as_ptr(), bag);
            if lv_type(v) == LV_NUMBER {
                fx = lv_numeric(v) as i32;
            }
            v = lv_get(values, ptr::null_mut(), c"_y".as_ptr(), bag);
            if lv_type(v) == LV_NUMBER {
                fy = lv_numeric(v) as i32;
            }
            v = lv_get(values, ptr::null_mut(), c"_width".as_ptr(), bag);
            if lv_type(v) == LV_NUMBER {
                fw = lv_numeric(v) as i32;
            }
            v = lv_get(values, ptr::null_mut(), c"_height".as_ptr(), bag);
            if lv_type(v) == LV_NUMBER {
                fh = lv_numeric(v) as i32;
            }
            v = lv_get(values, ptr::null_mut(), c"size".as_ptr(), bag);
            if lv_type(v) == LV_NUMBER && lv_numeric(v) > 0.0 {
                size = lv_numeric(v) as u32;
            }
            v = lv_get(values, ptr::null_mut(), c"color".as_ptr(), bag);
            if lv_type(v) == LV_COLOR {
                color = opaque_rgb(lv_id(crate::lingo::color_snapshot(values, v)) as u32);
            }
        }
        if local {
            fx = 0;
            fy = 0;
            fw = i32::from((*s).value.width);
            fh = i32::from((*s).value.height);
            opacity = 100;
        }
        if text.is_null() || *text == 0 {
            continue;
        }
        dg_flash_field_wrap(field, size, text, fw, wrapped.as_mut_ptr(), wrapped.len() as u32);
        let st = (*field).style;
        let mut ascent = i32::from((*st).ascent);
        if size != u32::from((*st).size) {
            ascent = ascent * (size as i32)
                / if (*st).size != 0 {
                    i32::from((*st).size)
                } else {
                    1
                };
        }
        let line_height = size as i32
            + if (*field).leading < 0 {
                0
            } else {
                i32::from((*field).leading)
            };
        let style = wc_text_style_t {
            font: u32::from((*st).font_id),
            size,
            align: u32::from((*st).align),
            ascent,
            line_height,
            face: 0,
        };
        let mut al = 0;
        let mut at = 0;
        let mut ar = 0;
        let mut ab = 0;
        dg_sprite_bounds(d, s, &mut al, &mut at, &mut ar, &mut ab);
        al += ox;
        ar += ox;
        at += oy;
        ab += oy;
        let sx = if (*m).width != 0 {
            (ar - al) as f32 / f32::from((*m).width)
        } else {
            1.0
        };
        let sy = if (*m).height != 0 {
            (ab - at) as f32 / f32::from((*m).height)
        } else {
            1.0
        };
        let l = al + ((fx + i32::from((*field).margin_left) + i32::from((*field).indent)) as f32 * sx) as i32 + 2;
        let t = at + (fy as f32 * sy) as i32 + 2;
        let r = al + ((fx + fw - i32::from((*field).margin_right)) as f32 * sx) as i32 - 2;
        let b = at + ((fy + fh) as f32 * sy) as i32;
        if !wc_draw_text(
            c,
            wrapped.as_ptr(),
            if style.font != 0 { &style } else { ptr::null() },
            color & 0xffffff,
            opacity * 255 / 100,
            l,
            t,
            r,
            b,
            ptr::null(),
            0,
            0,
        ) {
            lv_fail(
                (*d).values,
                c"Flash text rasterization failed: font, allocation or dimensions".as_ptr(),
            );
        }
    }
}

unsafe fn draw_flash_field(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    parent: u32,
    member: *const dg_member_t,
    layer: *const dg_film_layer_t,
    ox: i32,
    oy: i32,
) {
    let field = dg_flash_field_find(member, (*layer).name);
    if field.is_null() {
        lv_fail((*d).values, c"missing Flash field layer".as_ptr());
        return;
    }
    let mut layout: dg_flash_plane_t = zeroed();
    if !dg_flash_field_plane(d, parent, member, field, layer, &mut layout) {
        return;
    }
    let width = layout.width;
    let height = layout.height;
    let max_rows = height.min((*c).height);
    let scratch_bytes = (max_rows as usize) * ((*c).width as usize) * size_of::<u32>();
    let plane = c_malloc((width as usize) * (height as usize) * size_of::<u32>()) as *mut u32;
    let scratch = c_malloc(scratch_bytes.max(4)) as *mut u32;
    if plane.is_null() || scratch.is_null() {
        c_free(plane as *mut u8);
        c_free(scratch as *mut u8);
        lv_fail((*d).values, c"Flash field framebuffer allocation".as_ptr());
        return;
    }
    let prev_target = (*c).target;
    let transforms = (*c).film_transform_count;
    let prev_cl = (*c).clip_l;
    let prev_ct = (*c).clip_t;
    let prev_cr = (*c).clip_r;
    let prev_cb = (*c).clip_b;
    (*c).target = scratch;
    (*c).clip_l = 0;
    (*c).clip_t = 0;
    (*c).clip_r = (*c).width as i32;
    (*c).clip_b = (*c).height as i32;
    (*c).film_transform_count = 0;
    let mut local_member = *member;
    local_member.width = layout.width as u16;
    local_member.height = layout.height as u16;
    let mut local_sprite: dg_sprite_t = zeroed();
    local_sprite.value.width = layout.width as i16;
    local_sprite.value.height = layout.height as i16;
    local_sprite.value.type_ = 16;
    local_sprite.value.blend = 100;
    local_sprite.visible = true;
    local_sprite.stretch = true;
    local_sprite.custom_quad = true;
    local_sprite.quad = [
        0.0,
        0.0,
        layout.width as f32,
        0.0,
        layout.width as f32,
        layout.height as f32,
        0.0,
        layout.height as f32,
    ];
    let mut top = 0u32;
    while top < height && !(*(*d).values).failed {
        let rows = (height - top).min((*c).height);
        let clear_bytes = (rows as usize) * ((*c).width as usize) * size_of::<u32>();
        (*c).clip_b = rows as i32;
        let mut left = 0u32;
        while left < width && !(*(*d).values).failed {
            let cols = (width - left).min((*c).width);
            (*c).clip_r = cols as i32;
            ptr::write_bytes(scratch as *mut u8, 0, clear_bytes);
            draw_flash_overlays(
                c,
                d,
                parent,
                &local_sprite,
                &local_member,
                -(left as i32),
                -(top as i32),
                (*layer).name,
                true,
            );
            for y in 0..rows {
                ptr::copy_nonoverlapping(
                    scratch.add((y as usize) * ((*c).width as usize)),
                    plane.add(((top + y) as usize) * (width as usize) + (left as usize)),
                    cols as usize,
                );
            }
            left += (*c).width;
        }
        top += (*c).height;
    }
    c_free(scratch as *mut u8);
    (*c).target = prev_target;
    (*c).film_transform_count = transforms;
    (*c).clip_l = prev_cl;
    (*c).clip_t = prev_ct;
    (*c).clip_r = prev_cr;
    (*c).clip_b = prev_cb;
    if !(*(*d).values).failed {
        let mut image: wc_image_t = zeroed();
        image.width = width;
        image.height = height;
        image.pixels = plane;
        image.follow_alpha = true;
        wc_image_coverage(&mut image);
        let mut l = 0;
        let mut t = 0;
        let mut r = 0;
        let mut b = 0;
        dg_sprite_bounds(d, &layout.sprite, &mut l, &mut t, &mut r, &mut b);
        l += ox;
        r += ox;
        t += oy;
        b += oy;
        if r > l && b > t {
            draw_bitmap(
                c,
                d,
                &layout.sprite,
                &image,
                l,
                t,
                r,
                b,
                8,
                dg_sprite_opacity(d, &layout.sprite),
                ox,
                oy,
            );
        }
    }
    c_free(plane as *mut u8);
}

struct WcFlashContext {
    compositor: *mut wc_t,
    director: *mut dg_runtime_t,
}

unsafe fn wc_flash_asset(
    context: *mut c_void,
    layer: *const dg_film_layer_t,
    out: *mut DgFlashRaster,
) -> bool {
    let ctx = &*(context as *const WcFlashContext);
    let width = (*layer).value.width as u32;
    let height = (*layer).value.height as u32;
    let image = wc_image(
        ctx.compositor,
        (*ctx.director).values,
        (*layer).asset,
        width,
        height,
        8,
    );
    if image.is_null() {
        return false;
    }
    let rw = (*layer).value.width as u32;
    let rh = (*layer).value.height as u32;
    let left = i32::from((*layer).value.x);
    let top = i32::from((*layer).value.y);
    if !dg_flash_raster_allocate(
        ctx.director,
        out,
        left,
        top,
        left + rw as i32,
        top + rh as i32,
    ) {
        return false;
    }
    let iw = (*image).width;
    let ih = (*image).height;
    if rw == iw && rh == ih {
        ptr::copy_nonoverlapping((*image).pixels, (*out).pixels, (rw as usize) * (rh as usize));
    } else {
        for y in 0..rh {
            let sy = (y * ih / rh) as usize;
            for x in 0..rw {
                let sx = (x * iw / rw) as usize;
                *(*out).pixels.add((y as usize) * (rw as usize) + (x as usize)) =
                    *(*image).pixels.add(sy * (iw as usize) + sx);
            }
        }
    }
    true
}

unsafe fn wc_flash_text(
    context: *mut c_void,
    instance: *mut dg_flash_instance_t,
    field: *const dg_flash_field_t,
    out: *mut DgFlashRaster,
) -> bool {
    let ctx = &*(context as *const WcFlashContext);
    let c = ctx.compositor;
    let d = ctx.director;
    let mut effective: dg_flash_field_t = zeroed();
    let mut style: dg_text_style_t = zeroed();
    if !dg_flash_field_snapshot(d, instance, field, &mut effective, &mut style) {
        return false;
    }
    let mut view: dg_flash_view_t = zeroed();
    dg_flash_view(instance, &mut view);
    let width = effective.width as u32;
    let height = effective.height as u32;
    let left = view.bounds[0].floor() as i32;
    let top = view.bounds[1].floor() as i32;
    if !dg_flash_raster_allocate(d, out, left, top, left + width as i32, top + height as i32) {
        return false;
    }
    let max_rows = height.min((*c).height);
    let scratch_bytes = (max_rows as usize) * ((*c).width as usize) * size_of::<u32>();
    let scratch = c_malloc(scratch_bytes.max(4)) as *mut u32;
    if scratch.is_null() {
        c_free((*out).pixels as *mut u8);
        (*out).pixels = ptr::null_mut();
        lv_fail(
            (*d).values,
            c"Flash text stage preservation allocation".as_ptr(),
        );
        return false;
    }
    let prev_target = (*c).target;
    let transforms = (*c).film_transform_count;
    let prev_cl = (*c).clip_l;
    let prev_ct = (*c).clip_t;
    let prev_cr = (*c).clip_r;
    let prev_cb = (*c).clip_b;
    (*c).target = scratch;
    (*c).clip_l = 0;
    (*c).clip_t = 0;
    (*c).clip_r = (*c).width as i32;
    (*c).clip_b = (*c).height as i32;
    (*c).film_transform_count = 0;
    let mut member = *view.member;
    member.width = effective.width as u16;
    member.height = effective.height as u16;
    member.flash_fields = &effective;
    member.flash_field_count = 1;
    let mut sprite: dg_sprite_t = zeroed();
    sprite.value.type_ = 16;
    sprite.value.width = effective.width;
    sprite.value.height = effective.height;
    sprite.value.blend = 100;
    sprite.visible = true;
    sprite.stretch = true;
    sprite.custom_quad = true;
    sprite.quad = [
        0.0,
        0.0,
        f32::from(effective.width),
        0.0,
        f32::from(effective.width),
        f32::from(effective.height),
        0.0,
        f32::from(effective.height),
    ];
    let mut y = 0u32;
    while y < height && !(*(*d).values).failed {
        let rows = (height - y).min((*c).height);
        let clear_bytes = (rows as usize) * ((*c).width as usize) * size_of::<u32>();
        (*c).clip_b = rows as i32;
        let mut x = 0u32;
        while x < width && !(*(*d).values).failed {
            let cols = (width - x).min((*c).width);
            (*c).clip_r = cols as i32;
            ptr::write_bytes(scratch as *mut u8, 0, clear_bytes);
            draw_flash_overlays(
                c,
                d,
                DG_SPRITES,
                &sprite,
                &member,
                -(x as i32),
                -(y as i32),
                ptr::null(),
                true,
            );
            for row in 0..rows {
                ptr::copy_nonoverlapping(
                    scratch.add((row as usize) * ((*c).width as usize)),
                    (*out)
                        .pixels
                        .add(((y + row) as usize) * (width as usize) + (x as usize)),
                    cols as usize,
                );
            }
            x += (*c).width;
        }
        y += (*c).height;
    }
    c_free(scratch as *mut u8);
    (*c).target = prev_target;
    (*c).film_transform_count = transforms;
    (*c).clip_l = prev_cl;
    (*c).clip_t = prev_ct;
    (*c).clip_r = prev_cr;
    (*c).clip_b = prev_cb;
    !(*(*d).values).failed
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_flash_field_hit(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    instance: *mut dg_flash_instance,
    x: f32,
    y: f32,
) -> bool {
    let mut view: dg_flash_view_t = zeroed();
    if !dg_flash_view(instance, &mut view) || view.field.is_null() {
        return false;
    }
    let mut context = WcFlashContext {
        compositor: c,
        director: d,
    };
    let mut raster = DgFlashRaster::default();
    let ok = wc_flash_text(
        &mut context as *mut WcFlashContext as *mut c_void,
        instance,
        view.field,
        &mut raster,
    );
    let mut hit = false;
    let px = (x.floor() as i32) - raster.left;
    let py = (y.floor() as i32) - raster.top;
    if ok && px >= 0 && py >= 0 && px < raster.width as i32 && py < raster.height as i32 {
        hit = (*raster
            .pixels
            .add((py as usize) * (raster.width as usize) + (px as usize))
            >> 24)
            != 0;
    }
    c_free(raster.pixels as *mut u8);
    hit
}

// ---------------------------------------------------------------------------
// Digital video rendering
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe fn draw_video(
    c: *mut wc_t,
    owner: *mut dg_runtime_t,
    sprite: u32,
    s: *const dg_sprite_t,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    opacity: u32,
    ox: i32,
    oy: i32,
) {
    let mut cl = l;
    let mut ct = t;
    let mut cr = r;
    let mut cb = b;
    if dg_p_d10(&(*owner).profile) {
        film_destination_bounds(c, &mut cl, &mut ct, &mut cr, &mut cb);
    } else {
        wc_clip_rect(c, &mut cl, &mut ct, &mut cr, &mut cb);
    }
    if cr <= cl || cb <= ct {
        return;
    }
    let axis_aligned = (*c).film_transform_count == 0
        && !((*s).value.rotation != 0
            || (*s).value.skew != 0
            || (*s).flip_h
            || (*s).flip_v
            || (*s).custom_quad)
        && r > l
        && b > t;
    if (*c).gpu_scene_open
        && (*c).target.is_null()
        && (*c).film_transform_count == 0
        && let Some(video_yuv) = (*c).host.video_yuv
        && let Some(gpu_draw_yuv) = (*c).gpu.draw_video_yuv
    {
        let mut yuv: wc_video_yuv_t = zeroed();
        if video_yuv((*c).host.ctx, owner, sprite, &mut yuv)
            && !yuv.y.is_null()
            && !yuv.u.is_null()
            && !yuv.v.is_null()
            && yuv.width != 0
            && yuv.height != 0
        {
            let mut quad = [0.0f32; 8];
            let mut quad_ok = axis_aligned;
            if !axis_aligned {
                dg_sprite_quad(owner, s, quad.as_mut_ptr());
                let mut at = 0usize;
                while at < 8 {
                    quad[at] += ox as f32;
                    quad[at + 1] += oy as f32;
                    at += 2;
                }
                quad_ok = ((quad[0] + quad[4]) - (quad[2] + quad[6])).abs() < 0.05
                    && ((quad[1] + quad[5]) - (quad[3] + quad[7])).abs() < 0.05;
            }
            if quad_ok {
                let mut cmd = wc_gpu_video_yuv_t {
                    y: yuv.y,
                    u: yuv.u,
                    v: yuv.v,
                    width: yuv.width,
                    height: yuv.height,
                    y_stride: yuv.y_stride,
                    u_stride: yuv.u_stride,
                    v_stride: yuv.v_stride,
                    revision: yuv.revision,
                    dst_l: l,
                    dst_t: t,
                    dst_r: r,
                    dst_b: b,
                    clip_l: cl,
                    clip_t: ct,
                    clip_r: cr,
                    clip_b: cb,
                    opacity,
                    flip_h: !axis_aligned && (*s).custom_quad && (*s).flip_h,
                    flip_v: !axis_aligned && (*s).custom_quad && (*s).flip_v,
                    has_quad: !axis_aligned,
                    quad: [0.0; 8],
                };
                if !axis_aligned {
                    cmd.quad = quad;
                }
                wc_gpu_flush_cpu(c);
                if gpu_draw_yuv((*c).gpu.ctx, &cmd) {
                    return;
                }
            }
        }
    }
    let Some(video_frame_fn) = (*c).host.video_frame else {
        return;
    };
    VIDEO_FRAME.with(|cell| {
        let mut frame = cell.borrow_mut();
        const CAP: usize = 1024 * 768;
        if frame.len() < CAP {
            frame.resize(CAP, 0);
        }
        let mut w = 0u32;
        let mut h = 0u32;
        if !video_frame_fn(
            (*c).host.ctx,
            owner,
            sprite,
            frame.as_mut_ptr(),
            CAP as u32,
            &mut w,
            &mut h,
        ) || w == 0
            || h == 0
            || (w as usize) * (h as usize) > CAP
        {
            return;
        }
        if (*c).gpu_scene_open
            && (*c).target.is_null()
            && let Some(gpu_draw_bitmap) = (*c).gpu.draw_bitmap
            && (*c).film_transform_count == 0
        {
            let mut quad = [0.0f32; 8];
            let mut quad_ok = axis_aligned;
            if !axis_aligned {
                dg_sprite_quad(owner, s, quad.as_mut_ptr());
                let mut at = 0usize;
                while at < 8 {
                    quad[at] += ox as f32;
                    quad[at + 1] += oy as f32;
                    at += 2;
                }
                quad_ok = ((quad[0] + quad[4]) - (quad[2] + quad[6])).abs() < 0.05
                    && ((quad[1] + quad[5]) - (quad[3] + quad[7])).abs() < 0.05;
            }
            if quad_ok {
                let mut cmd = wc_gpu_bitmap_t {
                    tex_id: 0,
                    pixels: frame.as_ptr(),
                    width: w,
                    height: h,
                    stride: w,
                    source_width: w,
                    source_height: h,
                    source_x: 0,
                    source_y: 0,
                    dst_l: l,
                    dst_t: t,
                    dst_r: r,
                    dst_b: b,
                    clip_l: cl,
                    clip_t: ct,
                    clip_r: cr,
                    clip_b: cb,
                    ink: 0,
                    opacity,
                    fore_rgb: 0,
                    back_rgb: 0xffffff,
                    ink36_key_rgb: 0,
                    ink36_fore_rgb: 0,
                    depth: 0,
                    d85: false,
                    force_opaque: true,
                    is_ink36: false,
                    colorize: false,
                    flip_h: !axis_aligned && (*s).custom_quad && (*s).flip_h,
                    flip_v: !axis_aligned && (*s).custom_quad && (*s).flip_v,
                    has_quad: !axis_aligned,
                    quad: [0.0; 8],
                };
                if !axis_aligned {
                    cmd.quad = quad;
                }
                wc_gpu_flush_cpu(c);
                if gpu_draw_bitmap((*c).gpu.ctx, &cmd) {
                    return;
                }
            }
            wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
        }
        let alpha = 255 * opacity / 100;
        let cw = (*c).width as usize;
        let ch = (*c).height as usize;
        if axis_aligned {
            let mut columns = [0u32; WC_MAX_WIDTH as usize];
            let span_x = (r - l) as f32;
            let span_y = (b - t) as f32;
            let unit_x = (r - l) == w as i32;
            for x in cl..cr {
                let sx = if unit_x {
                    (x - l) as u32
                } else {
                    ((((x - l) as f32 + 0.5) / span_x) * w as f32) as u32
                };
                columns[x as usize] = if sx >= w { w - 1 } else { sx };
            }
            let unit_y = (b - t) == h as i32;
            let frame_slice: &[u32] = &frame[..(w as usize) * (h as usize)];
            let tgt_slice = core::slice::from_raw_parts_mut(target(c), cw * ch);
            for_each_row_parallel(
                tgt_slice,
                cw,
                ct,
                cb,
                rect_pixels(cl, ct, cr, cb),
                (),
                |y, row, _| {
                    let mut sy = if unit_y {
                        (y - t) as u32
                    } else {
                        ((((y - t) as f32 + 0.5) / span_y) * h as f32) as u32
                    };
                    if sy >= h {
                        sy = h - 1;
                    }
                    let src = &frame_slice[(sy as usize) * (w as usize)..];
                    if alpha == 255 {
                        if unit_x {
                            let base = (cl - l) as usize;
                            for x in cl..cr {
                                row[x as usize] = src[base + (x - cl) as usize] | 0xff00_0000;
                            }
                        } else {
                            for x in cl..cr {
                                row[x as usize] = src[columns[x as usize] as usize] | 0xff00_0000;
                            }
                        }
                    } else {
                        for x in cl..cr {
                            row[x as usize] = dg_rgba_blend(
                                row[x as usize],
                                src[columns[x as usize] as usize] & 0xffffff,
                                alpha,
                            );
                        }
                    }
                },
                |_, _| (),
            );
            return;
        }
        let mut quad = [0.0f32; 8];
        dg_sprite_quad(owner, s, quad.as_mut_ptr());
        let mut at = 0usize;
        while at < 8 {
            quad[at] += ox as f32;
            quad[at + 1] += oy as f32;
            at += 2;
        }
        let tgt = target(c);
        let modern = dg_p_modern(&(*owner).profile);
        for y in ct..cb {
            for x in cl..cr {
                let mut u = 0.0f32;
                let mut v = 0.0f32;
                let mut px = x as f32 + 0.5;
                let mut py = y as f32 + 0.5;
                if (*c).film_transform_count != 0 {
                    let mut lx = 0.0f32;
                    let mut ly = 0.0f32;
                    if !dg_film_transform_point(
                        (*c).film_transform.as_ptr(),
                        (*c).film_transform_count,
                        px,
                        py,
                        &mut lx,
                        &mut ly,
                    ) {
                        continue;
                    }
                    px = lx;
                    py = ly;
                }
                if !dg_quad_uv(quad.as_ptr(), px, py, &mut u, &mut v) {
                    continue;
                }
                if modern && (*s).custom_quad {
                    if (*s).flip_h {
                        u = 1.0 - u;
                    }
                    if (*s).flip_v {
                        v = 1.0 - v;
                    }
                }
                let mut sx = (u * w as f32) as u32;
                let mut sy = (v * h as f32) as u32;
                if sx >= w {
                    sx = w - 1;
                }
                if sy >= h {
                    sy = h - 1;
                }
                let dst = &mut *tgt.add((y as usize) * cw + (x as usize));
                blend(
                    dst,
                    frame[(sy as usize) * (w as usize) + (sx as usize)] & 0xffffff,
                    alpha,
                );
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Transformed text, direct film-loop rendering, sprite & scene drawing
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
unsafe fn draw_transformed_text(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    channel: u32,
    sprite: *const dg_sprite_t,
    l: i32,
    t: i32,
    r: i32,
    b: i32,
    ox: i32,
    oy: i32,
) {
    let mut flat = *sprite;
    flat.value.rotation = 0;
    flat.value.skew = 0;
    flat.flip_h = false;
    flat.flip_v = false;
    flat.custom_quad = false;
    flat.value.blend = 100;
    flat.value.thickness |= DG_HAS_BLEND as u8;
    let mut left = 0;
    let mut top = 0;
    let mut right = 0;
    let mut bottom = 0;
    dg_sprite_bounds(d, &flat, &mut left, &mut top, &mut right, &mut bottom);
    if right <= left || bottom <= top {
        return;
    }
    let width = (right - left) as u32;
    let height = (bottom - top) as u32;
    if width > 16384 || height > 16384 || (width as usize) * (height as usize) > 16 * 1024 * 1024 {
        lv_fail(
            (*d).values,
            c"transformed text dimensions exceed bound".as_ptr(),
        );
        return;
    }
    let max_rows = height.min((*c).height);
    let scratch_bytes = (max_rows as usize) * ((*c).width as usize) * size_of::<u32>();
    let plane = c_malloc((width as usize) * (height as usize) * size_of::<u32>()) as *mut u32;
    let scratch = c_malloc(scratch_bytes.max(4)) as *mut u32;
    if plane.is_null() || scratch.is_null() {
        c_free(plane as *mut u8);
        c_free(scratch as *mut u8);
        lv_fail((*d).values, c"transformed text allocation".as_ptr());
        return;
    }
    let prev_target = (*c).target;
    flat.value.x = flat.value.x.wrapping_sub(left as i16);
    flat.value.y = flat.value.y.wrapping_sub(top as i16);
    let transforms = (*c).film_transform_count;
    let prev_cl = (*c).clip_l;
    let prev_ct = (*c).clip_t;
    let prev_cr = (*c).clip_r;
    let prev_cb = (*c).clip_b;
    (*c).target = scratch;
    (*c).clip_l = 0;
    (*c).clip_t = 0;
    (*c).clip_r = (*c).width as i32;
    (*c).clip_b = (*c).height as i32;
    (*c).film_transform_count = 0;
    let mut y = 0u32;
    while y < height && !(*(*d).values).failed {
        let rows = (height - y).min((*c).height);
        let clear_bytes = (rows as usize) * ((*c).width as usize) * size_of::<u32>();
        (*c).clip_b = rows as i32;
        let mut x = 0u32;
        while x < width && !(*(*d).values).failed {
            let cols = (width - x).min((*c).width);
            (*c).clip_r = cols as i32;
            ptr::write_bytes(scratch as *mut u8, 0, clear_bytes);
            draw_sprite(c, d, channel, &flat, -(x as i32), -(y as i32));
            for row in 0..rows {
                ptr::copy_nonoverlapping(
                    scratch.add((row as usize) * ((*c).width as usize)),
                    plane.add(((y + row) as usize) * (width as usize) + (x as usize)),
                    cols as usize,
                );
            }
            x += (*c).width;
        }
        y += (*c).height;
    }
    c_free(scratch as *mut u8);
    (*c).target = prev_target;
    (*c).film_transform_count = transforms;
    (*c).clip_l = prev_cl;
    (*c).clip_t = prev_ct;
    (*c).clip_r = prev_cr;
    (*c).clip_b = prev_cb;
    if !(*(*d).values).failed {
        let opacity = dg_sprite_opacity(d, sprite);
        for at in 0..(width as usize) * (height as usize) {
            let p = *plane.add(at);
            *plane.add(at) = (p & 0xffffff) | (((p >> 24) * opacity / 100) << 24);
        }
        let mut image: wc_image_t = zeroed();
        image.width = width;
        image.height = height;
        image.pixels = plane;
        image.follow_alpha = true;
        wc_image_coverage(&mut image);
        let mut parent = *sprite;
        parent.value.fore_rgb = 0;
        parent.value.back_rgb = 0xffffff;
        parent.value.flags |= 48;
        draw_bitmap(c, d, &parent, &image, l, t, r, b, 8, 100, ox, oy);
    }
    c_free(plane as *mut u8);
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_film_direct(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    parent: u32,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
    frame: *const dg_film_frame_t,
    ox: i32,
    oy: i32,
) {
    if (*c).film_transform_count >= 8 || (*c).film_depth >= 8 {
        lv_fail(
            (*d).values,
            c"film loop direct transform nesting exceeded".as_ptr(),
        );
        return;
    }
    let mut transform: dg_film_transform_t = zeroed();
    dg_film_transform_init(d, sprite, member, ox, oy, 1.0, &mut transform);
    let previous = (*c).film_transform_count;
    if previous != 0 || !dg_film_transform_full_identity(&transform, (*c).width, (*c).height) {
        let idx = (*c).film_transform_count as usize;
        (*c).film_transform[idx] = transform;
        (*c).film_transform_count += 1;
    }
    (*c).film_depth += 1;
    for i in 0..usize::from((*frame).count) {
        if (*(*d).values).failed {
            break;
        }
        let layer = (*frame).layers.add(i);
        let mut child: dg_sprite_t = zeroed();
        if !dg_film_layer_sprite(d, parent, layer, &mut child) {
            continue;
        }
        if !(*layer).asset.is_null() && *(*layer).asset != 0 {
            let width = (*layer).value.width as u32;
            let height = (*layer).value.height as u32;
            let image = wc_image(
                c,
                (*d).values,
                (*layer).asset,
                width,
                height,
                u32::from(child.value.ink),
            );
            if image.is_null() {
                continue;
            }
            let mut l = 0;
            let mut t = 0;
            let mut r = 0;
            let mut b = 0;
            dg_sprite_bounds(d, &child, &mut l, &mut t, &mut r, &mut b);
            draw_bitmap(
                c,
                d,
                &child,
                image,
                l,
                t,
                r,
                b,
                u32::from(child.value.ink),
                dg_sprite_opacity(d, &child),
                0,
                0,
            );
        } else if (*layer).value.member == 0 && !(*layer).name.is_null() && *(*layer).name != 0 {
            let mut field_parent: dg_sprite_t = zeroed();
            field_parent.value.member = (*member).id;
            field_parent.value.type_ = 16;
            field_parent.value.x = (*member).reg_x;
            field_parent.value.y = (*member).reg_y;
            field_parent.value.width = (*member).width as i16;
            field_parent.value.height = (*member).height as i16;
            field_parent.value.blend = 100;
            field_parent.visible = true;
            field_parent.stretch = true;
            if (*layer).affine {
                draw_flash_field(c, d, parent, member, layer, 0, 0);
            } else {
                draw_flash_overlays(c, d, parent, &field_parent, member, 0, 0, (*layer).name, false);
            }
        } else {
            draw_sprite(c, d, DG_SPRITES, &child, 0, 0);
        }
    }
    (*c).film_depth -= 1;
    (*c).film_transform_count = previous;
}

unsafe fn draw_sprite(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    i: u32,
    mut s: *const dg_sprite_t,
    ox: i32,
    oy: i32,
) {
    let values = (*d).values;
    let modern = dg_p_modern(&(*d).profile);
    let d10 = dg_p_d10(&(*d).profile);
    let d85 = dg_p_d85(&(*d).profile);
    let d5 = dg_p_d5(&(*d).profile);
    let mut m = dg_member(d, (*s).value.member);
    if !m.is_null() && !(*d).movie.is_null() && !(*(*d).movie).code.is_null() {
        crate::diagnostics::coverage(|| {
            format!(
                "draw/{}/{}/{}",
                crate::diagnostics::name((*(*(*d).movie).code).name),
                (*m).cast,
                (*m).number
            )
        });
    }
    let mut direct_stage: dg_sprite_t;
    if d10 && !m.is_null() && (*m).flash_direct_to_stage != 0 {
        direct_stage = *s;
        direct_stage.value.ink = 8;
        direct_stage.value.blend = 100;
        direct_stage.value.thickness |= DG_HAS_BLEND as u8;
        direct_stage.value.fore_rgb = 0;
        direct_stage.value.back_rgb = 0xffffff;
        direct_stage.value.flags |= 48;
        s = &direct_stage;
    }
    let driven = d10
        && !m.is_null()
        && (*m).type_ == 2
        && i < DG_SPRITES
        && ptr::eq(s, &(*d).sprites[i as usize])
        && dg_film_driven(d, i);
    let film_source = s;
    let mut film_container: dg_sprite_t = zeroed();
    if d10 && dg_film_container_effects(d, m) {
        dg_film_container_sprite(&mut film_container, s);
        s = &film_container;
    }
    if !m.is_null() && matches!((*m).type_, 4 | 6 | 11 | 14) {
        return;
    }
    if !m.is_null()
        && matches!((*m).type_, 1 | 2 | 5 | 12)
        && ((*m).width == 0 || (*m).height == 0)
        && dg_member_image(d, (*m).id).is_null()
    {
        return;
    }
    let mut film: dg_member_t;
    let mut pose = false;
    if !m.is_null()
        && (*m).type_ == 2
        && (*m).film_count != 0
        && (!d10 || ((*m).film_frames.is_null() && (*m).film_track_count == 0 && !driven))
    {
        film = *m;
        film.asset = dg_film_asset(m, s);
        film.type_ = 1;
        m = &film;
        pose = true;
    }
    let mut opacity = dg_sprite_opacity(d, s);
    if !(*s).visible || (*s).value.type_ == 0 || opacity == 0 {
        return;
    }
    let mut l = 0;
    let mut t = 0;
    let mut r = 0;
    let mut b = 0;
    dg_sprite_bounds(d, s, &mut l, &mut t, &mut r, &mut b);
    l += ox;
    r += ox;
    t += oy;
    b += oy;
    if r <= l
        || b <= t
        || ((!d10 || (*c).film_transform_count == 0)
            && (r <= 0 || b <= 0 || l >= (*c).width as i32 || t >= (*c).height as i32))
    {
        return;
    }
    if (!d10 || (*c).film_transform_count == 0)
        && !(!m.is_null()
            && ((*m).type_ == 3 || (*m).type_ == 7 || (*m).flash_field_count != 0))
        && (r <= (*c).clip_l || b <= (*c).clip_t || l >= (*c).clip_r || t >= (*c).clip_b)
    {
        return;
    }
    if modern
        && !m.is_null()
        && ((*m).type_ == 3 || (*m).type_ == 7)
        && ((*s).value.rotation != 0
            || (*s).value.skew != 0
            || (*s).flip_h
            || (*s).flip_v
            || (*s).custom_quad)
    {
        draw_transformed_text(c, d, i, s, l, t, r, b, ox, oy);
        return;
    }
    if d10 && !m.is_null() && (*m).type_ == 2 && (*m).flash_clip_count != 0 {
        let mut context = WcFlashContext {
            compositor: c,
            director: d,
        };
        let host = DgFlashRasterHost {
            context: &mut context as *mut WcFlashContext as *mut c_void,
            scale: 1.0,
            asset: Some(wc_flash_asset),
            text: Some(wc_flash_text),
        };
        let mut plane = DgFlashRaster::default();
        if dg_flash_render(d, i, &host, &mut plane) && !plane.pixels.is_null() {
            let mut image: wc_image_t = zeroed();
            image.width = plane.width;
            image.height = plane.height;
            image.pixels = plane.pixels;
            image.follow_alpha = true;
            wc_image_coverage(&mut image);
            let flash_ink = if (*s).value.ink == 36 {
                0
            } else {
                u32::from((*s).value.ink)
            };
            draw_bitmap(c, d, s, &image, l, t, r, b, flash_ink, opacity, ox, oy);
        }
        c_free(plane.pixels as *mut u8);
        return;
    }
    if d10
        && !m.is_null()
        && (*m).type_ == 2
        && (!(*m).film_frames.is_null() || (*m).film_track_count != 0 || driven)
    {
        let width = u32::from((*m).width);
        let height = u32::from((*m).height);
        if width == 0
            || height == 0
            || (width as usize) * (height as usize) > 16 * 1024 * 1024
            || (*c).film_depth >= 8
        {
            lv_fail(
                values,
                c"film loop render dimensions or nesting exceeded".as_ptr(),
            );
            return;
        }
        let mut driven_frame: dg_film_frame_t = zeroed();
        let resolve = driven || (*m).film_track_count != 0;
        let driven_layers = if resolve {
            dg_film_frame_resolve(d, i, film_source, m, &mut driven_frame)
        } else {
            ptr::null_mut()
        };
        if resolve && driven_layers.is_null() {
            return;
        }
        let frame = if resolve {
            &driven_frame as *const dg_film_frame_t
        } else {
            (*m).film_frames.add(dg_film_storage_pose(m, s) as usize)
        };
        let mut placement: dg_film_transform_t = zeroed();
        dg_film_transform_init(d, s, m, ox, oy, 1.0, &mut placement);
        if dg_film_container_effects(d, m)
            && ((*c).film_transform_count != 0
                || !dg_film_transform_raster_aligned(&placement)
                || !dg_film_isolated_safe(
                    d,
                    i,
                    m,
                    frame,
                    Some(wc_film_leaf_safe),
                    c as *mut c_void,
                    0,
                ))
        {
            if !(*values).failed {
                draw_film_direct(c, d, i, s, m, frame, ox, oy);
            }
            c_free(driven_layers as *mut u8);
            return;
        }
        let film_ink = if (*m).source_xtra == 1 && (*s).value.ink == 36 {
            0
        } else {
            u32::from((*s).value.ink)
        };
        let key = film_key(d, i, film_source, m, frame);
        let mut cached = if key.valid {
            wc_plane_find(c, 2, key.data as *const c_void, key.count)
        } else {
            ptr::null()
        };
        if !cached.is_null() {
            draw_bitmap(c, d, s, cached, l, t, r, b, film_ink, opacity, ox, oy);
            c_free(driven_layers as *mut u8);
            c_free(key.data);
            return;
        }
        let crop = dg_film_bounds(d, i, m, frame, width, height);
        if crop.width == 0 || crop.height == 0 {
            c_free(driven_layers as *mut u8);
            c_free(key.data);
            return;
        }
        let mut plane =
            c_malloc((crop.width as usize) * (crop.height as usize) * size_of::<u32>()) as *mut u32;
        if (*c).film_scratch[(*c).film_depth as usize].is_null() {
            (*c).film_scratch[(*c).film_depth as usize] = c_malloc(
                (WC_MAX_WIDTH as usize) * (WC_MAX_HEIGHT as usize) * size_of::<u32>(),
            ) as *mut u32;
        }
        if plane.is_null() || (*c).film_scratch[(*c).film_depth as usize].is_null() {
            c_free(plane as *mut u8);
            c_free(driven_layers as *mut u8);
            c_free(key.data);
            lv_fail(values, c"film loop framebuffer allocation".as_ptr());
            return;
        }
        let previous = (*c).target;
        let previous_transforms = (*c).film_transform_count;
        let prev_cl = (*c).clip_l;
        let prev_ct = (*c).clip_t;
        let prev_cr = (*c).clip_r;
        let prev_cb = (*c).clip_b;
        (*c).clip_l = 0;
        (*c).clip_t = 0;
        (*c).clip_r = (*c).width as i32;
        (*c).clip_b = (*c).height as i32;
        (*c).film_transform_count = 0;
        let depth_idx = (*c).film_depth as usize;
        (*c).film_depth += 1;
        (*c).target = (*c).film_scratch[depth_idx];
        let mut top = 0u32;
        while top < crop.height && !(*values).failed {
            let tile_rows = (crop.height - top).min((*c).height);
            let clear_bytes = (tile_rows as usize) * ((*c).width as usize) * size_of::<u32>();
            (*c).clip_b = tile_rows as i32;
            let mut left = 0u32;
            while left < crop.width && !(*values).failed {
                let tile_cols = (crop.width - left).min((*c).width);
                (*c).clip_r = tile_cols as i32;
                ptr::write_bytes(target(c) as *mut u8, 0, clear_bytes);
                for layer_idx in 0..usize::from((*frame).count) {
                    if (*values).failed {
                        break;
                    }
                    let item = (*frame).layers.add(layer_idx);
                    let offset_x = -i32::from((*m).film_left) - (crop.left + left) as i32;
                    let offset_y = -i32::from((*m).film_top) - (crop.top + top) as i32;
                    if (*item).value.member == 0
                        && !(*item).name.is_null()
                        && *(*item).name != 0
                        && ((*item).asset.is_null() || *(*item).asset == 0)
                    {
                        let mut field_parent: dg_sprite_t = zeroed();
                        field_parent.value.member = (*m).id;
                        field_parent.value.type_ = 16;
                        field_parent.value.x = (*m).reg_x;
                        field_parent.value.y = (*m).reg_y;
                        field_parent.value.width = (*m).width as i16;
                        field_parent.value.height = (*m).height as i16;
                        field_parent.value.blend = 100;
                        field_parent.visible = true;
                        field_parent.stretch = true;
                        if (*item).affine {
                            draw_flash_field(c, d, i, m, item, offset_x, offset_y);
                        } else {
                            draw_flash_overlays(
                                c,
                                d,
                                i,
                                &field_parent,
                                m,
                                offset_x,
                                offset_y,
                                (*item).name,
                                false,
                            );
                        }
                        continue;
                    }
                    let mut child: dg_sprite_t = zeroed();
                    if !dg_film_layer_sprite(d, i, item, &mut child) {
                        continue;
                    }
                    if !(*item).asset.is_null() && *(*item).asset != 0 {
                        let iw = (*item).value.width as u32;
                        let ih = (*item).value.height as u32;
                        let image = wc_image(
                            c,
                            values,
                            (*item).asset,
                            iw,
                            ih,
                            u32::from(child.value.ink),
                        );
                        if image.is_null() {
                            continue;
                        }
                        let mut cl = 0;
                        let mut ct = 0;
                        let mut cr = 0;
                        let mut cb = 0;
                        dg_sprite_bounds(d, &child, &mut cl, &mut ct, &mut cr, &mut cb);
                        cl += offset_x;
                        cr += offset_x;
                        ct += offset_y;
                        cb += offset_y;
                        if cr > cl && cb > ct {
                            draw_bitmap(
                                c,
                                d,
                                &child,
                                image,
                                cl,
                                ct,
                                cr,
                                cb,
                                u32::from(child.value.ink),
                                dg_sprite_opacity(d, &child),
                                offset_x,
                                offset_y,
                            );
                        }
                    } else {
                        draw_sprite(c, d, DG_SPRITES, &child, offset_x, offset_y);
                    }
                }
                let rows = (crop.height - top).min((*c).height);
                let cols = (crop.width - left).min((*c).width);
                let tgt = target(c);
                for y in 0..rows {
                    ptr::copy_nonoverlapping(
                        tgt.add((y as usize) * ((*c).width as usize)),
                        plane.add(((top + y) as usize) * (crop.width as usize) + (left as usize)),
                        cols as usize,
                    );
                }
                left += (*c).width;
            }
            top += (*c).height;
        }
        (*c).film_depth -= 1;
        (*c).target = previous;
        (*c).film_transform_count = previous_transforms;
        (*c).clip_l = prev_cl;
        (*c).clip_t = prev_ct;
        (*c).clip_r = prev_cr;
        (*c).clip_b = prev_cb;
        if !(*values).failed {
            let mut image: wc_image_t = zeroed();
            image.width = crop.width;
            image.height = crop.height;
            image.pixels = plane;
            image.follow_alpha = true;
            image.source_width = width;
            image.source_height = height;
            image.source_x = crop.left as i32;
            image.source_y = crop.top as i32;
            wc_image_coverage(&mut image);
            if (*s).value.ink == 9 {
                let mask = dg_member(d, (*m).id + 1);
                if !mask.is_null() && (*mask).type_ == 1 && wc_mask_pair(d, m, mask) {
                    wc_apply_mask(c, d, m, mask, &mut image);
                }
            }
            if key.valid {
                cached = wc_plane_keep(
                    c,
                    2,
                    key.data as *const c_void,
                    key.count,
                    key.identity_bytes,
                    &image,
                );
            }
            draw_bitmap(
                c,
                d,
                s,
                if !cached.is_null() { cached } else { &image },
                l,
                t,
                r,
                b,
                film_ink,
                opacity,
                ox,
                oy,
            );
            if !cached.is_null() {
                plane = ptr::null_mut();
            }
        }
        c_free(plane as *mut u8);
        c_free(driven_layers as *mut u8);
        c_free(key.data);
        return;
    }
    if (d5 || d10) && dg_is_video(m) {
        draw_video(c, d, i, s, l, t, r, b, opacity, ox, oy);
        return;
    }
    if d10 && !m.is_null() && (*m).type_ == 9 {
        let ink = u32::from((*s).value.ink);
        if !matches!(ink, 0 | 8 | 32 | 36) && !arithmetic_ink(ink) {
            lv_fail(values, c"unsupported linked movie ink".as_ptr());
            return;
        }
        let width = u32::from((*m).width);
        let height = u32::from((*m).height);
        if width == 0 || height == 0 || width > (*c).width || height > (*c).height {
            lv_fail(
                values,
                c"linked movie source rectangle exceeds compositor".as_ptr(),
            );
            return;
        }
        let stage_bytes = wc_stage_bytes(c);
        let plane = c_malloc(stage_bytes) as *mut u32;
        if plane.is_null() {
            lv_fail(values, c"linked movie framebuffer allocation".as_ptr());
            return;
        }
        let child = dg_linked_begin(d, i);
        if child.is_null() {
            c_free(plane as *mut u8);
            lv_fail(values, c"linked movie runtime unavailable".as_ptr());
            return;
        }
        let prev_target = (*c).target;
        let transforms = (*c).film_transform_count;
        let prev_cl = (*c).clip_l;
        let prev_ct = (*c).clip_t;
        let prev_cr = (*c).clip_r;
        let prev_cb = (*c).clip_b;
        (*c).target = plane;
        (*c).clip_l = 0;
        (*c).clip_t = 0;
        (*c).clip_r = (*c).width as i32;
        (*c).clip_b = (*c).height as i32;
        (*c).film_transform_count = 0;
        draw_scene(
            c,
            child,
            -i32::from((*m).linked_left),
            -i32::from((*m).linked_top),
            false,
        );
        (*c).target = prev_target;
        (*c).film_transform_count = transforms;
        (*c).clip_l = prev_cl;
        (*c).clip_t = prev_ct;
        (*c).clip_r = prev_cr;
        (*c).clip_b = prev_cb;
        dg_linked_end(d);
        let mut image: wc_image_t = zeroed();
        image.width = width;
        image.height = height;
        image.stride = (*c).width;
        image.pixels = plane;
        image.cover_r = width;
        image.cover_b = height;
        image.linked_member = m;
        draw_bitmap(
            c,
            d,
            s,
            &image,
            l,
            t,
            r,
            b,
            u32::from((*s).value.ink),
            opacity,
            ox,
            oy,
        );
        c_free(plane as *mut u8);
        return;
    }
    let mutable = if !m.is_null() {
        dg_member_image(d, (*m).id)
    } else {
        ptr::null()
    };
    if !mutable.is_null() {
        let ink = u32::from((*s).value.ink);
        if !matches!(ink, 0 | 8 | 9 | 32 | 36) && !arithmetic_ink(ink) {
            lv_fail(values, c"unsupported mutable image ink".as_ptr());
            return;
        }
        let mut image: wc_image_t = zeroed();
        image.width = (*mutable).width;
        image.height = (*mutable).height;
        image.depth = (*mutable).depth;
        image.pixels = (*mutable).pixels;
        image.follow_alpha = (*mutable).use_alpha;
        image.force_opaque = !(*mutable).use_alpha;
        if !(*mutable).use_alpha && !dg_ink_whole_rect_v(d85, ink) && ink != 36 {
            image.coverage = dg_image_matte(d, mutable);
            if image.coverage.is_null() {
                return;
            }
        }
        if image.force_opaque {
            image.cover_l = 0;
            image.cover_t = 0;
            image.cover_r = image.width;
            image.cover_b = image.height;
        } else {
            wc_image_coverage(&mut image);
        }
        let mut masked_pixels: *mut u32 = ptr::null_mut();
        if ink == 9 {
            let mask = dg_member(d, (*m).id + 1);
            if !mask.is_null() && (*mask).type_ == 1 && wc_mask_pair(d, m, mask) {
                let bytes = (image.width as usize) * (image.height as usize) * size_of::<u32>();
                masked_pixels = c_malloc(bytes) as *mut u32;
                if masked_pixels.is_null() {
                    lv_fail(values, c"mutable mask allocation".as_ptr());
                    return;
                }
                ptr::copy_nonoverlapping(image.pixels as *const u8, masked_pixels as *mut u8, bytes);
                image.pixels = masked_pixels;
                image.force_opaque = false;
                image.coverage = ptr::null();
                let mut source = *m;
                source.width = image.width as u16;
                source.height = image.height as u16;
                source.reg_x = (*mutable).reg_x as i16;
                source.reg_y = (*mutable).reg_y as i16;
                wc_apply_mask(c, d, &source, mask, &mut image);
            }
        }
        let draw_ink = if ((*m).source_xtra == 1 || (*m).source_xtra == 2) && (*s).value.ink == 36 {
            0
        } else {
            u32::from((*s).value.ink)
        };
        draw_bitmap(c, d, s, &image, l, t, r, b, draw_ink, opacity, ox, oy);
        c_free(masked_pixels as *mut u8);
        return;
    }
    if !m.is_null() && matches!((*m).type_, 1 | 5 | 12) {
        let ink = u32::from((*s).value.ink);
        if !matches!(ink, 0 | 8 | 36)
            && !(modern && (ink == 32 || arithmetic_ink(ink)))
            && !(d10 && ink == 9)
        {
            lv_fail(values, c"unsupported native bitmap ink".as_ptr());
            return;
        }
        let width = u32::from((*m).width);
        let height = u32::from((*m).height);
        let mut decode_ink = if ink == 0 && dg_blended_copy_matte_v(d85, opacity) {
            8
        } else {
            ink
        };
        let alpha_xtra_ink36 = ((*m).source_xtra == 1 || (*m).source_xtra == 2) && ink == 36;
        if modern && ink == 36 && (*m).type_ != 12 {
            decode_ink = if alpha_xtra_ink36 { 8 } else { 0 };
        } else if alpha_xtra_ink36 {
            decode_ink = 8;
        }
        if d10 && ink == 9 {
            decode_ink = 8;
        }
        let mut image: *const wc_image_t;
        let mut cropped_pose: wc_image_t;
        if (*c).width > 640 || (*c).height > 480 {
            image = wc_image(
                c,
                values,
                (*m).asset,
                if pose { 0 } else { width },
                if pose { 0 } else { height },
                decode_ink,
            );
            if image.is_null() {
                return;
            }
            if pose
                && ((*image).width != width || (*image).height != height)
                && width != 0
                && height != 0
            {
                cropped_pose = *image;
                cropped_pose.source_width = width;
                cropped_pose.source_height = height;
                cropped_pose.source_x = i32::from((*m).reg_x) - (*image).reg_x;
                cropped_pose.source_y = i32::from((*m).reg_y) - (*image).reg_y;
                image = &cropped_pose;
            }
        } else {
            image = wc_image(c, values, (*m).asset, width, height, decode_ink);
            if image.is_null() {
                return;
            }
        }
        if ink == 0 && (*image).depth == 1 && dg_blended_copy_matte_v(d85, opacity) {
            opacity = 100;
            image = wc_image(c, values, (*m).asset, (*image).width, (*image).height, 0);
            if image.is_null() {
                return;
            }
        }
        let mut masked: wc_image_t = zeroed();
        if d10 && ink == 9 {
            let mask = dg_member(d, (*m).id + 1);
            if !mask.is_null() && (*mask).type_ == 1 && wc_mask_pair(d, m, mask) {
                image = wc_masked_image(c, d, m, mask, image, &mut masked);
                if image.is_null() {
                    return;
                }
            }
        }
        draw_bitmap(
            c,
            d,
            s,
            image,
            l,
            t,
            r,
            b,
            if alpha_xtra_ink36 { 0 } else { ink },
            opacity,
            ox,
            oy,
        );
        if d10 {
            c_free(masked.pixels as *mut u8);
            if (*m).flash_field_count != 0 {
                draw_flash_overlays(c, d, i, s, m, ox, oy, ptr::null(), false);
            }
        }
    } else if modern && !m.is_null() && dg_button_kind(m) != 0 {
        wc_gpu_prepare_cpu(c, l, t, r, b);
        wc_draw_native_button(c, d, m, opacity * 255 / 100, l, t, r, b);
    } else if !m.is_null() && ((*m).type_ == 3 || (*m).type_ == 7) {
        if dg_p_cap_text_box(&(*d).profile) {
            wc_draw_text_box(
                c,
                d,
                m,
                u32::from((*s).value.ink) & 63,
                opacity * 255 / 100,
                l,
                t,
                r,
                b,
            );
        }
        let mut text = (*m).text;
        let mut color = indexed_color(d, u32::from((*s).value.fore));
        let mut authored: wc_text_style_t = zeroed();
        let mut scroll: c_int = 0;
        let style = wc_member_text_style(d, m, &mut authored, &mut scroll);
        if (*values).failed {
            return;
        }
        if modern {
            if !(*m).text_style.is_null() {
                color = opaque_rgb((*(*m).text_style).color);
            } else {
                color = sprite_color(d, s, false);
            }
        }
        for j in 0..(*d).field_count as usize {
            if (*d).field_members[j] == (*m).id {
                text = lv_cstr(values, (*values).roots[DG_FIELD_TEXT_ROOT as usize + j]);
                if modern && (*d).field_text_changed[j] && !(*m).text_insert_style.is_null() {
                    color = opaque_rgb((*(*m).text_insert_style).color);
                }
                let field_color = (*values).roots[DG_FIELD_COLOR_ROOT as usize + j];
                if lv_type(field_color) != LV_VOID {
                    let value = lv_integer(values, field_color) as u32;
                    color = if lv_type(field_color) == LV_COLOR || value > 255 {
                        opaque_rgb(value)
                    } else {
                        indexed_color(d, value)
                    };
                }
            }
        }
        let mut runs = [wc_text_run_t { offset: 0, rgb: 0 }; 254];
        let mut run_count = 0u32;
        if d85 {
            let extra = wc_member_color_runs(d, m, text);
            if !extra.is_null() {
                while run_count < u32::from((*extra).run_count) && run_count < 254 {
                    let r_entry = *(*extra).runs.add(run_count as usize);
                    runs[run_count as usize] = wc_text_run_t {
                        offset: r_entry.offset,
                        rgb: opaque_rgb(r_entry.rgb) & 0xffffff,
                    };
                    run_count += 1;
                }
            }
        }
        let mut format_count = 0u32;
        let formats = if modern {
            wc_member_text_formats(d, m, text, style, &mut format_count)
        } else {
            ptr::null()
        };
        if !formats.is_null() {
            if !wc_draw_formatted_text(
                c,
                text,
                formats,
                format_count,
                opacity * 255 / 100,
                l,
                t,
                r,
                b,
                scroll,
            ) {
                lv_fail(
                    (*d).values,
                    c"formatted text rasterization service unavailable or failed".as_ptr(),
                );
            }
        } else if !wc_draw_text(
            c,
            text,
            style,
            color & 0xffffff,
            opacity * 255 / 100,
            l,
            t,
            r,
            b,
            runs.as_ptr(),
            run_count,
            scroll,
        ) {
            lv_fail(
                (*d).values,
                c"text rasterization failed: font, allocation or dimensions".as_ptr(),
            );
        }
        if modern {
            wc_draw_text_selection(
                c,
                d,
                m,
                text,
                style,
                scroll,
                opacity * 255 / 100,
                l,
                t,
                r,
                b,
            );
        }
    } else if (!m.is_null() && (*m).type_ == 8) || (*s).value.type_ < 16 {
        let thickness = u32::from((*s).value.thickness) & 15;
        let line = if thickness != 0 { thickness - 1 } else { 0 };
        if !m.is_null() && (*m).filled == 0 && line == 0 {
            return;
        }
        let foreground = if modern {
            sprite_color(d, s, false)
        } else {
            indexed_color(d, u32::from((*s).value.fore))
        };
        let background = if modern {
            sprite_color(d, s, true)
        } else {
            indexed_color(d, u32::from((*s).value.back))
        };
        let rgb555_fg = dg_p_d7(&(*d).profile) || d85;
        let kind = crate::director::core::dg_member_shape_kind(d, m);
        let pattern = dg_member_pattern(d, m);
        let filled = m.is_null() || (*m).filled != 0;
        let mut tile: *const wc_image_t = ptr::null();
        let texture = dg_shape_texture(d, m, pattern);
        if !texture.is_null() && *texture != 0 {
            tile = wc_image(c, values, texture, 0, 0, 0);
        }
        if pattern > 56 && tile.is_null() {
            lv_fail(values, c"missing shape texture pattern asset".as_ptr());
            return;
        }
        let mut transformed = false;
        let mut shape_quad = [0.0f32; 8];
        let mut shape_width = r - l;
        let mut shape_height = b - t;
        if modern {
            transformed = (*s).value.rotation != 0
                || (*s).value.skew != 0
                || (*s).flip_h
                || (*s).flip_v
                || (*s).custom_quad;
            if transformed {
                let mut flat = *s;
                flat.value.rotation = 0;
                flat.value.skew = 0;
                flat.flip_h = false;
                flat.flip_v = false;
                flat.custom_quad = false;
                let mut fl = 0;
                let mut ft = 0;
                let mut fr = 0;
                let mut fb = 0;
                dg_sprite_bounds(d, &flat, &mut fl, &mut ft, &mut fr, &mut fb);
                shape_width = fr - fl;
                shape_height = fb - ft;
                dg_sprite_quad(d, s, shape_quad.as_mut_ptr());
                let mut point = 0usize;
                while point < 8 {
                    shape_quad[point] += ox as f32;
                    shape_quad[point + 1] += oy as f32;
                    point += 2;
                }
            }
        }
        if (*c).gpu_scene_open
            && (*c).target.is_null()
            && !transformed
            && tile.is_null()
            && kind == 1
            && (filled || line != 0)
            && pattern <= 1
        {
            let mut fdx = 0;
            let mut fdy = 0;
            let mut gl = l;
            let mut gt = t;
            let mut gr = r;
            let mut gb = b;
            let film_ok = !d10
                || (*c).film_transform_count == 0
                || wc_film_separable_rect(
                    c, l, t, r, b, &mut fdx, &mut fdy, &mut gl, &mut gt, &mut gr, &mut gb,
                );
            if film_ok {
                if !d10 || (*c).film_transform_count == 0 {
                    wc_clip_rect(c, &mut gl, &mut gt, &mut gr, &mut gb);
                }
                let shape_ink = u32::from((*s).value.ink);
                if !dg_shape_ink_visible_v(d85, true, shape_ink, opacity, foreground, background) {
                    return;
                }
                if gr <= gl || gb <= gt {
                    return;
                }
                let solid_ink = opacity >= 100
                    && matches!(shape_ink, 0 | 1 | 3 | 4 | 8 | 9 | 32 | 36 | 40 | 41);
                if (solid_ink && (*c).gpu.clear_rect.is_some())
                    || (opacity < 100 && (*c).gpu.draw_bitmap.is_some())
                {
                    let mut rects = [[0i32; 4]; 4];
                    let mut rect_count = 0usize;
                    let sl = l + fdx;
                    let st = t + fdy;
                    let sr = r + fdx;
                    let sb = b + fdy;
                    if filled || (line * 2) as i32 >= sr - sl || (line * 2) as i32 >= sb - st {
                        rects[0] = [gl, gt, gr, gb];
                        rect_count = 1;
                    } else {
                        let ln = line as i32;
                        let cand = [
                            [sl, st, sr, st + ln],
                            [sl, sb - ln, sr, sb],
                            [sl, st + ln, sl + ln, sb - ln],
                            [sr - ln, st + ln, sr, sb - ln],
                        ];
                        for rc in &cand {
                            let rl = rc[0].max(gl);
                            let rt = rc[1].max(gt);
                            let rr = rc[2].min(gr);
                            let rb = rc[3].min(gb);
                            if rr > rl && rb > rt {
                                rects[rect_count] = [rl, rt, rr, rb];
                                rect_count += 1;
                            }
                        }
                    }
                    if rect_count == 0 {
                        return;
                    }
                    if solid_ink {
                        let solid = 0xff00_0000
                            | dg_shape_ink_channel_v(
                                d85,
                                rgb555_fg,
                                true,
                                0,
                                shape_ink,
                                100,
                                foreground & 255,
                                background & 255,
                            )
                            | (dg_shape_ink_channel_v(
                                d85,
                                rgb555_fg,
                                true,
                                0,
                                shape_ink,
                                100,
                                (foreground >> 8) & 255,
                                (background >> 8) & 255,
                            ) << 8)
                            | (dg_shape_ink_channel_v(
                                d85,
                                rgb555_fg,
                                true,
                                0,
                                shape_ink,
                                100,
                                (foreground >> 16) & 255,
                                (background >> 16) & 255,
                            ) << 16);
                        for rc in &rects[..rect_count] {
                            fill(c, rc[0], rc[1], rc[2], rc[3], solid);
                        }
                        return;
                    }
                    let mut src_r = foreground & 255;
                    let mut src_g = (foreground >> 8) & 255;
                    let mut src_b = (foreground >> 16) & 255;
                    if shape_ink == 40 || shape_ink == 41 {
                        src_r = 0;
                        src_g = 0;
                        src_b = 0;
                    } else if d85 {
                        src_r = dg_ink_colorize_channel(src_r, foreground & 255, background & 255);
                        src_g = dg_ink_colorize_channel(
                            src_g,
                            (foreground >> 8) & 255,
                            (background >> 8) & 255,
                        );
                        src_b = dg_ink_colorize_channel(
                            src_b,
                            (foreground >> 16) & 255,
                            (background >> 16) & 255,
                        );
                    }
                    let solid = 0xff00_0000 | src_r | (src_g << 8) | (src_b << 16);
                    wc_gpu_flush_cpu(c);
                    let gpu_draw = (*c).gpu.draw_bitmap.unwrap();
                    let mut all_ok = true;
                    for rc in &rects[..rect_count] {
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
                            dst_l: rc[0],
                            dst_t: rc[1],
                            dst_r: rc[2],
                            dst_b: rc[3],
                            clip_l: rc[0],
                            clip_t: rc[1],
                            clip_r: rc[2],
                            clip_b: rc[3],
                            ink: 0,
                            opacity,
                            fore_rgb: 0,
                            back_rgb: 0xffffff,
                            ink36_key_rgb: 0,
                            ink36_fore_rgb: 0,
                            depth: 0,
                            d85,
                            force_opaque: true,
                            is_ink36: false,
                            colorize: false,
                            flip_h: false,
                            flip_v: false,
                            has_quad: false,
                            quad: [0.0; 8],
                        };
                        if !gpu_draw((*c).gpu.ctx, &cmd) {
                            all_ok = false;
                            break;
                        }
                    }
                    if all_ok {
                        return;
                    }
                }
            }
        }
        let shape_ink = u32::from((*s).value.ink);
        let reverse_line = crate::director::core::dg_member_line_direction(d, m) == 6;
        if !transformed && tile.is_null() && pattern <= 1 && (!d10 || (*c).film_transform_count == 0)
        {
            if !dg_shape_ink_visible_v(d85, true, shape_ink, opacity, foreground, background) {
                return;
            }
            wc_gpu_prepare_cpu(c, l, t, r, b);
            let mut channels = [[0u32; 256]; 3];
            for component in 0..3u32 {
                for value in 0..256u32 {
                    channels[component as usize][value as usize] = dg_shape_ink_channel_v(
                        d85,
                        rgb555_fg,
                        true,
                        value,
                        shape_ink,
                        opacity,
                        (foreground >> (component * 8)) & 255,
                        (background >> (component * 8)) & 255,
                    ) << (component * 8);
                }
            }
            let sy0 = t.max((*c).clip_t);
            let sy1 = b.min((*c).clip_b);
            let tgt = target(c);
            let cw = (*c).width as usize;
            for y in sy0..sy1 {
                let mut spans = [0i32; 4];
                let count = dg_shape_spans(
                    kind,
                    r - l,
                    b - t,
                    y - t,
                    line,
                    filled,
                    reverse_line,
                    spans.as_mut_ptr(),
                );
                for span in 0..count as usize {
                    let left = (l + spans[span * 2]).max((*c).clip_l);
                    let right = (l + spans[span * 2 + 1]).min((*c).clip_r);
                    for x in left..right {
                        let pixel = tgt.add((y as usize) * cw + (x as usize));
                        let old = *pixel;
                        *pixel = if (old >> 24) == 255 {
                            0xff00_0000
                                | channels[0][(old & 255) as usize]
                                | channels[1][((old >> 8) & 255) as usize]
                                | channels[2][((old >> 16) & 255) as usize]
                        } else {
                            dg_rgba_shape_v(
                                d85, rgb555_fg, old, 0, false, true, shape_ink, opacity,
                                foreground, background,
                            )
                        };
                    }
                }
            }
            return;
        }
        let mut shape_l = l;
        let mut shape_t = t;
        let mut shape_r = r;
        let mut shape_b = b;
        if d10 {
            film_destination_bounds(c, &mut shape_l, &mut shape_t, &mut shape_r, &mut shape_b);
        } else {
            wc_clip_rect(c, &mut shape_l, &mut shape_t, &mut shape_r, &mut shape_b);
        }
        wc_gpu_prepare_cpu(c, shape_l, shape_t, shape_r, shape_b);
        let mapped_shape = transformed || (d10 && (*c).film_transform_count != 0);
        let shape_quad_uv = if transformed {
            QuadUv::new(&shape_quad)
        } else {
            QuadUv::new(&[0.0; 8])
        };
        let tgt = target(c);
        let cw = (*c).width as usize;
        for y in shape_t..shape_b {
            let mut spans = [shape_l - l, shape_r - l, 0, 0];
            let mut stroke_spans = [0i32; 4];
            let mut stroke_n = 0u32;
            let n = if mapped_shape {
                1
            } else {
                if filled && line != 0 {
                    stroke_n = dg_shape_spans(
                        kind,
                        shape_width,
                        shape_height,
                        y - t,
                        line,
                        false,
                        reverse_line,
                        stroke_spans.as_mut_ptr(),
                    );
                }
                dg_shape_spans(
                    kind,
                    r - l,
                    b - t,
                    y - t,
                    line,
                    filled,
                    reverse_line,
                    spans.as_mut_ptr(),
                )
            };
            for k in 0..n as usize {
                let left = (l + spans[k * 2]).max((*c).clip_l);
                let right = (l + spans[k * 2 + 1]).min((*c).clip_r);
                for x in left..right {
                    let mut shape_x = x - l;
                    let mut shape_y = y - t;
                    let mut sample_x = x as f32 + 0.5;
                    let mut sample_y = y as f32 + 0.5;
                    if d10 && (*c).film_transform_count != 0 {
                        let mut lx = 0.0f32;
                        let mut ly = 0.0f32;
                        if !dg_film_transform_point(
                            (*c).film_transform.as_ptr(),
                            (*c).film_transform_count,
                            sample_x,
                            sample_y,
                            &mut lx,
                            &mut ly,
                        ) {
                            continue;
                        }
                        sample_x = lx;
                        sample_y = ly;
                        if !transformed {
                            if sample_x < l as f32
                                || sample_y < t as f32
                                || sample_x >= r as f32
                                || sample_y >= b as f32
                            {
                                continue;
                            }
                            shape_x = (sample_x - l as f32) as i32;
                            shape_y = (sample_y - t as f32) as i32;
                            if !dg_shape_contains(
                                kind,
                                shape_width,
                                shape_height,
                                shape_x,
                                shape_y,
                                line,
                                filled,
                                reverse_line,
                            ) {
                                continue;
                            }
                        }
                    }
                    if transformed {
                        let Some((mut u, mut v)) = shape_quad_uv.eval(sample_x, sample_y) else {
                            continue;
                        };
                        if modern && (*s).custom_quad {
                            if (*s).flip_h {
                                u = 1.0 - u;
                            }
                            if (*s).flip_v {
                                v = 1.0 - v;
                            }
                        }
                        let mut sx = (u * shape_width as f32) as i32;
                        let mut sy = (v * shape_height as f32) as i32;
                        if sx >= shape_width {
                            sx = shape_width - 1;
                        }
                        if sy >= shape_height {
                            sy = shape_height - 1;
                        }
                        shape_x = sx;
                        shape_y = sy;
                        if !dg_shape_contains(
                            kind,
                            shape_width,
                            shape_height,
                            sx,
                            sy,
                            line,
                            filled,
                            reverse_line,
                        ) {
                            continue;
                        }
                    }
                    let stage_x = (sample_x.floor() as i32) - ox;
                    let stage_y = (sample_y.floor() as i32) - oy;
                    let stroke = if filled && line != 0 {
                        if !mapped_shape {
                            (stroke_n >= 1 && shape_x >= stroke_spans[0] && shape_x < stroke_spans[1])
                                || (stroke_n >= 2
                                    && shape_x >= stroke_spans[2]
                                    && shape_x < stroke_spans[3])
                        } else {
                            dg_shape_contains(
                                kind,
                                shape_width,
                                shape_height,
                                shape_x,
                                shape_y,
                                line,
                                false,
                                reverse_line,
                            )
                        }
                    } else {
                        false
                    };
                    let bit = stroke || dg_shape_pattern(pattern, stage_x, stage_y);
                    let use_tile = !tile.is_null() && !stroke;
                    let mut sample = 0u32;
                    if use_tile {
                        let tw = (*tile).width as i32;
                        let th = (*tile).height as i32;
                        let tx = stage_x.rem_euclid(tw) as u32;
                        let ty = stage_y.rem_euclid(th) as u32;
                        sample = *(*tile)
                            .pixels
                            .add((ty as usize) * ((*tile).width as usize) + (tx as usize));
                        if (*tile).palette_brush {
                            let palette = dg_stage_palette(d);
                            if palette.is_null() {
                                lv_fail(values, c"shape texture has no active palette".as_ptr());
                                return;
                            }
                            sample = opaque_rgb(*palette.add((sample & 255) as usize));
                        }
                        if (sample >> 24) == 0
                            || (shape_ink == 36 && (sample & 0xffffff) == (background & 0xffffff))
                        {
                            continue;
                        }
                    } else if !dg_shape_ink_visible_v(
                        d85, bit, shape_ink, opacity, foreground, background,
                    ) {
                        continue;
                    }
                    let destination = tgt.add((y as usize) * cw + (x as usize));
                    *destination = dg_rgba_shape_v(
                        d85,
                        rgb555_fg,
                        *destination,
                        sample,
                        use_tile,
                        bit,
                        shape_ink,
                        opacity,
                        foreground,
                        background,
                    );
                }
            }
        }
    } else if !m.is_null() {
        let mut msg = String::new();
        let _ = write!(msg, "unsupported visible cast type {}", (*m).type_);
        let mut buf = [0 as c_char; 64];
        write_c_buf(&mut buf, msg.as_bytes());
        lv_fail(values, buf.as_ptr());
    }
}

unsafe fn draw_scene(c: *mut wc_t, d: *mut dg_runtime_t, ox: i32, oy: i32, retained: bool) {
    let d10 = dg_p_d10(&(*d).profile);
    let modern = dg_p_modern(&(*d).profile);
    let stage = dg_stage_image(d);
    if !stage.is_null() {
        let dx = ox;
        let dy = oy;
        let tgt = target(c);
        let cw = (*c).width;
        let ch = (*c).height;
        let bg = opaque_rgb((*d).stage_color);
        for y in 0..ch {
            for x in 0..cw {
                let sx = x as i32 - dx;
                let sy = y as i32 - dy;
                *tgt.add((y as usize) * (cw as usize) + (x as usize)) =
                    if sx >= 0 && sx < cw as i32 && sy >= 0 && sy < ch as i32 {
                        let py = ((sy as u32) * (*stage).height / ch) as usize;
                        let px = ((sx as u32) * (*stage).width / cw) as usize;
                        *(*stage).pixels.add(py * ((*stage).width as usize) + px) | 0xff00_0000
                    } else {
                        bg
                    };
            }
        }
        return;
    }
    let values = (*d).values;
    let mut order: *const u16 = ptr::null();
    let work_channel = (*c).work_channel;
    let count = dg_draw_order(d, &mut order);
    let mut first = 0u32;
    let mut prefix_end = 0u32;
    let full_clip = (*c).clip_l == 0
        && (*c).clip_t == 0
        && (*c).clip_r == (*c).width as i32
        && (*c).clip_b == (*c).height as i32;
    let mut prefix = WcFilmKey::default();
    let use_prefix = d10
        && retained
        && ox == 0
        && oy == 0
        && (*c).target.is_null()
        && !(*c).gpu_scene_open
        && (full_clip || (*c).prefix_builds != 0);
    if use_prefix {
        prefix = prefix_key(c, d, order, count, &mut prefix_end);
    }
    let cached = if prefix.valid {
        wc_plane_find(c, 3, prefix.data as *const c_void, prefix.count)
    } else {
        ptr::null()
    };
    if !cached.is_null() {
        if full_clip {
            ptr::copy_nonoverlapping(
                (*cached).pixels as *const u8,
                target(c) as *mut u8,
                wc_stage_bytes(c),
            );
        } else if (*c).clip_r > (*c).clip_l {
            let row_pixels = ((*c).clip_r - (*c).clip_l) as usize;
            let tgt = target(c);
            let cw = (*c).width as usize;
            for y in (*c).clip_t..(*c).clip_b {
                let off = (y as usize) * cw + ((*c).clip_l as usize);
                ptr::copy_nonoverlapping((*cached).pixels.add(off), tgt.add(off), row_pixels);
            }
        }
        (*c).prefix_hits += 1;
        first = prefix_end;
    } else {
        fill(
            c,
            (*c).clip_l,
            (*c).clip_t,
            (*c).clip_r,
            (*c).clip_b,
            if modern {
                opaque_rgb((*d).stage_color)
            } else {
                0xffffffff
            },
        );
    }
    for direct in 0..2u32 {
        let mut draw = if direct != 0 { 0 } else { first };
        while draw < count && !(*values).failed {
            let i = u32::from(*order.add(draw as usize));
            if d10 {
                let member = dg_member(d, (*d).sprites[i as usize].value.member);
                if (!member.is_null() && (*member).flash_direct_to_stage != 0) != (direct != 0) {
                    draw += 1;
                    continue;
                }
            } else if direct != 0 {
                draw += 1;
                continue;
            }
            for pass in 0..=(*d).trail_count {
                if pass < (*d).trail_count && (*d).trails[pass as usize].channel != i {
                    continue;
                }
                let s: *const dg_sprite_t = if pass < (*d).trail_count {
                    &(*d).trails[pass as usize].sprite
                } else {
                    &(*d).sprites[i as usize]
                };
                (*c).work_channel = i;
                draw_sprite(c, d, i, s, ox, oy);
            }
            if d10
                && full_clip
                && direct == 0
                && cached.is_null()
                && prefix.valid
                && draw + 1 == prefix_end
                && !(*values).failed
            {
                prefix_capture(c, &prefix, target(c));
            }
            draw += 1;
        }
    }
    c_free(prefix.data);
    (*c).work_channel = work_channel;
}

unsafe fn draw_full_stage(c: *mut wc_t, d: *mut dg_runtime_t, dialog: bool, window: bool, alert: bool) {
    if dialog {
        draw_dialog(c, d);
    } else {
        draw_scene(c, d, 0, 0, true);
    }
    wc_gpu_flush_cpu(c);
    if window {
        draw_window(c, d);
    }
    if alert && !(*(*d).values).failed {
        fill(c, 48, 180, 592, 290, 0xffffffff);
        if !wc_draw_text(
            c, (*d).alert_text.as_ptr(), ptr::null(), 0, 255, 64, 201, 574, 281, ptr::null(), 0, 0,
        ) {
            lv_fail((*d).values, c"alert text rasterization failed".as_ptr());
        }
        wc_gpu_flush_cpu(c);
    }
}

// A D5 dialog replaces only the central 416x240 area. The suspended
// movie remains visible around it, including under the pointer.
unsafe fn draw_dialog(c: *mut wc_t, d: *mut dg_runtime_t) {
    draw_scene(c, (*d).suspended_stage as *mut dg_runtime_t, 0, 0, false);
    if (*c).gpu_scene_open {
        wc_gpu_flush_cpu(c);
        (*c).clip_l = 112;
        (*c).clip_t = 100;
        (*c).clip_r = 528.min((*c).width as i32);
        (*c).clip_b = 340.min((*c).height as i32);
        if (*c).clip_r > 112 && (*c).clip_b > 100 {
            draw_scene(c, d, 112, 100, false);
            wc_gpu_flush_cpu(c);
        }
        (*c).clip_l = 0;
        (*c).clip_t = 0;
        (*c).clip_r = (*c).width as i32;
        (*c).clip_b = (*c).height as i32;
    } else {
        let w = (*c).width as usize;
        let h = (*c).height as usize;
        let mut plane = vec![0u32; w * h];
        let previous = (*c).target;
        (*c).target = plane.as_mut_ptr();
        draw_scene(c, d, 112, 100, false);
        (*c).target = previous;
        for y in 100..340.min(h) {
            if w > 112 {
                let start = y * w + 112;
                ptr::copy_nonoverlapping(plane.as_ptr().add(start), target(c).add(start), w.min(528) - 112);
            }
        }
    }
}

// Movie windows own their own stage and interpreter. Compose the child on
// its plane and replace just the clipped window in the parent's scene.
unsafe fn draw_window(c: *mut wc_t, d: *mut dg_runtime_t) {
    let plane = c_malloc(wc_stage_bytes(c)) as *mut u32;
    if plane.is_null() {
        lv_fail((*d).values, c"window framebuffer allocation failed".as_ptr());
        return;
    }
    let child = dg_window_begin(d);
    if !child.is_null() {
        let previous = (*c).target;
        let parent_gpu = (*c).gpu_scene_open;
        (*c).gpu_scene_open = false;
        (*c).target = plane;
        draw_scene(c, child, 0, 0, false);
        (*c).target = previous;
        (*c).gpu_scene_open = parent_gpu;
        dg_window_end(d);
        let [left, top, right, bottom] = (*d).window_rect;
        let width = (*c).width as i32;
        let height = (*c).height as i32;
        let l = left.max(0);
        let t = top.max(0);
        let r = right.min(width).min(left.saturating_add(width));
        let b = bottom.min(height).min(top.saturating_add(height));
        if r > l && b > t {
            let stride = width as usize;
            let tgt = target(c);
            for y in t..b {
                ptr::copy_nonoverlapping(
                    plane.add((y - top) as usize * stride + (l - left) as usize),
                    tgt.add(y as usize * stride + l as usize),
                    (r - l) as usize,
                );
            }
            if (*c).gpu_scene_open && let Some(upload) = (*c).gpu.upload_rect {
                upload((*c).gpu.ctx, tgt, (*c).width, l, t, r, b);
            }
        }
    }
    c_free(plane as *mut u8);
}

// ---------------------------------------------------------------------------
// Stage snapshot and top-level render
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_capture_stage(c: *mut wc_t, member: u32) {
    let stage_bytes = wc_stage_bytes(c);
    if (*c).stage_snapshot.pixels.is_null()
        || (*c).stage_snapshot.width != (*c).width
        || (*c).stage_snapshot.height != (*c).height
    {
        c_free((*c).stage_snapshot.pixels as *mut u8);
        (*c).stage_snapshot.pixels = c_malloc(stage_bytes) as *mut u32;
        if (*c).stage_snapshot.pixels.is_null() {
            return;
        }
        (*c).stage_snapshot.bytes = stage_bytes;
        (*c).stage_snapshot.width = (*c).width;
        (*c).stage_snapshot.height = (*c).height;
        (*c).stage_snapshot.cover_l = 0;
        (*c).stage_snapshot.cover_t = 0;
        (*c).stage_snapshot.cover_r = (*c).width;
        (*c).stage_snapshot.cover_b = (*c).height;
    }
    if (*c).drawn {
        wc_gpu_materialize_scene(c);
        ptr::copy_nonoverlapping(
            (*c).scene.as_ptr() as *const u8,
            (*c).stage_snapshot.pixels as *mut u8,
            stage_bytes,
        );
    } else {
        ptr::write_bytes((*c).stage_snapshot.pixels as *mut u8, 255, stage_bytes);
    }
    let count = ((*c).width as usize) * ((*c).height as usize);
    for i in 0..count {
        *(*c).stage_snapshot.pixels.add(i) |= 0xff00_0000;
    }
    (*c).snapshot_member = member;
}

/// Render a movie window's own framebuffer, even when it is hidden. Use
/// a separate compositor so the active stage and GPU scene remain intact.
pub(super) unsafe fn wc_read_window(
    parent: *mut wc_t,
    child: *mut dg_runtime_t,
    out: *mut dg_pixel_image_t,
) -> bool {
    unsafe {
        let root = (*child).window_parent;
        let [left, top, right, bottom] = (*root).window_rect;
        let width = right.saturating_sub(left) as u32;
        let height = bottom.saturating_sub(top) as u32;
        if width == 0 || height == 0 || width > WC_MAX_WIDTH || height > WC_MAX_HEIGHT {
            return false;
        }
        let comp = crate::c_alloc::c_calloc(1, core::mem::size_of::<wc_t>()).cast::<wc_t>();
        if comp.is_null() {
            return false;
        }
        wc_init_stage(comp, (*parent).host, (*parent).image_budget, width, height);
        wc_render(comp, child, -1, -1, false, (*parent).externals);
        let count = width as usize * height as usize;
        let pixels = if (*(*child).values).failed {
            ptr::null_mut()
        } else {
            c_malloc(count * core::mem::size_of::<u32>()).cast::<u32>()
        };
        if !pixels.is_null() {
            ptr::copy_nonoverlapping((*comp).scene.as_ptr(), pixels, count);
            *out = dg_pixel_image_t {
                pixels, width, height, depth: 32, reg_x: 0, reg_y: 0,
                use_alpha: false, grayscale: false,
            };
            crate::diagnostics::feature(|| {
                let name = crate::diagnostics::name((*(*(*child).movie).code).name);
                format!("window-picture/{name}")
            });
        }
        wc_release(comp);
        c_free(comp.cast::<u8>());
        !pixels.is_null()
    }
}

unsafe fn restore_cursor_rect(c: *mut wc_t) {
    if !(*c).cursor_rect_valid {
        return;
    }
    let l = (*c).cursor_rect[0];
    let t = (*c).cursor_rect[1];
    let r = (*c).cursor_rect[2];
    let b = (*c).cursor_rect[3];
    if r > l && b > t {
        dirty_add(c, l, t, r, b);
        let row_pixels = (r - l) as usize;
        let cw = (*c).width as usize;
        for y in t..b {
            let off = (y as usize) * cw + (l as usize);
            ptr::copy_nonoverlapping(
                (*c).scene.as_ptr().add(off),
                (*c).pixels.as_mut_ptr().add(off),
                row_pixels,
            );
        }
    }
    (*c).cursor_rect_valid = false;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wc_render(
    c: *mut wc_t,
    d: *mut dg_runtime_t,
    pointer_x: c_int,
    pointer_y: c_int,
    pointer_shown: bool,
    mut externals: c_uint,
) -> bool {
    let modern = dg_p_modern(&(*d).profile);
    let d5 = dg_p_d5(&(*d).profile);
    let d10 = dg_p_d10(&(*d).profile);
    let stage_bytes = wc_stage_bytes(c);
    let cursor = dg_cursor_current(d);
    dg_update_stage(d);
    // Closing a D5 dialog restores the parent's serial. A later dialog
    // can reuse that number after we have freed its predecessor's planes.
    let transition_new = (*d).transition_active
        && ((*c).transition_previous.is_null()
            || (*c).transition_serial != (*d).transition_serial
            || !ptr::eq((*c).owner, d));
    let transition_changed = transition_new
        || (!(*c).transition_previous.is_null()
            && (!(*d).transition_active || (*c).transition_tick != (*d).ticks));
    if transition_new {
        c_free((*c).transition_previous as *mut u8);
        c_free((*c).transition_next as *mut u8);
        (*c).transition_previous = c_malloc(stage_bytes) as *mut u32;
        (*c).transition_next = c_malloc(stage_bytes) as *mut u32;
        if (*c).transition_previous.is_null() || (*c).transition_next.is_null() {
            c_free((*c).transition_previous as *mut u8);
            c_free((*c).transition_next as *mut u8);
            (*c).transition_previous = ptr::null_mut();
            (*c).transition_next = ptr::null_mut();
            lv_fail((*d).values, c"transition snapshot allocation failed".as_ptr());
        } else if (*c).drawn && ptr::eq((*c).owner, d) {
            wc_gpu_materialize_scene(c);
            ptr::copy_nonoverlapping(
                (*c).scene.as_ptr() as *const u8,
                (*c).transition_previous as *mut u8,
                stage_bytes,
            );
        } else {
            ptr::write_bytes((*c).transition_previous as *mut u8, 255, stage_bytes);
        }
        (*c).transition_serial = (*d).transition_serial;
    }
    let background = if modern { (*d).stage_color } else { 0 };
    if d5 {
        externals = externals
            .wrapping_mul(31)
            .wrapping_add(u32::from((*d).ticks < (*d).alert_until));
        externals = externals
            .wrapping_mul(31)
            .wrapping_add(u32::from((*d).native_dialog));
    }
    let hold_prepare = modern
        && (*d).phase == 0
        && (*c).drawn
        && ptr::eq((*c).owner, d)
        && !(*d).transition_active
        && !(*(*d).values).failed
        && ((*d).transition_pending || (*d).event_cursor > 0 || (*(*d).values).depth > 0);
    // Transition frames live in CPU memory. Restore a real GPU scene on
    // completion even if the destination sits still for the next input.
    let resume_gpu = !(*d).transition_active
        && !(*c).transition_previous.is_null()
        && (*c).gpu.begin_scene.is_some();
    let same_scene = hold_prepare
        || (!resume_gpu
            && !(*c).cache_disabled
            && (*c).drawn
            && ptr::eq((*c).owner, d)
            && (*c).movie == (*d).movie
            && (*c).revision == (*d).visual_revision
            && (*c).background == background
            && (*c).externals == externals);
    crate::diagnostics::event(|| {
        format!(
            "scene {} {same_scene} {hold_prepare} {transition_changed}",
            (*d).visual_revision
        )
    });
    if !transition_changed
        && same_scene
        && dg_cursor_equal((*c).cursor, cursor)
        && (*c).pointer_shown == pointer_shown
        && (!pointer_shown || ((*c).pointer_x == pointer_x && (*c).pointer_y == pointer_y))
        && !(*(*d).values).failed
    {
        return false;
    }
    (*c).serial += 1;
    (*c).renders += 1;
    (*c).frame_pixels = 0;
    (*c).frame_inverse_pixels = 0;
    let work_loads = (*c).loads;
    let work_evictions = (*c).evictions;
    let work_pressure = (*c).pressure_evictions;
    let work_scenes = (*c).scene_renders;
    let same_movie = ptr::eq((*c).owner, d) && (*c).movie == (*d).movie;
    (*c).work.frames += 1;
    dirty_reset(c);
    if same_scene
        || (!(*c).transition_next.is_null() && !transition_new && (*d).transition_active)
    {
        if !(*d).transition_active && !(*c).gpu_has_scene {
            if (*c).drawn && (*c).pixels_synced {
                restore_cursor_rect(c);
            } else {
                ptr::copy_nonoverlapping(
                    (*c).scene.as_ptr() as *const u8,
                    target(c) as *mut u8,
                    stage_bytes,
                );
                (*c).pixels_synced = true;
                (*c).cursor_rect_valid = false;
                dirty_full(c);
            }
        }
    } else {
        (*c).scene_renders += 1;
        (*c).work.scene_frames += 1;
        (*c).clip_l = 0;
        (*c).clip_t = 0;
        (*c).clip_r = (*c).width as i32;
        (*c).clip_b = (*c).height as i32;
        let has_window = d10 && (*d).window_visible && !(*d).window_runtime.is_null();
        // Overlays and trails require full redraws. Their underlying
        // stages can still be composited on the GPU.
        let dialog = d5 && (*d).native_dialog && !(*d).suspended_stage.is_null();
        let alert = d5 && (*d).ticks < (*d).alert_until;
        let full_redraw = (*d).trail_count != 0 || has_window || dialog || alert;
        let can_composite = !(*c).cache_disabled
            && dg_stage_image(d).is_null()
            && (!dialog || dg_stage_image((*d).suspended_stage as *mut dg_runtime_t).is_null())
            && !(*d).transition_active;
        if can_composite && (!full_redraw || (*c).gpu.begin_scene.is_some()) {
            let mut order: *const u16 = ptr::null();
            let count = dg_draw_order(d, &mut order);
            let mut cur_count = 0u32;
            let mut scratch_ptr = (*c).damage_scratch as *mut WcSceneItem;
            let mut scratch_cap = (*c).damage_scratch_cap;
            let snap_ok = !full_redraw && damage_snapshot(
                c,
                d,
                order,
                count,
                &mut scratch_ptr,
                &mut cur_count,
                &mut scratch_cap,
            );
            (*c).damage_scratch = scratch_ptr as *mut wc_scene_item;
            (*c).damage_scratch_cap = scratch_cap;
            let pal = dg_stage_palette(d);
            let pal_same = (!pal.is_null()) == (*c).damage_has_palette
                && (pal.is_null()
                    || core::slice::from_raw_parts(pal, 256)
                        == core::slice::from_raw_parts(
                            ptr::addr_of!((*c).damage_palette) as *const u32,
                            256,
                        ));
            let mut rects = [WcRect::default(); WC_DAMAGE_RECTS];
            let mut rect_count = 0usize;
            let has_damage = snap_ok
                && !(*c).damage_disabled
                && (*c).damage_valid
                && (*c).drawn
                && ptr::eq((*c).owner, d)
                && (*c).movie == (*d).movie
                && (*c).background == background
                && (*c).externals == externals
                && pal_same
                && damage_diff(
                    c,
                    (*c).damage_items as *const WcSceneItem,
                    (*c).damage_item_count,
                    (*c).damage_scratch as *const WcSceneItem,
                    cur_count,
                    &mut rects,
                    &mut rect_count,
                );
            if let Some(begin_scene) = (*c).gpu.begin_scene
                && (!has_window || (*c).gpu.upload_rect.is_some())
                && begin_scene((*c).gpu.ctx, (*c).width, (*c).height)
            {
                (*c).gpu_scene_open = true;
                (*c).gpu_cpu_dirty = false;
                if has_damage && (*c).gpu_has_scene {
                    let mut area = 0u64;
                    for r in 0..rect_count {
                        if (*(*d).values).failed {
                            break;
                        }
                        (*c).clip_l = rects[r].l;
                        (*c).clip_t = rects[r].t;
                        (*c).clip_r = rects[r].r;
                        (*c).clip_b = rects[r].b;
                        draw_scene(c, d, 0, 0, true);
                        wc_gpu_flush_cpu(c);
                        area += damage_rect_area(rects[r]);
                    }
                    (*c).clip_l = 0;
                    (*c).clip_t = 0;
                    (*c).clip_r = (*c).width as i32;
                    (*c).clip_b = (*c).height as i32;
                    (*c).work.damage_frames += 1;
                    (*c).work.damage_pixels += area;
                } else {
                    draw_full_stage(c, d, dialog, has_window, alert);
                }
                if let Some(end_scene) = (*c).gpu.end_scene {
                    end_scene((*c).gpu.ctx);
                }
                (*c).gpu_scene_open = false;
                (*c).gpu_has_scene = true;
                (*c).cpu_scene_valid = false;
                (*c).pixels_synced = false;
                (*c).cursor_rect_valid = false;
            } else {
                if (*c).gpu_has_scene {
                    wc_gpu_materialize_scene(c);
                    (*c).gpu_has_scene = false;
                }
                if has_damage {
                    if (*c).pixels_synced {
                        restore_cursor_rect(c);
                    } else {
                        ptr::copy_nonoverlapping(
                            (*c).scene.as_ptr() as *const u8,
                            target(c) as *mut u8,
                            stage_bytes,
                        );
                        (*c).pixels_synced = true;
                        (*c).cursor_rect_valid = false;
                        dirty_full(c);
                    }
                    let mut area = 0u64;
                    let cw = (*c).width as usize;
                    for r in 0..rect_count {
                        if (*(*d).values).failed {
                            break;
                        }
                        (*c).clip_l = rects[r].l;
                        (*c).clip_t = rects[r].t;
                        (*c).clip_r = rects[r].r;
                        (*c).clip_b = rects[r].b;
                        draw_scene(c, d, 0, 0, true);
                        dirty_add(c, rects[r].l, rects[r].t, rects[r].r, rects[r].b);
                        area += damage_rect_area(rects[r]);
                        let row_pixels = (rects[r].r - rects[r].l) as usize;
                        let tgt = target(c);
                        for y in rects[r].t..rects[r].b {
                            let off = (y as usize) * cw + (rects[r].l as usize);
                            ptr::copy_nonoverlapping(
                                tgt.add(off),
                                (*c).scene.as_mut_ptr().add(off),
                                row_pixels,
                            );
                        }
                    }
                    (*c).clip_l = 0;
                    (*c).clip_t = 0;
                    (*c).clip_r = (*c).width as i32;
                    (*c).clip_b = (*c).height as i32;
                    (*c).work.damage_frames += 1;
                    (*c).work.damage_pixels += area;
                } else {
                    draw_full_stage(c, d, dialog, has_window, alert);
                    ptr::copy_nonoverlapping(
                        target(c) as *const u8,
                        (*c).scene.as_mut_ptr() as *mut u8,
                        stage_bytes,
                    );
                    (*c).pixels_synced = true;
                    (*c).cursor_rect_valid = false;
                    dirty_full(c);
                }
                (*c).cpu_scene_valid = true;
            }
            if snap_ok && !(*(*d).values).failed {
                let swap_items = (*c).damage_items;
                let swap_cap = (*c).damage_item_cap;
                (*c).damage_items = (*c).damage_scratch;
                (*c).damage_item_cap = (*c).damage_scratch_cap;
                (*c).damage_item_count = cur_count;
                (*c).damage_scratch = swap_items;
                (*c).damage_scratch_cap = swap_cap;
                (*c).damage_has_palette = !pal.is_null();
                if !pal.is_null() {
                    ptr::copy_nonoverlapping(pal, (*c).damage_palette.as_mut_ptr(), 256);
                }
                (*c).damage_valid = true;
            } else {
                (*c).damage_valid = false;
            }
        } else {
            (*c).damage_valid = false;
            (*c).gpu_has_scene = false;
            draw_full_stage(c, d, dialog, has_window, alert);
            ptr::copy_nonoverlapping(
                target(c) as *const u8,
                (*c).scene.as_mut_ptr() as *mut u8,
                stage_bytes,
            );
            (*c).pixels_synced = true;
            (*c).cursor_rect_valid = false;
            (*c).cpu_scene_valid = true;
            dirty_full(c);
        }
    }
    if transition_new && !(*c).transition_previous.is_null() {
        wc_gpu_materialize_scene(c);
        ptr::copy_nonoverlapping(
            (*c).scene.as_ptr() as *const u8,
            (*c).transition_next as *mut u8,
            stage_bytes,
        );
        (*c).transition_l = 0;
        (*c).transition_t = 0;
        (*c).transition_r = (*c).width as i32;
        (*c).transition_b = (*c).height as i32;
        if (*d).transition_area != 0 {
            (*c).transition_l = (*c).width as i32;
            (*c).transition_t = (*c).height as i32;
            (*c).transition_r = 0;
            (*c).transition_b = 0;
            let cw = (*c).width as usize;
            for y in 0..(*c).height as i32 {
                for x in 0..(*c).width as i32 {
                    let at = (y as usize) * cw + (x as usize);
                    if *(*c).transition_previous.add(at) == *(*c).transition_next.add(at) {
                        continue;
                    }
                    if x < (*c).transition_l {
                        (*c).transition_l = x;
                    }
                    if y < (*c).transition_t {
                        (*c).transition_t = y;
                    }
                    if x >= (*c).transition_r {
                        (*c).transition_r = x + 1;
                    }
                    if y >= (*c).transition_b {
                        (*c).transition_b = y + 1;
                    }
                }
            }
            if (*c).transition_r < (*c).transition_l {
                (*c).transition_l = 0;
                (*c).transition_r = 0;
            }
            if (*c).transition_b < (*c).transition_t {
                (*c).transition_t = 0;
                (*c).transition_b = 0;
            }
            (*c).transition_l &= !1;
            (*c).transition_r = ((*c).transition_r + 1) & !1;
        }
        if transition_random((*d).transition_type)
            && (*c).transition_r > (*c).transition_l
            && (*c).transition_b > (*c).transition_t
        {
            transition_grid(c, d);
        }
    }
    if !(*c).transition_previous.is_null() {
        if (*d).transition_active {
            transition_compose(c, d);
            (*c).gpu_has_scene = false;
            (*c).pixels_synced = false;
            (*c).cursor_rect_valid = false;
            dirty_full(c);
        } else {
            c_free((*c).transition_previous as *mut u8);
            c_free((*c).transition_next as *mut u8);
            (*c).transition_previous = ptr::null_mut();
            (*c).transition_next = ptr::null_mut();
        }
    }
    (*c).transition_tick = (*d).ticks;
    if (*c).gpu_has_scene {
        if pointer_shown && !(*(*d).values).failed {
            wc_gpu_cursor_build(c, d, cursor, pointer_x, pointer_y, &mut (*c).gpu_cursor);
        } else {
            (*c).gpu_cursor.active = false;
        }
    } else {
        (*c).gpu_cursor.active = false;
        if pointer_shown && !(*(*d).values).failed {
            wc_draw_cursor(c, d, cursor, pointer_x, pointer_y);
            if (*c).cursor_rect_valid {
                dirty_add(
                    c,
                    (*c).cursor_rect[0],
                    (*c).cursor_rect[1],
                    (*c).cursor_rect[2],
                    (*c).cursor_rect[3],
                );
            }
        }
    }
    if !hold_prepare {
        (*c).drawn = true;
        (*c).owner = d;
        (*c).movie = (*d).movie;
        (*c).revision = (*d).visual_revision;
        (*c).background = background;
        (*c).externals = externals;
    }
    (*c).cursor = cursor;
    (*c).pointer_x = pointer_x;
    (*c).pointer_y = pointer_y;
    (*c).pointer_shown = pointer_shown;
    if (*c).frame_pixels > (*c).work.peak_frame_pixels {
        (*c).work.peak_frame_pixels = (*c).frame_pixels;
    }
    if (*c).frame_inverse_pixels > (*c).work.peak_frame_inverse_pixels {
        (*c).work.peak_frame_inverse_pixels = (*c).frame_inverse_pixels;
    }
    if (*c).loads - work_loads > (*c).work.peak_frame_loads {
        (*c).work.peak_frame_loads = (*c).loads - work_loads;
    }
    if (*c).evictions - work_evictions > (*c).work.peak_frame_evictions {
        (*c).work.peak_frame_evictions = (*c).evictions - work_evictions;
    }
    let pressure = (*c).pressure_evictions - work_pressure;
    if pressure > (*c).work.peak_frame_pressure_evictions {
        (*c).work.peak_frame_pressure_evictions = pressure;
    }
    if (*c).scene_renders != work_scenes {
        (*c).cache_pressure_run = if pressure > 32 {
            if same_movie {
                (*c).cache_pressure_run + 1
            } else {
                1
            }
        } else {
            0
        };
        if (*c).cache_pressure_run > (*c).work.peak_cache_pressure_run {
            (*c).work.peak_cache_pressure_run = (*c).cache_pressure_run;
        }
    }
    if (*c).image_bytes > (*c).work.peak_image_bytes {
        (*c).work.peak_image_bytes = (*c).image_bytes;
    }
    true
}
