//! Film-loop child sprites, poses, temporal recursion, tells, and overrides.
//!
//! Replaces `runtime/director/film_children.c` along with the inline helpers from
//! `runtime/director/film_track.h`, `runtime/director/film_channels.h`, and
//! `runtime/director/film_render.h`.

use core::ffi::c_char;

use crate::c_abi::{
    DG_ALL, DG_BACK, DG_BLEND, DG_CHILD_CHANNEL_MASK, DG_CHILD_SHIFT, DG_CHILD_SPRITE,
    DG_CHILD_STRETCH, DG_CHILD_VISIBLE, DG_FILM_CHILDREN, DG_FLASH_ROOT, DG_FLIP_H, DG_FLIP_V,
    DG_FORE, DG_HAS_BLEND, DG_HEIGHT, DG_INK, DG_MEMBER, DG_POSITION, DG_ROTATION, DG_SIZE,
    DG_SKEW, DG_SPRITES, DG_TYPE, DG_WIDTH, LN_BGCOLOR, LN_BLEND, LN_BOTTOM, LN_CASTLIBNUM,
    LN_CASTNUM, LN_COLOR, LN_HEIGHT, LN_INK, LN_LEFT, LN_LOC, LN_LOCH, LN_LOCV, LN_MEMBER,
    LN_MEMBERNUM, LN_PUPPET, LN_RECT, LN_RIGHT, LN_ROTATION, LN_SKEW, LN_SPRITENUM, LN_STRETCH,
    LN_TOP, LN_TYPE, LN_VISIBLE, LN_WIDTH, LV_COLOR, LV_LIST, LV_MEMBER, LV_NUMBER, LV_PROPLIST,
    LV_SPRITE, LV_VOID, dg_error, dg_film_channels_t, dg_film_child_t, dg_film_frame_t,
    dg_film_layer_t, dg_film_playback, dg_film_pose, dg_film_storage_pose, dg_film_track_t,
    dg_flash_field_find, dg_flash_field_t, dg_flash_plane_t, dg_member, dg_member_cast,
    dg_member_image, dg_member_t, dg_reference, dg_runtime_t, dg_spec_t, dg_sprite_bounds,
    dg_sprite_changed, dg_sprite_rect, dg_sprite_t, lv_at, lv_count, lv_fail, lv_get, lv_integer,
    lv_num, lv_number, lv_point, lv_rect, lv_runtime_t, lv_t, lv_truth,
};
use crate::c_alloc::{c_calloc, c_free, c_realloc};
use crate::c_helpers::{
    cstr_bytes, dg_p_d85, dg_p_modern, lv_id, lv_make, lv_numeric, lv_type,
};

// ---------------------------------------------------------------------------
// Inline helpers from director.h / film_track.h / film_channels.h / film_render.h
// ---------------------------------------------------------------------------

#[inline]
pub(crate) unsafe fn dg_sprite_opacity(d: *const dg_runtime_t, s: *const dg_sprite_t) -> u32 {
    unsafe {
        if dg_p_d85(&(*d).profile) {
            return u32::from((*s).value.blend);
        }
        if (u32::from((*s).value.thickness) & DG_HAS_BLEND) != 0 || (*s).value.ink == 32 {
            u32::from((*s).value.blend)
        } else {
            100
        }
    }
}

/// Read little-endian u16 from a native-film delta track stream (`film_track.h`).
#[inline]
pub(crate) unsafe fn dg_film_u16(p: *const u8) -> u16 {
    unsafe { u16::from(*p) | (u16::from(*p.add(1)) << 8) }
}

/// Read little-endian u32 from a native-film delta track stream (`film_track.h`).
#[inline]
pub(crate) unsafe fn dg_film_u32(p: *const u8) -> u32 {
    unsafe { u32::from(dg_film_u16(p)) | (u32::from(dg_film_u16(p.add(2))) << 16) }
}

/// Decode one compact native-film delta keyframe (`film_track.h`).
/// A track starts from an all-zero `dg_spec_t`.
pub(crate) unsafe fn dg_film_track_read(
    track: *const dg_film_track_t,
    offset: *mut u32,
    frame: *mut u16,
    state: *mut dg_spec_t,
) -> bool {
    const SIZES: [u8; 14] = [4, 2, 2, 2, 2, 2, 2, 2, 3, 2, 4, 4, 4, 4];
    unsafe {
        if track.is_null()
            || (*track).data.is_null()
            || *offset > (*track).size
            || (*track).size - *offset < 4
        {
            return false;
        }
        let mut p = (*track).data.add(*offset as usize);
        let mask = dg_film_u16(p.add(2));
        if mask == 0 || (mask & 0xc000) != 0 {
            return false;
        }
        let mut bytes: u32 = 4;
        for (i, &sz) in SIZES.iter().enumerate() {
            if (u32::from(mask) & (1u32 << i)) != 0 {
                bytes += u32::from(sz);
            }
        }
        if bytes > (*track).size - *offset {
            return false;
        }
        *frame = dg_film_u16(p);
        p = p.add(4);
        for (i, &sz) in SIZES.iter().enumerate() {
            if (u32::from(mask) & (1u32 << i)) != 0 {
                match i {
                    0 => (*state).member = dg_film_u32(p),
                    1 => (*state).x = dg_film_u16(p) as i16,
                    2 => (*state).y = dg_film_u16(p) as i16,
                    3 => (*state).width = dg_film_u16(p) as i16,
                    4 => (*state).height = dg_film_u16(p) as i16,
                    5 => {
                        (*state).ink = *p;
                        (*state).blend = *p.add(1);
                    }
                    6 => {
                        (*state).type_ = *p;
                        (*state).flags = *p.add(1);
                    }
                    7 => {
                        (*state).fore = *p;
                        (*state).back = *p.add(1);
                    }
                    8 => {
                        (*state).thickness = *p;
                        (*state).stretch = *p.add(1);
                        (*state).trails = *p.add(2);
                    }
                    9 => (*state).loc_z = dg_film_u16(p) as i16,
                    10 => (*state).fore_rgb = dg_film_u32(p),
                    11 => (*state).back_rgb = dg_film_u32(p),
                    12 => (*state).rotation = dg_film_u32(p) as i32,
                    13 => (*state).skew = dg_film_u32(p) as i32,
                    _ => unreachable!(),
                }
                p = p.add(usize::from(sz));
            }
        }
        *offset += bytes;
        true
    }
}

/// Add a channel to a film channel bitset (`film_channels.h`).
#[inline]
pub(crate) fn dg_film_channels_add(set: &mut dg_film_channels_t, channel: u32) {
    if channel != 0 && channel < DG_SPRITES {
        set.bits[(channel >> 5) as usize] |= 1u32 << (channel & 31);
    }
}

/// Build the union of authored and script-overridden channels for a film pose (`film_channels.h`).
pub(crate) unsafe fn dg_film_channels(
    d: *const dg_runtime_t,
    member: *const dg_member_t,
    pose: u32,
    parent: u32,
) -> dg_film_channels_t {
    unsafe {
        let mut set = dg_film_channels_t {
            bits: [0; 32],
            word: 0,
        };
        for i in 0..usize::from((*member).film_track_count) {
            dg_film_channels_add(&mut set, u32::from((*(*member).film_tracks.add(i)).channel));
        }
        if !(*member).film_frames.is_null() && pose < u32::from((*member).film_count) {
            let frame = &*(*member).film_frames.add(pose as usize);
            for i in 0..usize::from(frame.count) {
                dg_film_channels_add(&mut set, u32::from((*frame.layers.add(i)).channel));
            }
        }
        if parent != 0 {
            for i in 0..(*d).film_child_count as usize {
                let child = &(*d).film_children[i];
                if u32::from(child.parent) == parent && child.owner == (*member).id {
                    dg_film_channels_add(&mut set, u32::from(child.channel));
                }
            }
        }
        set
    }
}

/// Pop the next ascending channel from a film channel bitset, or 0 if empty (`film_channels.h`).
#[inline]
pub(crate) fn dg_film_channels_next(set: &mut dg_film_channels_t) -> u32 {
    while (set.word as usize) < set.bits.len() {
        let bits = set.bits[set.word as usize];
        if bits != 0 {
            let channel = set.word * 32 + bits.trailing_zeros();
            set.bits[set.word as usize] = bits & (bits - 1);
            return channel;
        }
        set.word += 1;
    }
    0
}

/// Original Birthday DIRAPI/IML32 8.5.1r104: native film children remain
/// visible when their containing sprite has blend 0 (`film_render.h`).
#[inline]
pub(crate) unsafe fn dg_film_container_effects(
    d: *const dg_runtime_t,
    member: *const dg_member_t,
) -> bool {
    unsafe {
        dg_p_d85(&(*d).profile)
            && !member.is_null()
            && (*member).type_ == 2
            && (*member).source_xtra == 0
    }
}

/// Neutralize container sprite visual effects while retaining geometry (`film_render.h`).
#[allow(dead_code)]
#[inline]
pub(crate) unsafe fn dg_film_container_sprite(
    out: *mut dg_sprite_t,
    source: *const dg_sprite_t,
) {
    unsafe {
        *out = *source;
        (*out).value.ink = 0;
        (*out).value.blend = 100;
        (*out).value.thickness |= DG_HAS_BLEND as u8;
        (*out).value.fore_rgb = 0;
        (*out).value.back_rgb = 0xffffff;
        (*out).value.flags |= 48;
    }
}

/// Case-folded Flash object name comparison matching `film_render.h`.
#[allow(dead_code)]
#[inline]
pub(crate) unsafe fn dg_film_name_equal(mut a: *const c_char, mut b: *const c_char) -> bool {
    unsafe {
        if a.is_null() || b.is_null() {
            return false;
        }
        while *a != 0 && *b != 0 && ((*a | 32) == (*b | 32)) {
            a = a.add(1);
            b = b.add(1);
        }
        *a == 0 && *b == 0
    }
}

#[allow(dead_code)]
#[inline]
pub(crate) unsafe fn dg_film_number(
    r: *mut lv_runtime_t,
    bag: lv_t,
    name: *const c_char,
    fallback: f32,
) -> f32 {
    unsafe {
        let value = lv_get(r, core::ptr::null_mut(), name, bag);
        if lv_type(value) == LV_NUMBER {
            lv_numeric(value) as f32
        } else {
            fallback
        }
    }
}

/// Build the effective `dg_sprite_t` for a film or Flash layer (`film_render.h`).
#[allow(dead_code)]
pub(crate) unsafe fn dg_film_layer_sprite(
    d: *mut dg_runtime_t,
    parent: u32,
    layer: *const dg_film_layer_t,
    sprite: *mut dg_sprite_t,
) -> bool {
    unsafe {
        let lr = &*layer;
        if lr.value.member != 0 && dg_member(d, lr.value.member).is_null() {
            return false;
        }
        let modern = dg_p_modern(&(*d).profile);
        core::ptr::write_bytes(sprite, 0, 1);
        (*sprite).value = lr.value;
        (*sprite).visible = true;
        (*sprite).stretch = lr.value.stretch != 0;
        (*sprite).flip_h = modern && (u32::from(lr.value.thickness) & DG_FLIP_H) != 0;
        (*sprite).flip_v = modern && (u32::from(lr.value.thickness) & DG_FLIP_V) != 0;
        (*sprite).film_frame = u32::from(lr.film_frame);
        // Direct planes have top-left crop coordinates, whereas a memberless
        // Director sprite rectangle normally registers at its center.
        if !lr.asset.is_null() && *lr.asset != 0 {
            (*sprite).value.x = 0;
            (*sprite).value.y = 0;
            (*sprite).custom_quad = true;
            let left = f32::from(lr.value.x);
            let top = f32::from(lr.value.y);
            let right = left + f32::from(lr.value.width);
            let bottom = top + f32::from(lr.value.height);
            (*sprite).quad = [left, top, right, top, right, bottom, left, bottom];
        }
        if lr.name.is_null() || *lr.name == 0 {
            (*sprite).film_instance = lr.placement_generation as u16;
            return true;
        }
        let mut bag: lv_t = 0;
        for i in 0..(*d).flash_object_count as usize {
            if parent < DG_SPRITES
                && (*d).flash_objects[i].sprite == parent
                && (*d).flash_objects[i].member == (*d).sprites[parent as usize].value.member
                && dg_film_name_equal((*d).flash_objects[i].name.as_ptr(), lr.name)
            {
                bag = (*(*d).values).roots[DG_FLASH_ROOT as usize + i];
                break;
            }
        }
        if lv_type(bag) != LV_PROPLIST {
            return true;
        }
        let r = (*d).values;
        let visible = lv_get(r, core::ptr::null_mut(), c"_visible".as_ptr(), bag);
        if lv_type(visible) != LV_VOID && !lv_truth(r, visible) {
            return false;
        }
        let origin_x = (lr.origin_x as f32) / 65536.0f32;
        let origin_y = (lr.origin_y as f32) / 65536.0f32;
        let x = dg_film_number(r, bag, c"_x".as_ptr(), origin_x);
        let y = dg_film_number(r, bag, c"_y".as_ptr(), origin_y);
        let w = dg_film_number(r, bag, c"_width".as_ptr(), f32::from(lr.value.width));
        let h = dg_film_number(r, bag, c"_height".as_ptr(), f32::from(lr.value.height));
        let angle = dg_film_number(r, bag, c"_rotation".as_ptr(), 0.0);
        let mut alpha = dg_film_number(r, bag, c"_alpha".as_ptr(), 100.0);
        if !x.is_finite()
            || !y.is_finite()
            || !w.is_finite()
            || !h.is_finite()
            || !angle.is_finite()
            || !alpha.is_finite()
            || x.abs() > 1_000_000.0
            || y.abs() > 1_000_000.0
            || w.abs() > 1_000_000.0
            || h.abs() > 1_000_000.0
        {
            lv_fail(r, c"invalid Flash child geometry".as_ptr());
            return false;
        }
        if lr.value.width == 0 || lr.value.height == 0 || w == 0.0 || h == 0.0 || alpha <= 0.0 {
            return false;
        }
        if alpha > 100.0 {
            alpha = 100.0;
        }
        (*sprite).value.blend = (f32::from((*sprite).value.blend) * alpha / 100.0) as u8;
        (*sprite).value.thickness |= DG_HAS_BLEND as u8;
        let lw = f32::from(lr.value.width);
        let lh = f32::from(lr.value.height);
        let sx = w / lw;
        let sy = h / lh;
        let left = f32::from(lr.value.x) - origin_x;
        let top = f32::from(lr.value.y) - origin_y;
        let px = [left, left + lw, left + lw, left];
        let py = [top, top, top + lh, top + lh];
        let radians = angle * (3.14159265358979323846f32 / 180.0f32);
        let cs = radians.cos();
        let sn = radians.sin();
        (*sprite).value.x = 0;
        (*sprite).value.y = 0;
        (*sprite).custom_quad = true;
        for i in 0..4 {
            (*sprite).quad[i * 2] = x + px[i] * sx * cs - py[i] * sy * sn;
            (*sprite).quad[i * 2 + 1] = y + px[i] * sx * sn + py[i] * sy * cs;
        }
        true
    }
}

/// Lay out a live Flash edit-text field plane (`film_render.h`).
#[allow(dead_code)]
pub(crate) unsafe fn dg_flash_field_plane(
    d: *mut dg_runtime_t,
    parent: u32,
    member: *const dg_member_t,
    field: *const dg_flash_field_t,
    layer: *const dg_film_layer_t,
    out: *mut dg_flash_plane_t,
) -> bool {
    unsafe {
        let left = ((*field).local_bounds[0] as f32) / 65536.0f32;
        let top = ((*field).local_bounds[1] as f32) / 65536.0f32;
        let mut width = ((*field).local_bounds[2] as f32) / 65536.0f32;
        let mut height = ((*field).local_bounds[3] as f32) / 65536.0f32;
        let mut a = ((*layer).matrix[0] as f32) / 65536.0f32;
        let mut b = ((*layer).matrix[1] as f32) / 65536.0f32;
        let mut c = ((*layer).matrix[2] as f32) / 65536.0f32;
        let mut e = ((*layer).matrix[3] as f32) / 65536.0f32;
        let mut x = ((*layer).matrix[4] as f32) / 65536.0f32;
        let mut y = ((*layer).matrix[5] as f32) / 65536.0f32;
        let mut bag: lv_t = 0;
        let mut changed: u32 = 0;
        for i in 0..(*d).flash_object_count as usize {
            if (*d).flash_objects[i].sprite == parent
                && (*d).flash_objects[i].member == (*member).id
                && dg_flash_field_find(member, (*d).flash_objects[i].name.as_ptr()) == field
            {
                bag = (*(*d).values).roots[DG_FLASH_ROOT as usize + i];
                changed = u32::from((*d).flash_objects[i].overridden);
                break;
            }
        }
        let mut alpha = 100.0f32;
        if lv_type(bag) == LV_PROPLIST {
            let r = (*d).values;
            if !lv_truth(r, lv_get(r, core::ptr::null_mut(), c"_visible".as_ptr(), bag)) {
                return false;
            }
            if (changed & 1) != 0 {
                x = dg_film_number(r, bag, c"_x".as_ptr(), x);
            }
            if (changed & 2) != 0 {
                y = dg_film_number(r, bag, c"_y".as_ptr(), y);
            }
            if (changed & 4) != 0 {
                width = dg_film_number(r, bag, c"_width".as_ptr(), width);
            }
            if (changed & 8) != 0 {
                height = dg_film_number(r, bag, c"_height".as_ptr(), height);
            }
            let original_angle = b.atan2(a);
            if (changed & 128) != 0 {
                let length = a.hypot(b);
                let scale = dg_film_number(r, bag, c"_xscale".as_ptr(), length * 100.0) / 100.0;
                if length != 0.0 {
                    a *= scale / length;
                    b *= scale / length;
                }
            }
            if (changed & 256) != 0 {
                let length = c.hypot(e);
                let scale = dg_film_number(r, bag, c"_yscale".as_ptr(), length * 100.0) / 100.0;
                if length != 0.0 {
                    c *= scale / length;
                    e *= scale / length;
                }
            }
            if (changed & 64) != 0 {
                let angle = dg_film_number(
                    r,
                    bag,
                    c"_rotation".as_ptr(),
                    original_angle * 180.0 / 3.14159265358979323846f32,
                );
                let delta = angle * 3.14159265358979323846f32 / 180.0 - original_angle;
                let cs = delta.cos();
                let sn = delta.sin();
                let aa = a;
                let cc = c;
                a = aa * cs - b * sn;
                b = aa * sn + b * cs;
                c = cc * cs - e * sn;
                e = cc * sn + e * cs;
            }
            alpha = dg_film_number(r, bag, c"_alpha".as_ptr(), 100.0);
        }
        if !width.is_finite()
            || !height.is_finite()
            || !x.is_finite()
            || !y.is_finite()
            || !a.is_finite()
            || !b.is_finite()
            || !c.is_finite()
            || !e.is_finite()
            || !alpha.is_finite()
            || width > 16384.0
            || height > 16384.0
            || x.abs() > 1_000_000.0
            || y.abs() > 1_000_000.0
        {
            lv_fail((*d).values, c"invalid Flash field transform".as_ptr());
            return false;
        }
        if width <= 0.0
            || height <= 0.0
            || alpha <= 0.0
            || (a * e - b * c).abs() < 0.0000001f32
        {
            return false;
        }
        (*out).width = width.ceil() as u32;
        (*out).height = height.ceil() as u32;
        if ((*out).width as usize) * ((*out).height as usize) > 16 * 1024 * 1024 {
            lv_fail((*d).values, c"Flash field raster exceeds budget".as_ptr());
            return false;
        }
        core::ptr::write_bytes(&mut (*out).sprite, 0, 1);
        (*out).sprite.value.type_ = 16;
        (*out).sprite.value.width = (*out).width as i16;
        (*out).sprite.value.height = (*out).height as i16;
        (*out).sprite.value.ink = 8;
        (*out).sprite.value.blend = (if alpha > 100.0 { 100.0 } else { alpha }) as u8;
        (*out).sprite.value.thickness = DG_HAS_BLEND as u8;
        (*out).sprite.value.flags = 48;
        (*out).sprite.value.back_rgb = 0xffffff;
        (*out).sprite.visible = true;
        (*out).sprite.stretch = true;
        (*out).sprite.custom_quad = true;
        let px = [left, left + width, left + width, left];
        let py = [top, top, top + height, top + height];
        for i in 0..4 {
            (*out).sprite.quad[i * 2] = x + a * px[i] + c * py[i];
            (*out).sprite.quad[i * 2 + 1] = y + b * px[i] + e * py[i];
        }
        true
    }
}

/// Whether any script-driven child overrides exist for stage channel `channel` (`film_render.h`).
#[allow(dead_code)]
#[inline]
pub(crate) unsafe fn dg_film_driven(d: *const dg_runtime_t, channel: u32) -> bool {
    unsafe {
        if channel > 0 && channel < DG_SPRITES {
            for i in 0..(*d).film_child_count as usize {
                if u32::from((*d).film_children[i].parent) == channel
                    && (*d).film_children[i].owner == (*d).sprites[channel as usize].value.member
                {
                    return true;
                }
            }
        }
        false
    }
}

/// Resolve all active layers of a film frame into a heap-allocated array (`film_render.h`).
/// Caller owns the returned pointer and must release it with `c_free` / `free`.
#[allow(dead_code)]
pub(crate) unsafe fn dg_film_frame_resolve(
    d: *mut dg_runtime_t,
    parent: u32,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
    frame: *mut dg_film_frame_t,
) -> *mut dg_film_layer_t {
    unsafe {
        *frame = dg_film_frame_t {
            count: 0,
            layers: core::ptr::null(),
        };
        let context = dg_film_prepare(d, parent, sprite, member);
        let driven = context != 0;
        let pose = dg_film_storage_pose(member, sprite);
        let mut count =
            u32::from((*member).film_track_count) + if driven { (*d).film_child_count } else { 0 };
        if !(*member).film_frames.is_null() && (*member).film_count != 0 {
            count += u32::from((*(*member).film_frames.add(pose as usize)).count);
        }
        let layers = c_calloc(
            if count != 0 { count as usize } else { 1 },
            core::mem::size_of::<dg_film_layer_t>(),
        ) as *mut dg_film_layer_t;
        if layers.is_null() {
            lv_fail((*d).values, c"film loop child allocation".as_ptr());
            return core::ptr::null_mut();
        }
        let mut channels = dg_film_channels(d, member, pose, context);
        loop {
            let channel = dg_film_channels_next(&mut channels);
            if channel == 0 {
                break;
            }
            let mut layer: dg_film_layer_t = core::mem::zeroed();
            let present = if driven {
                dg_film_child_layer(d, context, channel, &mut layer)
            } else {
                dg_film_recorded_layer(d, member, pose, channel, &mut layer)
            };
            if present {
                let idx = usize::from((*frame).count);
                *layers.add(idx) = layer;
                (*frame).count += 1;
            }
        }
        (*frame).layers = layers;
        layers
    }
}

/// Convenience wrapper for resolving a stage sprite's film frame (`film_render.h`).
#[allow(dead_code)]
#[inline]
pub(crate) unsafe fn dg_film_driven_frame(
    d: *mut dg_runtime_t,
    parent: u32,
    member: *const dg_member_t,
    frame: *mut dg_film_frame_t,
) -> *mut dg_film_layer_t {
    unsafe { dg_film_frame_resolve(d, parent, &(*d).sprites[parent as usize], member, frame) }
}

// ---------------------------------------------------------------------------
// Film playback tree, cursors, visual diffing, overrides, and sound routing
// ---------------------------------------------------------------------------

// Director film subchannels expose their authored coordinates. The compositor
// applies the film rectangle origin when placing that plane in its parent.
// Only changed properties override the recorded frame; siblings and subsequent
// authored poses remain live. Empty cast slots retain their address/geometry.
const FILM_NODE_PARENT: u32 = 0x8000;
const FILM_NODE_REF: u32 = 0x2000_0000;
const FILM_NODE_LIMIT: usize = 512;
const FILM_CACHE_LIMIT: u32 = 1024 * 1024;

#[repr(C)]
#[derive(Copy, Clone)]
struct FilmCursor {
    value: dg_spec_t,
    offset: u32,
    key: u16,
    frame: u16,
    pose: u16,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct FilmVisual {
    layer: dg_film_layer_t,
    generation: u32,
    revision: u32,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct FilmNode {
    member: u32,
    generation: u32,
    visual_revision: u32,
    staged_revision: u32,
    parent: u16,
    channel: u16,
    root: u16,
    pose: u16,
    presented: bool,
    paused: bool,
    cursors: *mut FilmCursor,
    cursor_count: u32,
    visuals: *mut FilmVisual,
    visual_count: u32,
    visual_capacity: u32,
    visual_valid: bool,
}

#[repr(C)]
struct FilmPlayback {
    nodes: [FilmNode; FILM_NODE_LIMIT],
    cache_bytes: u32,
    generation: u32,
}

#[inline]
unsafe fn film_playback(d: *mut dg_runtime_t) -> *mut FilmPlayback {
    unsafe { (*d).film_playback as *mut FilmPlayback }
}

#[inline]
unsafe fn film_node(d: *mut dg_runtime_t, id: u32) -> *mut FilmNode {
    unsafe {
        let pb = film_playback(d);
        if !pb.is_null()
            && id != 0
            && (id as usize) <= FILM_NODE_LIMIT
            && (*pb).nodes[(id - 1) as usize].member != 0
        {
            &mut (*pb).nodes[(id - 1) as usize]
        } else {
            core::ptr::null_mut()
        }
    }
}

#[inline]
unsafe fn film_node_id(d: *mut dg_runtime_t, node: *const FilmNode) -> u32 {
    unsafe {
        let pb = film_playback(d);
        (node.offset_from((*pb).nodes.as_ptr()) as u32) + 1
    }
}

#[inline]
unsafe fn film_parent_id(d: *mut dg_runtime_t, parent: u32) -> u32 {
    unsafe {
        if (parent & FILM_NODE_PARENT) != 0 {
            parent & !FILM_NODE_PARENT
        } else if parent < DG_SPRITES {
            u32::from((*d).sprites[parent as usize].film_instance)
        } else {
            0
        }
    }
}

#[inline]
unsafe fn film_parent_member(d: *mut dg_runtime_t, parent: u32) -> u32 {
    unsafe {
        if (parent & FILM_NODE_PARENT) == 0 {
            if parent < DG_SPRITES {
                (*d).sprites[parent as usize].value.member
            } else {
                0
            }
        } else {
            let node = film_node(d, parent & !FILM_NODE_PARENT);
            if !node.is_null() { (*node).member } else { 0 }
        }
    }
}

unsafe fn film_visual_touch(d: *mut dg_runtime_t, mut node: *mut FilmNode) {
    unsafe {
        while !node.is_null() {
            (*node).visual_revision = (*node).visual_revision.wrapping_add(1);
            node = film_node(d, u32::from((*node).parent));
        }
    }
}

unsafe fn film_visual_changed(d: *mut dg_runtime_t, root: u32) {
    unsafe {
        dg_sprite_changed(d, root);
        // Root sprite comparison cannot see independent descendant playheads or
        // replacements. Invalidate their composed plane, including linked hosts.
        let mut owner = d;
        while !owner.is_null() {
            (*owner).visual_revision = (*owner).visual_revision.wrapping_add(1);
            (*owner).mouse_hit_valid = false;
            owner = (*owner).linked_parent;
        }
    }
}

#[inline]
fn film_child_parent(sprite: lv_t) -> u32 {
    let id = lv_id(sprite) as u32;
    ((id >> DG_CHILD_SHIFT) & DG_CHILD_CHANNEL_MASK)
        | if (id & FILM_NODE_REF) != 0 {
            FILM_NODE_PARENT
        } else {
            0
        }
}

#[inline]
fn film_child_channel(sprite: lv_t) -> u32 {
    (lv_id(sprite) as u32) & DG_CHILD_CHANNEL_MASK
}

unsafe fn film_child_find(
    d: *mut dg_runtime_t,
    parent: u32,
    channel: u32,
) -> *mut dg_film_child_t {
    unsafe {
        if parent == 0 || channel == 0 || channel >= DG_SPRITES {
            return core::ptr::null_mut();
        }
        let owner = film_parent_member(d, parent);
        for i in 0..(*d).film_child_count as usize {
            let child = &mut (*d).film_children[i];
            if u32::from(child.parent) == parent
                && u32::from(child.channel) == channel
                && child.owner == owner
            {
                return child;
            }
        }
        core::ptr::null_mut()
    }
}

unsafe fn film_recorded_layer(
    d: *mut dg_runtime_t,
    film: *const dg_member_t,
    pose: u32,
    channel: u32,
    out: *mut dg_film_layer_t,
    node: *mut FilmNode,
) -> bool {
    unsafe {
        core::ptr::write_bytes(out, 0, 1);
        (*out).channel = channel as u16;
        (*out).value.blend = 100;
        (*out).value.back_rgb = 0xffffff;
        (*out).value.flags = 48;
        (*out).value.thickness = DG_HAS_BLEND as u8;
        (*out).value.loc_z = channel as i16;
        if film.is_null()
            || (*film).type_ != 2
            || (*film).source_xtra != 0
            || channel == 0
            || channel >= DG_SPRITES
        {
            return false;
        }
        if !(*film).film_tracks.is_null() {
            let track_count = usize::from((*film).film_track_count);
            let mut low = 0usize;
            let mut high = track_count;
            while low < high {
                let mid = low + (high - low) / 2;
                if u32::from((*(*film).film_tracks.add(mid)).channel) < channel {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            if low == track_count || u32::from((*(*film).film_tracks.add(low)).channel) != channel {
                return false;
            }
            let track = (*film).film_tracks.add(low);
            let mut temporary: FilmCursor = core::mem::zeroed();
            let cursor: *mut FilmCursor = if !node.is_null() {
                if (*node).cursors.is_null() {
                    let bytes = track_count * core::mem::size_of::<FilmCursor>();
                    let pb = film_playback(d);
                    if bytes > (FILM_CACHE_LIMIT - (*pb).cache_bytes) as usize {
                        dg_error(
                            d,
                            c"film channel state".as_ptr(),
                            c"memory budget exceeded".as_ptr(),
                        );
                        return false;
                    }
                    let mem = c_calloc(track_count, core::mem::size_of::<FilmCursor>())
                        as *mut FilmCursor;
                    if mem.is_null() {
                        dg_error(
                            d,
                            c"film channel state".as_ptr(),
                            c"allocation failed".as_ptr(),
                        );
                        return false;
                    }
                    (*node).cursors = mem;
                    (*node).cursor_count = track_count as u32;
                    (*pb).cache_bytes += bytes as u32;
                }
                let c = (*node).cursors.add(low);
                if pose < u32::from((*c).pose) {
                    core::ptr::write_bytes(c, 0, 1);
                }
                c
            } else {
                &mut temporary
            };
            while (*cursor).key < (*track).count {
                let mut offset = (*cursor).offset;
                let mut key_frame: u16 = 0;
                let mut next = (*cursor).value;
                if !dg_film_track_read(track, &mut offset, &mut key_frame, &mut next)
                    || key_frame >= (*film).film_count
                    || ((*cursor).key != 0 && key_frame <= (*cursor).frame)
                {
                    dg_error(d, c"film track".as_ptr(), c"invalid key data".as_ptr());
                    return false;
                }
                if u32::from(key_frame) > pose {
                    break;
                }
                (*cursor).value = next;
                (*cursor).offset = offset;
                (*cursor).frame = key_frame;
                (*cursor).key += 1;
            }
            if (*cursor).key == (*track).count && (*cursor).offset != (*track).size {
                dg_error(d, c"film track".as_ptr(), c"trailing key data".as_ptr());
                return false;
            }
            (*cursor).pose = pose as u16;
            (*out).value = (*cursor).value;
            let child = dg_member(d, (*out).value.member);
            if !child.is_null() && (*child).film_count != 0 {
                let fc = u32::from((*child).film_count);
                let mut frame = if (*child).film_loop != 0 {
                    pose % fc
                } else if pose < fc {
                    pose
                } else {
                    fc - 1
                };
                if (*child).flash_stop_count != 0 && !(*child).flash_stops.is_null() {
                    let stop0 = u32::from(*(*child).flash_stops);
                    if stop0 != 0 && frame >= stop0 {
                        frame = stop0 - 1;
                    }
                }
                (*out).film_frame = frame as u16;
            }
            return true;
        }
        if !(*film).film_frames.is_null() && pose < u32::from((*film).film_count) {
            let frame = &*(*film).film_frames.add(pose as usize);
            for i in 0..usize::from(frame.count) {
                let layer = &*frame.layers.add(i);
                if u32::from(layer.channel) == channel {
                    *out = *layer;
                    return true;
                }
            }
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_recorded_layer(
    d: *mut dg_runtime_t,
    film: *const dg_member_t,
    pose: u32,
    channel: u32,
    out: *mut dg_film_layer_t,
) -> bool {
    unsafe { film_recorded_layer(d, film, pose, channel, out, core::ptr::null_mut()) }
}

#[inline]
unsafe fn film_native_member(d: *mut dg_runtime_t, id: u32) -> bool {
    unsafe {
        let member = dg_member(d, id);
        !member.is_null()
            && (*member).type_ == 2
            && (*member).source_xtra == 0
            && (*member).film_count != 0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_child_layer(
    d: *mut dg_runtime_t,
    parent: u32,
    channel: u32,
    out: *mut dg_film_layer_t,
) -> bool {
    unsafe {
        if parent == 0 || channel == 0 || channel >= DG_SPRITES {
            return false;
        }
        let film = dg_member(d, film_parent_member(d, parent));
        if film.is_null() || (*film).type_ != 2 || (*film).source_xtra != 0 {
            return false;
        }
        let node = film_node(d, film_parent_id(d, parent));
        let pose = if parent < DG_SPRITES {
            dg_film_storage_pose(film, &(*d).sprites[parent as usize])
        } else if !node.is_null() {
            u32::from((*node).pose)
        } else {
            0
        };
        if !node.is_null() {
            (*node).pose = pose as u16;
        }
        let recorded = film_recorded_layer(d, film, pose, channel, out, node);
        let child = film_child_find(d, parent, channel);
        if child.is_null() {
            if !node.is_null() && film_native_member(d, (*out).value.member) {
                let pb = film_playback(d);
                let node_id = film_node_id(d, node);
                for i in 0..FILM_NODE_LIMIT {
                    let nested = &(*pb).nodes[i];
                    if nested.member != 0
                        && u32::from(nested.parent) == node_id
                        && u32::from(nested.channel) == channel
                    {
                        (*out).film_frame = nested.pose;
                        (*out).placement_generation = (i + 1) as u32;
                        break;
                    }
                }
            }
            return recorded;
        }
        let v = &mut (*out).value;
        let edit = &(*child).value;
        let mask = (*child).mask;
        if (mask & DG_MEMBER) != 0 {
            if v.member != edit.member {
                (*out).film_frame = 0;
            }
            v.member = edit.member;
            v.type_ = if v.member != 0 { 16 } else { 0 };
            if v.stretch == 0 {
                let member = dg_member(d, v.member);
                let image = dg_member_image(d, v.member);
                v.width = if !image.is_null() {
                    (*image).width as i16
                } else if !member.is_null() {
                    (*member).width as i16
                } else {
                    0
                };
                v.height = if !image.is_null() {
                    (*image).height as i16
                } else if !member.is_null() {
                    (*member).height as i16
                } else {
                    0
                };
            }
        }
        if (mask & DG_POSITION) != 0 {
            v.x = edit.x;
            v.y = edit.y;
        }
        if (mask & DG_WIDTH) != 0 {
            v.width = edit.width;
        }
        if (mask & DG_HEIGHT) != 0 {
            v.height = edit.height;
        }
        if (mask & DG_CHILD_STRETCH) != 0 {
            v.stretch = edit.stretch;
        }
        if (mask & DG_INK) != 0 {
            v.ink = edit.ink;
        }
        if (mask & DG_BLEND) != 0 {
            v.blend = edit.blend;
            v.thickness |= DG_HAS_BLEND as u8;
        }
        if (mask & DG_FORE) != 0 {
            v.fore = edit.fore;
            v.fore_rgb = edit.fore_rgb;
            v.flags = (v.flags & !16) | (edit.flags & 16);
        }
        if (mask & DG_BACK) != 0 {
            v.back = edit.back;
            v.back_rgb = edit.back_rgb;
            v.flags = (v.flags & !32) | (edit.flags & 32);
        }
        if (mask & DG_TYPE) != 0 {
            v.type_ = edit.type_;
        }
        if (mask & DG_ROTATION) != 0 {
            v.rotation = edit.rotation;
        }
        if (mask & DG_SKEW) != 0 {
            v.skew = edit.skew;
        }
        if (mask & DG_CHILD_VISIBLE) != 0 && !(*child).visible {
            v.type_ = 0;
        }
        let v_member = v.member;
        if !node.is_null() && film_native_member(d, v_member) {
            let pb = film_playback(d);
            let node_id = film_node_id(d, node);
            for i in 0..FILM_NODE_LIMIT {
                let nested = &(*pb).nodes[i];
                if nested.member == v_member
                    && u32::from(nested.parent) == node_id
                    && u32::from(nested.channel) == channel
                {
                    (*out).film_frame = nested.pose;
                    (*out).placement_generation = (i + 1) as u32;
                    break;
                }
            }
        }
        true
    }
}

unsafe fn film_layer_visible(d: *mut dg_runtime_t, layer: *const dg_film_layer_t) -> bool {
    unsafe {
        let v = &(*layer).value;
        let mut sprite: dg_sprite_t = core::mem::zeroed();
        sprite.value = *v;
        let direct = !(*layer).asset.is_null() && *(*layer).asset != 0;
        let has_name = !(*layer).name.is_null() && *(*layer).name != 0;
        v.type_ != 0
            && (dg_sprite_opacity(d, &sprite) != 0
                || (!direct && dg_film_container_effects(d, dg_member(d, v.member))))
            && (v.member != 0 || v.type_ < 16 || direct || has_name)
    }
}

#[inline]
unsafe fn film_string_equal(a: *const c_char, b: *const c_char) -> bool {
    unsafe { a == b || cstr_bytes(a) == cstr_bytes(b) }
}

unsafe fn film_visual_equal(
    d: *mut dg_runtime_t,
    a: *const dg_film_layer_t,
    b: *const dg_film_layer_t,
) -> bool {
    unsafe {
        let x = &(*a).value;
        let y = &(*b).value;
        let visible = film_layer_visible(d, a);
        if visible != film_layer_visible(d, b) {
            return false;
        }
        if !visible {
            return true;
        }
        let mut sx: dg_sprite_t = core::mem::zeroed();
        let mut sy: dg_sprite_t = core::mem::zeroed();
        sx.value = *x;
        sy.value = *y;
        // Explicit fields avoid C structure padding and exclude score-only data.
        if !(x.member == y.member
            && x.x == y.x
            && x.y == y.y
            && x.ink == y.ink
            && x.type_ == y.type_
            && x.flags == y.flags
            && x.fore == y.fore
            && x.back == y.back
            && x.stretch == y.stretch
            && x.rotation == y.rotation
            && x.skew == y.skew)
        {
            return false;
        }
        // sprite_rect ignores spec size only when an unstretched member supplies
        // its own dimensions. Primitive shapes and direct planes have no such
        // source: their authored width/height remain visible even without stretch.
        if !(x.width == y.width && x.height == y.height) {
            if x.stretch != 0 || (!(*a).asset.is_null() && *(*a).asset != 0) {
                return false;
            }
            let member = dg_member(d, x.member);
            let member_size = !member.is_null()
                && (((*member).width != 0 && (*member).height != 0) || (*member).type_ == 1);
            if !member_size {
                return false;
            }
        }
        let thick_mask = if dg_p_modern(&(*d).profile) {
            15u32 | DG_FLIP_H | DG_FLIP_V
        } else {
            15u32
        };
        if dg_sprite_opacity(d, &sx) != dg_sprite_opacity(d, &sy)
            || (u32::from(x.thickness) & thick_mask) != (u32::from(y.thickness) & thick_mask)
        {
            return false;
        }
        if (x.flags & 16) != 0 && x.fore_rgb != y.fore_rgb {
            return false;
        }
        if (x.flags & 32) != 0 && x.back_rgb != y.back_rgb {
            return false;
        }
        (*a).channel == (*b).channel
            && (*a).film_frame == (*b).film_frame
            && film_string_equal((*a).asset, (*b).asset)
            && film_string_equal((*a).name, (*b).name)
            && film_string_equal((*a).mask_asset, (*b).mask_asset)
            && (*a).origin_x == (*b).origin_x
            && (*a).origin_y == (*b).origin_y
            && (*a).affine == (*b).affine
            && (!(*a).affine || (*a).matrix == (*b).matrix)
            && (*a).has_cxform == (*b).has_cxform
            && (!(*a).has_cxform || (*a).cxform == (*b).cxform)
    }
}

unsafe fn film_visual_refresh(d: *mut dg_runtime_t, node: *mut FilmNode) -> bool {
    unsafe {
        let member = dg_member(d, (*node).member);
        let parent = if (*node).parent != 0 {
            FILM_NODE_PARENT | film_node_id(d, node)
        } else {
            u32::from((*node).channel)
        };
        let mut channels = dg_film_channels(d, member, u32::from((*node).pose), parent);
        let mut capacity: u32 = 0;
        for word in channels.bits {
            capacity += word.count_ones();
        }
        if capacity > (*node).visual_capacity {
            let extra =
                ((capacity - (*node).visual_capacity) as usize) * core::mem::size_of::<FilmVisual>();
            let pb = film_playback(d);
            if extra > (FILM_CACHE_LIMIT - (*pb).cache_bytes) as usize {
                dg_error(
                    d,
                    c"film visual state".as_ptr(),
                    c"memory budget exceeded".as_ptr(),
                );
                return false;
            }
            let grown = c_realloc(
                (*node).visuals as *mut u8,
                (capacity as usize) * core::mem::size_of::<FilmVisual>(),
            ) as *mut FilmVisual;
            if grown.is_null() {
                dg_error(
                    d,
                    c"film visual state".as_ptr(),
                    c"allocation failed".as_ptr(),
                );
                return false;
            }
            (*node).visuals = grown;
            (*node).visual_capacity = capacity;
            (*pb).cache_bytes += extra as u32;
        }
        let mut changed = !(*node).visual_valid;
        let mut count: u32 = 0;
        loop {
            let channel = dg_film_channels_next(&mut channels);
            if channel == 0 {
                break;
            }
            let mut state: FilmVisual = core::mem::zeroed();
            if !dg_film_child_layer(d, parent, channel, &mut state.layer) {
                continue;
            }
            // Empty template channels are addressable, but do not contribute pixels.
            if !film_layer_visible(d, &state.layer) {
                continue;
            }
            if film_native_member(d, state.layer.value.member) {
                let child = film_node(d, state.layer.placement_generation);
                if !child.is_null() {
                    state.generation = (*child).generation;
                    state.revision = (*child).visual_revision;
                    let nested = dg_member(d, state.layer.value.member);
                    // Retained child frames/tracks have their own semantic visual state.
                    // Legacy baked planes still select an image directly by pose.
                    if !(*nested).film_tracks.is_null() || !(*nested).film_frames.is_null() {
                        state.layer.film_frame = 0;
                    }
                }
            }
            if count >= (*node).visual_count
                || !film_visual_equal(d, &(*(*node).visuals.add(count as usize)).layer, &state.layer)
                || (*(*node).visuals.add(count as usize)).generation != state.generation
                || (*(*node).visuals.add(count as usize)).revision != state.revision
            {
                changed = true;
            }
            *(*node).visuals.add(count as usize) = state;
            count += 1;
        }
        changed |= count != (*node).visual_count;
        (*node).visual_count = count;
        (*node).visual_valid = true;
        if changed {
            (*node).visual_revision = (*node).visual_revision.wrapping_add(1);
        }
        changed
    }
}

unsafe fn film_child_context(d: *mut dg_runtime_t, sprite: lv_t) -> *const dg_member_t {
    unsafe {
        let parent = film_child_parent(sprite);
        let film = dg_member(d, film_parent_member(d, parent));
        let ch = film_child_channel(sprite);
        if film.is_null()
            || (*film).type_ != 2
            || (*film).source_xtra != 0
            || ch == 0
            || ch >= DG_SPRITES
        {
            dg_error(
                d,
                c"film child reference".as_ptr(),
                c"outside an active Director film loop".as_ptr(),
            );
            return core::ptr::null();
        }
        film
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn film_child_get(d: *mut dg_runtime_t, ln: u32, sprite: lv_t) -> lv_t {
    unsafe {
        let r = (*d).values;
        let film = film_child_context(d, sprite);
        if film.is_null() {
            return 0;
        }
        let mut layer: dg_film_layer_t = core::mem::zeroed();
        let parent = film_child_parent(sprite);
        let channel = film_child_channel(sprite);
        let node = film_node(d, film_parent_id(d, parent));
        if !node.is_null() && !(*node).presented {
            // Unpresented node exposes zeroed layer state.
        } else {
            dg_film_child_layer(d, parent, channel, &mut layer);
        }
        let v = &layer.value;
        let mut effective: dg_sprite_t = core::mem::zeroed();
        effective.value = *v;
        effective.stretch = v.stretch != 0;
        effective.visible = true;
        let (mut left, mut top, mut right, mut bottom) = (0i32, 0i32, 0i32, 0i32);
        dg_sprite_bounds(d, &effective, &mut left, &mut top, &mut right, &mut bottom);
        match ln {
            LN_MEMBER => lv_make(LV_MEMBER, v.member as i32),
            LN_CASTNUM => lv_num(if v.member != 0 {
                f64::from((dg_member_cast(d, v.member).wrapping_sub(1) << 17) | (v.member & 65535))
            } else {
                0.0
            }),
            LN_CASTLIBNUM => lv_num(if v.member != 0 {
                f64::from(dg_member_cast(d, v.member))
            } else {
                0.0
            }),
            LN_MEMBERNUM => lv_num(f64::from(v.member & 65535)),
            LN_SPRITENUM => lv_num(f64::from(channel)),
            LN_LOC => lv_point(r, f64::from(v.x), f64::from(v.y)),
            LN_LOCH => lv_num(f64::from(v.x)),
            LN_LOCV => lv_num(f64::from(v.y)),
            LN_INK => lv_num(f64::from(v.ink)),
            LN_BLEND => lv_num(f64::from(v.blend)),
            LN_WIDTH | LN_HEIGHT => {
                let (mut l, mut t, mut rr, mut b) = (0i32, 0i32, 0i32, 0i32);
                dg_sprite_rect(d, &effective, &mut l, &mut t, &mut rr, &mut b);
                lv_num(f64::from(if ln == LN_WIDTH { rr - l } else { b - t }))
            }
            LN_LEFT => lv_num(f64::from(left)),
            LN_TOP => lv_num(f64::from(top)),
            LN_RIGHT => lv_num(f64::from(right)),
            LN_BOTTOM => lv_num(f64::from(bottom)),
            LN_RECT => lv_rect(
                r,
                f64::from(left),
                f64::from(top),
                f64::from(right),
                f64::from(bottom),
            ),
            LN_PUPPET => {
                let c = film_child_find(d, parent, channel);
                lv_num(if !c.is_null() && (*c).puppet { 1.0 } else { 0.0 })
            }
            LN_STRETCH => lv_num(f64::from(v.stretch)),
            LN_TYPE => lv_num(f64::from(v.type_)),
            LN_ROTATION => lv_num(f64::from(v.rotation) / 100.0),
            LN_SKEW => lv_num(f64::from(v.skew) / 100.0),
            LN_VISIBLE => {
                let c = film_child_find(d, parent, channel);
                let vis = c.is_null() || ((*c).mask & DG_CHILD_VISIBLE) == 0 || (*c).visible;
                lv_num(if vis { 1.0 } else { 0.0 })
            }
            LN_COLOR | LN_BGCOLOR => {
                let fore = ln == LN_COLOR;
                let flag: u8 = if fore { 16 } else { 32 };
                if (v.flags & flag) != 0 {
                    lv_make(LV_COLOR, (if fore { v.fore_rgb } else { v.back_rgb }) as i32)
                } else {
                    lv_num(f64::from(if fore { v.fore } else { v.back }))
                }
            }
            _ => {
                dg_error(
                    d,
                    c"film child property read".as_ptr(),
                    c"unsupported property".as_ptr(),
                );
                0
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn film_child_set(
    d: *mut dg_runtime_t,
    ln: u32,
    sprite: lv_t,
    value: lv_t,
) {
    unsafe {
        let r = (*d).values;
        let film = film_child_context(d, sprite);
        if film.is_null() {
            return;
        }
        let parent = film_child_parent(sprite);
        let channel = film_child_channel(sprite);
        let mut layer: dg_film_layer_t = core::mem::zeroed();
        dg_film_child_layer(d, parent, channel, &mut layer);
        let mut child = film_child_find(d, parent, channel);
        // Releasing an untouched channel already restores the recorded state.
        if child.is_null() && ln == LN_PUPPET && !lv_truth(r, value) {
            return;
        }
        if child.is_null() {
            if (*d).film_child_count == DG_FILM_CHILDREN {
                dg_error(
                    d,
                    c"film loop channel capacity".as_ptr(),
                    c"exceeded".as_ptr(),
                );
                return;
            }
            let idx = (*d).film_child_count as usize;
            (*d).film_child_count += 1;
            child = &mut (*d).film_children[idx];
            *child = dg_film_child_t {
                parent: parent as u16,
                channel: channel as u16,
                owner: film_parent_member(d, parent),
                mask: 0,
                value: layer.value,
                visible: true,
                puppet: false,
            };
        }
        let v = &mut (*child).value as *mut dg_spec_t;
        if ln == LN_MEMBER || ln == LN_MEMBERNUM || ln == LN_CASTNUM {
            let mut library: lv_t = 0;
            if ln == LN_MEMBERNUM && lv_type(value) == LV_NUMBER && lv_integer(r, value) < 131072 {
                library = lv_num(if layer.value.member != 0 {
                    f64::from(dg_member_cast(d, layer.value.member))
                } else {
                    1.0
                });
            }
            (*v).member = lv_id(dg_reference(r, c"member".as_ptr(), value, library)) as u32;
            (*v).type_ = if (*v).member != 0 { 16 } else { 0 };
            if layer.value.stretch == 0 {
                let m = dg_member(d, (*v).member);
                let image = dg_member_image(d, (*v).member);
                (*v).width = if !image.is_null() {
                    (*image).width as i16
                } else if !m.is_null() {
                    (*m).width as i16
                } else {
                    0
                };
                (*v).height = if !image.is_null() {
                    (*image).height as i16
                } else if !m.is_null() {
                    (*m).height as i16
                } else {
                    0
                };
            }
            (*child).mask |= DG_MEMBER;
        } else if ln == LN_PUPPET {
            (*child).puppet = lv_truth(r, value);
            (*child).mask = if (*child).puppet {
                DG_ALL | DG_CHILD_STRETCH
            } else {
                0
            };
            (*child).value = layer.value;
        } else if ln == LN_LOC {
            if lv_type(value) != LV_LIST || lv_count(r, value) != 2 {
                dg_error(d, c"film child loc".as_ptr(), c"requires a point".as_ptr());
                return;
            }
            (*v).x = lv_integer(r, lv_at(r, value, 1)) as i16;
            (*v).y = lv_integer(r, lv_at(r, value, 2)) as i16;
            (*child).mask |= DG_POSITION;
        } else if ln == LN_LOCH || ln == LN_LOCV {
            (*v).x = if ln == LN_LOCH {
                lv_integer(r, value) as i16
            } else {
                layer.value.x
            };
            (*v).y = if ln == LN_LOCV {
                lv_integer(r, value) as i16
            } else {
                layer.value.y
            };
            (*child).mask |= DG_POSITION;
        } else if ln == LN_INK {
            (*v).ink = lv_integer(r, value) as u8;
            (*child).mask |= DG_INK;
        } else if ln == LN_BLEND {
            let b = lv_integer(r, value);
            (*v).blend = b.clamp(0, 100) as u8;
            (*child).mask |= DG_BLEND;
        } else if ln == LN_WIDTH || ln == LN_HEIGHT {
            if ln == LN_WIDTH {
                (*v).width = lv_integer(r, value) as i16;
                (*child).mask |= DG_WIDTH;
            } else {
                (*v).height = lv_integer(r, value) as i16;
                (*child).mask |= DG_HEIGHT;
            }
            (*v).stretch = 1;
            (*child).mask |= DG_CHILD_STRETCH;
        } else if ln == LN_VISIBLE {
            (*child).visible = lv_truth(r, value);
            (*child).mask |= DG_CHILD_VISIBLE;
        } else if ln == LN_STRETCH {
            (*v).stretch = u8::from(lv_truth(r, value));
            (*child).mask |= DG_CHILD_STRETCH;
        } else if ln == LN_TYPE {
            (*v).type_ = lv_integer(r, value) as u8;
            (*child).mask |= DG_TYPE;
        } else if ln == LN_ROTATION {
            (*v).rotation = (lv_number(r, value) * 100.0) as i32;
            (*child).mask |= DG_ROTATION;
        } else if ln == LN_SKEW {
            (*v).skew = (lv_number(r, value) * 100.0) as i32;
            (*child).mask |= DG_SKEW;
        } else if ln == LN_COLOR || ln == LN_BGCOLOR {
            let color = lv_integer(r, value) as u32;
            let flag: u8 = if ln == LN_COLOR { 16 } else { 32 };
            let rgb = lv_type(value) == LV_COLOR || color > 255;
            (*v).flags = ((*v).flags & !flag) | if rgb { flag } else { 0 };
            if ln == LN_COLOR {
                (*v).fore = color as u8;
                (*v).fore_rgb = color & 0xffffff;
                (*child).mask |= DG_FORE;
            } else {
                (*v).back = color as u8;
                (*v).back_rgb = color & 0xffffff;
                (*child).mask |= DG_BACK;
            }
        } else if ln == LN_RECT {
            if lv_type(value) != LV_LIST || lv_count(r, value) != 4 {
                dg_error(
                    d,
                    c"film child rect".as_ptr(),
                    c"requires four coordinates".as_ptr(),
                );
                return;
            }
            let l = lv_integer(r, lv_at(r, value, 1));
            let t = lv_integer(r, lv_at(r, value, 2));
            (*v).width = (lv_integer(r, lv_at(r, value, 3)) - l) as i16;
            (*v).height = (lv_integer(r, lv_at(r, value, 4)) - t) as i16;
            let m = dg_member(d, layer.value.member);
            (*v).x = (l
                + if !m.is_null() && (*m).width != 0 {
                    i32::from((*m).reg_x) * i32::from((*v).width) / i32::from((*m).width)
                } else {
                    i32::from((*v).width) / 2
                }) as i16;
            (*v).y = (t
                + if !m.is_null() && (*m).height != 0 {
                    i32::from((*m).reg_y) * i32::from((*v).height) / i32::from((*m).height)
                } else {
                    i32::from((*v).height) / 2
                }) as i16;
            (*v).stretch = 1;
            (*child).mask |= DG_SIZE | DG_POSITION | DG_CHILD_STRETCH;
        } else {
            dg_error(
                d,
                c"film child property write".as_ptr(),
                c"unsupported property".as_ptr(),
            );
            return;
        }
        let node = film_node(d, film_parent_id(d, parent));
        // Before first presentation, any edit also materializes the tell context.
        // Afterward only membership edits (including puppet release) can create
        // or retire playheads; geometry/appearance are read from the override.
        if !node.is_null()
            && (!(*node).presented
                || ln == LN_MEMBER
                || ln == LN_MEMBERNUM
                || ln == LN_CASTNUM
                || ln == LN_PUPPET)
        {
            film_sync_node(d, film_node_id(d, node), false, 0);
        }
        let mut after: dg_film_layer_t = core::mem::zeroed();
        dg_film_child_layer(d, parent, channel, &mut after);
        if !film_visual_equal(d, &layer, &after)
            || layer.placement_generation != after.placement_generation
        {
            film_visual_touch(d, node);
            film_visual_changed(
                d,
                if !node.is_null() {
                    u32::from((*node).root)
                } else {
                    parent
                },
            );
        }
    }
}

unsafe fn film_drop(d: *mut dg_runtime_t, id: u32) {
    unsafe {
        let node = film_node(d, id);
        if node.is_null() {
            return;
        }
        let pb = film_playback(d);
        for i in 0..FILM_NODE_LIMIT {
            if (*pb).nodes[i].member != 0 && u32::from((*pb).nodes[i].parent) == id {
                film_drop(d, (i + 1) as u32);
            }
        }
        let target_parent = (FILM_NODE_PARENT | id) as u16;
        let mut i = 0usize;
        while i < (*d).film_child_count as usize {
            if (*d).film_children[i].parent == target_parent {
                (*d).film_child_count -= 1;
                (*d).film_children[i] = (*d).film_children[(*d).film_child_count as usize];
            } else {
                i += 1;
            }
        }
        (*pb).cache_bytes = (*pb).cache_bytes.wrapping_sub(
            ((*node).cursor_count as usize * core::mem::size_of::<FilmCursor>()) as u32,
        );
        (*pb).cache_bytes = (*pb).cache_bytes.wrapping_sub(
            ((*node).visual_capacity as usize * core::mem::size_of::<FilmVisual>()) as u32,
        );
        c_free((*node).visuals as *mut u8);
        c_free((*node).cursors as *mut u8);
        core::ptr::write_bytes(node, 0, 1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_films_dispose(d: *mut dg_runtime_t) {
    unsafe {
        let pb = film_playback(d);
        if !pb.is_null() {
            for i in 0..FILM_NODE_LIMIT {
                c_free((*pb).nodes[i].cursors as *mut u8);
                c_free((*pb).nodes[i].visuals as *mut u8);
            }
            c_free(pb as *mut u8);
            (*d).film_playback = core::ptr::null_mut();
        }
        for i in 1..DG_SPRITES as usize {
            (*d).sprites[i].film_instance = 0;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_reset(d: *mut dg_runtime_t, channel: u32) {
    unsafe {
        if channel == 0 || channel >= DG_SPRITES {
            return;
        }
        let pb = film_playback(d);
        if !pb.is_null() {
            for i in 0..FILM_NODE_LIMIT {
                let node = &(*pb).nodes[i];
                if node.member != 0 && node.parent == 0 && u32::from(node.channel) == channel {
                    film_drop(d, (i + 1) as u32);
                }
            }
        }
        (*d).sprites[channel as usize].film_instance = 0;
    }
}

unsafe fn film_allocate(
    d: *mut dg_runtime_t,
    member: u32,
    parent: u32,
    channel: u32,
    root: u32,
    pose: u32,
) -> *mut FilmNode {
    unsafe {
        if (*d).film_playback.is_null() {
            (*d).film_playback =
                c_calloc(1, core::mem::size_of::<FilmPlayback>()) as *mut dg_film_playback;
        }
        let pb = film_playback(d);
        if pb.is_null() {
            dg_error(
                d,
                c"film instances".as_ptr(),
                c"allocation failed".as_ptr(),
            );
            return core::ptr::null_mut();
        }
        for i in 0..FILM_NODE_LIMIT {
            if (*pb).nodes[i].member == 0 {
                if (*pb).generation == 0x7fff_ffff {
                    dg_error(
                        d,
                        c"film generation".as_ptr(),
                        c"counter exhausted".as_ptr(),
                    );
                    return core::ptr::null_mut();
                }
                (*pb).generation += 1;
                let node = &mut (*pb).nodes[i] as *mut FilmNode;
                core::ptr::write_bytes(node, 0, 1);
                (*node).member = member;
                (*node).generation = (*pb).generation;
                (*node).parent = parent as u16;
                (*node).channel = channel as u16;
                (*node).root = root as u16;
                (*node).pose = pose as u16;
                return node;
            }
        }
        dg_error(
            d,
            c"film instances".as_ptr(),
            c"capacity exceeded".as_ptr(),
        );
        core::ptr::null_mut()
    }
}

unsafe fn film_root(d: *mut dg_runtime_t, channel: u32) -> *mut FilmNode {
    unsafe {
        if channel == 0 || channel >= DG_SPRITES {
            return core::ptr::null_mut();
        }
        let sprite = &mut (*d).sprites[channel as usize] as *mut dg_sprite_t;
        let member = dg_member(d, (*sprite).value.member);
        if member.is_null()
            || (*member).type_ != 2
            || (*member).source_xtra != 0
            || (*member).film_count == 0
        {
            return core::ptr::null_mut();
        }
        let mut node = film_node(d, u32::from((*sprite).film_instance));
        if !node.is_null() && (*node).member != (*member).id {
            dg_film_reset(d, channel);
            node = core::ptr::null_mut();
        }
        if node.is_null() {
            node = film_allocate(
                d,
                (*member).id,
                0,
                channel,
                channel,
                dg_film_pose(member, sprite),
            );
            if !node.is_null() {
                (*sprite).film_instance = film_node_id(d, node) as u16;
            }
        }
        node
    }
}

#[inline]
unsafe fn film_next_pose(member: *const dg_member_t, pose: u32) -> u32 {
    unsafe {
        let fc = u32::from((*member).film_count);
        if (*member).film_loop != 0 {
            (pose + 1) % fc
        } else {
            pose + u32::from(pose + 1 < fc)
        }
    }
}

unsafe fn film_sync_node(d: *mut dg_runtime_t, id: u32, advance: bool, depth: u32) -> bool {
    unsafe {
        let node = film_node(d, id);
        if node.is_null() || (*(*d).values).failed {
            return false;
        }
        if depth >= 16 {
            dg_error(
                d,
                c"film nesting".as_ptr(),
                c"temporal recursion exceeds sixteen active levels".as_ptr(),
            );
            return false;
        }
        let member = dg_member(d, (*node).member);
        if member.is_null() {
            return false;
        }
        let parent = if (*node).parent != 0 {
            FILM_NODE_PARENT | id
        } else {
            u32::from((*node).channel)
        };
        let mut channels = dg_film_channels(d, member, u32::from((*node).pose), parent);
        let mut existing = [0u16; DG_SPRITES as usize];
        let pb = film_playback(d);
        for i in 0..FILM_NODE_LIMIT {
            let child = &(*pb).nodes[i];
            if child.member != 0 && u32::from(child.parent) == id {
                existing[usize::from(child.channel)] = (i + 1) as u16;
                // A sparse expanded frame can omit a formerly occupied channel. It
                // must still be visited once so its old instance is retired.
                dg_film_channels_add(&mut channels, u32::from(child.channel));
            }
        }
        loop {
            let channel = dg_film_channels_next(&mut channels);
            if channel == 0 || (*(*d).values).failed {
                break;
            }
            let mut layer: dg_film_layer_t = core::mem::zeroed();
            let has = dg_film_child_layer(d, parent, channel, &mut layer);
            let mut child = if has {
                dg_member(d, layer.value.member)
            } else {
                core::ptr::null()
            };
            if !child.is_null()
                && ((*child).type_ != 2 || (*child).source_xtra != 0 || (*child).film_count == 0)
            {
                child = core::ptr::null();
            }
            let mut nested = film_node(d, u32::from(existing[channel as usize]));
            if !nested.is_null() && (child.is_null() || (*nested).member != (*child).id) {
                film_drop(d, film_node_id(d, nested));
                nested = core::ptr::null_mut();
            }
            if child.is_null() {
                continue;
            }
            let fresh = nested.is_null();
            if fresh {
                let mut pose = u32::from((*node).pose) + 1;
                let fc = u32::from((*child).film_count);
                if pose >= fc {
                    pose = if (*child).film_loop != 0 {
                        pose % fc
                    } else {
                        fc - 1
                    };
                }
                nested = film_allocate(d, (*child).id, id, channel, u32::from((*node).root), pose);
                if nested.is_null() {
                    return false;
                }
            } else if advance && !(*nested).paused {
                let pose = film_next_pose(child, u32::from((*nested).pose));
                (*nested).pose = pose as u16;
            }
            film_sync_node(d, film_node_id(d, nested), advance && !fresh, depth + 1);
        }
        film_visual_refresh(d, node)
    }
}

unsafe fn film_mark_presented(d: *mut dg_runtime_t, id: u32) {
    unsafe {
        let node = film_node(d, id);
        if node.is_null() {
            return;
        }
        (*node).presented = true;
        let pb = film_playback(d);
        for i in 0..FILM_NODE_LIMIT {
            if (*pb).nodes[i].member != 0 && u32::from((*pb).nodes[i].parent) == id {
                film_mark_presented(d, (i + 1) as u32);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_prepare(
    d: *mut dg_runtime_t,
    parent: u32,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
) -> u32 {
    unsafe {
        if member.is_null() || (*member).source_xtra != 0 || (*member).type_ != 2 {
            return 0;
        }
        let node = if parent > 0
            && parent < DG_SPRITES
            && core::ptr::eq(sprite, &(*d).sprites[parent as usize])
        {
            film_root(d, parent)
        } else {
            film_node(d, u32::from((*sprite).film_instance))
        };
        if node.is_null() {
            return 0;
        }
        if (*node).parent == 0 {
            (*node).pose = dg_film_pose(member, sprite) as u16;
        }
        let id = film_node_id(d, node);
        film_sync_node(d, id, false, 0);
        if (*node).parent != 0 {
            FILM_NODE_PARENT | id
        } else {
            u32::from((*node).channel)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_visual_state(
    d: *mut dg_runtime_t,
    parent: u32,
    sprite: *const dg_sprite_t,
    member: *const dg_member_t,
    instance: *mut u32,
    revision: *mut u32,
) -> bool {
    unsafe {
        let context = dg_film_prepare(d, parent, sprite, member);
        let node = film_node(d, film_parent_id(d, context));
        if node.is_null() || (*(*d).values).failed {
            return false;
        }
        *instance = (*node).generation;
        *revision = (*node).visual_revision;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn film_picture_changed(
    d: *mut dg_runtime_t,
    sprite: *const dg_sprite_t,
) -> bool {
    unsafe {
        let node = film_node(d, u32::from((*sprite).film_instance));
        if node.is_null() {
            return false;
        }
        let member = dg_member(d, (*node).member);
        if (*node).parent == 0 && u32::from((*node).pose) != dg_film_pose(member, sprite) {
            dg_film_prepare(d, u32::from((*node).channel), sprite, member);
        }
        (*node).visual_revision != (*node).staged_revision
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn film_picture_committed(
    d: *mut dg_runtime_t,
    sprite: *const dg_sprite_t,
) {
    unsafe {
        let node = film_node(d, u32::from((*sprite).film_instance));
        if !node.is_null() {
            (*node).staged_revision = (*node).visual_revision;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_films_present(d: *mut dg_runtime_t, advance_roots: bool) {
    unsafe {
        let limit = crate::c_helpers::dg_p_sprite_limit(&(*d).profile);
        let words = limit.div_ceil(32) as usize;
        for word in 0..words {
            let mut bits = (*d).film_channels[word];
            while bits != 0 {
                if (*(*d).values).failed {
                    return;
                }
                let bit = bits.trailing_zeros();
                bits &= bits - 1;
                let channel = (word as u32) * 32 + bit;
                if channel == 0 || channel >= limit {
                    continue;
                }
                if (*d).sprites[channel as usize].value.type_ == 0 {
                    continue;
                }
                let node = film_root(d, channel);
                if node.is_null() {
                    continue;
                }
                let sprite = &mut (*d).sprites[channel as usize] as *mut dg_sprite_t;
                let member = dg_member(d, (*node).member);
                let existed = (*node).presented;
                let previous_pose = u32::from((*node).pose);
                if advance_roots && existed && !(*sprite).film_paused {
                    (*sprite).film_frame = film_next_pose(member, dg_film_pose(member, sprite));
                }
                (*node).pose = dg_film_pose(member, sprite) as u16;
                let id = film_node_id(d, node);
                let changed = film_sync_node(d, id, existed, 0);
                film_mark_presented(d, id);
                if !existed
                    || changed
                    || ((*member).film_tracks.is_null()
                        && (*member).film_frames.is_null()
                        && previous_pose != u32::from((*node).pose))
                {
                    film_visual_changed(d, channel);
                }
            }
        }
    }
}

unsafe fn film_ref_node(d: *mut dg_runtime_t, reference: lv_t) -> *mut FilmNode {
    unsafe {
        let id = if lv_type(reference) == LV_NUMBER {
            lv_integer((*d).values, reference) as u32
        } else {
            lv_id(reference) as u32
        };
        if (id & DG_CHILD_SPRITE) == 0 {
            return film_root(d, id);
        }
        let parent = film_child_parent(reference);
        let channel = film_child_channel(reference);
        let owner = film_node(d, film_parent_id(d, parent));
        if owner.is_null() {
            return core::ptr::null_mut();
        }
        let owner_id = film_node_id(d, owner);
        let pb = film_playback(d);
        for i in 0..FILM_NODE_LIMIT {
            let node = &mut (*pb).nodes[i] as *mut FilmNode;
            if (*node).member != 0
                && u32::from((*node).parent) == owner_id
                && u32::from((*node).channel) == channel
            {
                return node;
            }
        }
        core::ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_tell(
    d: *mut dg_runtime_t,
    reference: lv_t,
    channel: u32,
) -> lv_t {
    unsafe {
        let mut id = lv_id(reference) as u32;
        let node = film_ref_node(d, reference);
        if channel == 0 || channel >= DG_SPRITES {
            dg_error(
                d,
                c"film sprite tell channel".as_ptr(),
                c"outside profile".as_ptr(),
            );
            return 0;
        }
        if node.is_null() {
            return lv_make(LV_SPRITE, channel as i32);
        }
        if (id & DG_CHILD_SPRITE) != 0 {
            id = film_node_id(d, node);
            return lv_make(
                LV_SPRITE,
                (DG_CHILD_SPRITE | FILM_NODE_REF | (id << DG_CHILD_SHIFT) | channel) as i32,
            );
        }
        lv_make(
            LV_SPRITE,
            (DG_CHILD_SPRITE | (id << DG_CHILD_SHIFT) | channel) as i32,
        )
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_frame(
    d: *mut dg_runtime_t,
    reference: lv_t,
    last: bool,
) -> u32 {
    unsafe {
        let node = film_ref_node(d, reference);
        if node.is_null() {
            return 0;
        }
        let member = dg_member(d, (*node).member);
        if last {
            u32::from((*member).film_count)
        } else if (*node).parent != 0 {
            u32::from((*node).pose) + 1
        } else {
            dg_film_pose(member, &(*d).sprites[usize::from((*node).channel)]) + 1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_last_channel(d: *mut dg_runtime_t, reference: lv_t) -> u32 {
    unsafe {
        let node = film_ref_node(d, reference);
        if node.is_null() {
            return 0;
        }
        let member = dg_member(d, (*node).member);
        let mut last = 0u32;
        for i in 0..usize::from((*member).film_track_count) {
            let ch = u32::from((*(*member).film_tracks.add(i)).channel);
            if ch > last {
                last = ch;
            }
        }
        if !(*member).film_frames.is_null() {
            for f in 0..usize::from((*member).film_count) {
                let frame = &*(*member).film_frames.add(f);
                for i in 0..usize::from(frame.count) {
                    let ch = u32::from((*frame.layers.add(i)).channel);
                    if ch > last {
                        last = ch;
                    }
                }
            }
        }
        last
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_go(
    d: *mut dg_runtime_t,
    reference: lv_t,
    frame: u32,
) -> bool {
    unsafe {
        let node = film_ref_node(d, reference);
        if node.is_null() {
            return false;
        }
        let member = dg_member(d, (*node).member);
        if frame == 0 {
            return true;
        }
        let previous_pose = u32::from((*node).pose);
        let existed = (*node).presented;
        let fc = u32::from((*member).film_count);
        (*node).pose = (if frame <= fc { frame - 1 } else { fc - 1 }) as u16;
        if (*node).parent == 0 {
            (*d).sprites[usize::from((*node).channel)].film_frame = u32::from((*node).pose);
        }
        let id = film_node_id(d, node);
        let changed = film_sync_node(d, id, existed, 0);
        film_mark_presented(d, id);
        if !existed
            || changed
            || ((*member).film_tracks.is_null()
                && (*member).film_frames.is_null()
                && previous_pose != u32::from((*node).pose))
        {
            film_visual_changed(d, u32::from((*node).root));
        }
        true
    }
}

unsafe fn film_node_sound(
    d: *mut dg_runtime_t,
    id: u32,
    channel: u32,
    pose: *mut u32,
    source: *mut u32,
    depth: u32,
) -> u32 {
    unsafe {
        let node = film_node(d, id);
        if node.is_null() || depth >= 16 {
            return 0;
        }
        let member = dg_member(d, (*node).member);
        if member.is_null() || ((*member).film_flags & 8) == 0 {
            return 0;
        }
        let mut sound = if !(*member).film_sounds.is_null() {
            *(*member)
                .film_sounds
                .add(usize::from((*node).pose) * 2 + channel as usize)
        } else {
            0
        };
        if sound != 0 {
            *pose = u32::from((*node).pose);
            *source = (*node).generation;
            return sound;
        }
        let pb = film_playback(d);
        let mut highest = DG_SPRITES;
        while highest != 0 {
            let mut selected: *mut FilmNode = core::ptr::null_mut();
            for i in 0..FILM_NODE_LIMIT {
                let child = &mut (*pb).nodes[i] as *mut FilmNode;
                if (*child).member != 0
                    && u32::from((*child).parent) == id
                    && u32::from((*child).channel) < highest
                    && (selected.is_null() || (*child).channel > (*selected).channel)
                {
                    selected = child;
                }
            }
            if selected.is_null() {
                break;
            }
            highest = u32::from((*selected).channel);
            sound = film_node_sound(
                d,
                film_node_id(d, selected),
                channel,
                pose,
                source,
                depth + 1,
            );
            if sound != 0 {
                return sound;
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_film_sound(
    d: *mut dg_runtime_t,
    root: u32,
    channel: u32,
    pose: *mut u32,
    source: *mut u32,
) -> u32 {
    unsafe {
        *pose = 0;
        *source = 0;
        if root == 0 || root >= DG_SPRITES || channel >= 2 {
            return 0;
        }
        let member = dg_member(d, (*d).sprites[root as usize].value.member);
        if member.is_null()
            || ((*member).film_flags & 8) == 0
            || (*member).type_ != 2
            || (*member).film_count == 0
        {
            return 0;
        }
        // Allocating the root establishes identity without presenting it or creating
        // descendants. The first sound selection and all later selections therefore
        // use the same generation, including before the first render.
        let node = film_root(d, root);
        if node.is_null() {
            return 0;
        }
        if (*node).presented {
            return film_node_sound(d, film_node_id(d, node), channel, pose, source, 0);
        }
        *pose = dg_film_pose(member, &(*d).sprites[root as usize]);
        *source = (*node).generation;
        if !(*member).film_sounds.is_null() {
            *(*member)
                .film_sounds
                .add((*pose as usize) * 2 + channel as usize)
        } else {
            0
        }
    }
}
