//! Linked movie sprites and Movie-in-a-Window (MIAW) runtimes.
//!
//! Replaces `runtime/director/linked_windows.c` and `runtime/director/linked_geometry.h`.

use core::ffi::{c_char, c_int, c_uint, c_void};
use core::mem::size_of;
use core::ptr;

use crate::c_abi::{
    DG_FILES, DG_SERVICE_BUDGET, DG_SOUND_CHANNELS, DG_SPRITES, LN_FRAME, LN_GOTOANDPLAY,
    LN_GOTOANDSTOP, LN_GOTOFRAME, LN_PLAY, LN_PLAYING, LN_REWIND, LN_SPRITE_GO, LN_STOP,
    LN_TELL_END, LN_TELL_STAGE, LN_TELL_WINDOW, LV_FIELD, LV_FRAMES, LV_MEMBER, LV_PROPLIST,
    LV_ROOTS, LV_SHARED, LV_SOUND, LV_SPRITE, LV_STACK_SLOTS, LV_STRING, LV_SYMBOL, LV_VOID,
    LV_WINDOW, d10_stage_uses, d10_window_share, dg_basename, dg_enter, dg_error, dg_event,
    dg_films_dispose, dg_flash_dispose, dg_frame_number, dg_hit, dg_images_dispose, dg_key,
    dg_linked_child, dg_linked_state, dg_loaded, dg_member, dg_member_t, dg_movie_t, dg_profile_t,
    dg_quad_uv, dg_runtime_t, dg_seek, dg_service, dg_sound_host, dg_sprite_event, dg_sprite_quad,
    dg_sprite_t, dg_stop_sounds, dg_tick, dg_transition_ready, dg_update_stage, lv_at, lv_count,
    lv_cstr, lv_fail, lv_frame_t, lv_movie_t, lv_num, lv_root_span_t, lv_run, lv_runtime_t, lv_t,
};
use crate::c_alloc::{c_calloc, c_free};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, dg_id_file, lv_id, lv_make, lv_name_id, lv_type, write_c_buf,
};

const DG_LINKED_LIMIT: u32 = 8;
const DG_LINKED_DEPTH: u32 = 4;

#[inline]
fn dg_p_d7_up(p: &dg_profile_t) -> bool {
    p.version >= 700
}

/// Macromedia Using Director MX2004, p203: Scale fits the sprite rectangle;
/// Crop retains the movie's default dimensions, optionally centered in that
/// rectangle. The on-disk flags (noCrop=2, center=1) are format facts checked
/// against clean ScummVM 41ac2b31847622d0662d22c03fe6979e3b43cfbc.
/// Both painting and input start in normalized sprite-quad coordinates.
#[inline]
pub fn dg_linked_uv(member: &dg_member_t, sprite: &dg_sprite_t, u: &mut f32, v: &mut f32) -> bool {
    if (member.linked_flags & 2) == 0 {
        let width = if sprite.stretch {
            f32::from(sprite.value.width)
        } else {
            f32::from(member.width)
        };
        let height = if sprite.stretch {
            f32::from(sprite.value.height)
        } else {
            f32::from(member.height)
        };
        if member.width == 0 || member.height == 0 || width <= 0.0 || height <= 0.0 {
            return false;
        }
        let mw = f32::from(member.width);
        let mh = f32::from(member.height);
        let left = if (member.linked_flags & 1) != 0 {
            (width - mw) / 2.0
        } else {
            0.0
        };
        let top = if (member.linked_flags & 1) != 0 {
            (height - mh) / 2.0
        } else {
            0.0
        };
        *u = (*u * width - left) / mw;
        *v = (*v * height - top) / mh;
    }
    *u >= 0.0 && *u < 1.0 && *v >= 0.0 && *v < 1.0
}

#[repr(C)]
struct LinkedState {
    roots_span: lv_root_span_t,
    stack_span: lv_root_span_t,
    self_span: lv_root_span_t,
    roots: [lv_t; LV_ROOTS as usize],
    stack: [lv_t; LV_STACK_SLOTS as usize],
    self_: [lv_t; (LV_FRAMES + 2) as usize],
    frames: [lv_frame_t; LV_FRAMES as usize],
    depth: u32,
    shared_count: u32,
    current: *const lv_movie_t,
    shared: [*const lv_movie_t; LV_SHARED as usize],
    result: lv_t,
    the_result: lv_t,
    yielded: bool,
    aborted: bool,
    window_modal: bool,
}

#[repr(C)]
struct LinkedChild {
    next: *mut LinkedChild,
    runtime: *mut dg_runtime_t,
    channel: u32,
    member: u32,
}

unsafe fn copy_stem(dst: &mut [c_char], path: *const c_char) {
    unsafe {
        let base = cstr_bytes(dg_basename(path));
        write_c_buf(dst, base);
        let len = cstr_bytes(dst.as_ptr()).len();
        if let Some(pos) = dst[..len].iter().rposition(|&b| b == b'.' as c_char) {
            dst[pos] = 0;
        }
    }
}

/// Global script/member references may point into a parent or sibling movie.
/// Resolve their immutable descriptors without changing implicit movie lookup.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_loaded(
    d: *const dg_runtime_t,
    file: c_uint,
    code: *const lv_movie_t,
) -> *const dg_movie_t {
    unsafe {
        for i in 0..(*d).loaded_count as usize {
            let m = (*d).loaded[i];
            if (file != 0 && u32::from((*m).id) == file)
                || (!code.is_null() && (*m).code == code)
            {
                return m;
            }
        }
        let mut c = (*d).linked_children as *const LinkedChild;
        while !c.is_null() {
            let found = linked_loaded((*c).runtime, file, code);
            if !found.is_null() {
                return found;
            }
            c = (*c).next;
        }
        ptr::null()
    }
}

unsafe fn linked_state_new(d: *mut dg_runtime_t) -> bool {
    unsafe {
        if !(*d).linked_state.is_null() {
            return true;
        }
        let s = c_calloc(1, size_of::<LinkedState>()) as *mut LinkedState;
        if s.is_null() {
            lv_fail(
                (*d).values,
                c"linked movie interpreter allocation failed".as_ptr(),
            );
            return false;
        }
        (*d).linked_state = s as *mut dg_linked_state;
        let r = (*d).values;
        ptr::addr_of_mut!((*s).roots_span).write(lv_root_span_t {
            next: (*r).external_roots,
            values: ptr::addr_of!((*s).roots) as *const lv_t,
            count: LV_ROOTS,
        });
        ptr::addr_of_mut!((*s).stack_span).write(lv_root_span_t {
            next: ptr::addr_of_mut!((*s).roots_span),
            values: ptr::addr_of!((*s).stack) as *const lv_t,
            count: 0,
        });
        ptr::addr_of_mut!((*s).self_span).write(lv_root_span_t {
            next: ptr::addr_of_mut!((*s).stack_span),
            values: ptr::addr_of!((*s).self_) as *const lv_t,
            count: 0,
        });
        (*r).external_roots = ptr::addr_of_mut!((*s).self_span);
        true
    }
}

unsafe fn linked_save(d: *mut dg_runtime_t) {
    unsafe {
        let r = (*d).values;
        let s = (*d).linked_state as *mut LinkedState;
        (*s).depth = (*r).depth;
        (*s).current = (*r).current;
        (*s).shared_count = (*r).shared_count;
        (*s).result = (*r).result;
        (*s).the_result = (*r).the_result;
        (*s).yielded = (*r).yielded;
        (*s).aborted = (*r).aborted;
        ptr::copy_nonoverlapping(
            (*r).roots.as_ptr(),
            ptr::addr_of_mut!((*s).roots) as *mut lv_t,
            LV_ROOTS as usize,
        );
        ptr::copy_nonoverlapping(
            (*r).shared.as_ptr(),
            ptr::addr_of_mut!((*s).shared) as *mut *const lv_movie_t,
            LV_SHARED as usize,
        );
        ptr::copy_nonoverlapping(
            (*r).frames.as_ptr(),
            ptr::addr_of_mut!((*s).frames) as *mut lv_frame_t,
            (*r).depth as usize,
        );
        let mut used: u32 = 0;
        let stack_base = (*r).stack.as_ptr();
        let self_ptr = ptr::addr_of_mut!((*s).self_) as *mut lv_t;
        for i in 0..(*r).depth as usize {
            let f = ptr::addr_of!((*r).frames[i]);
            let temps_off = (*f).temps.offset_from(stack_base) as u32;
            let end = temps_off.wrapping_add((*f).temp_count.max((*f).temp_extent));
            if used < end {
                used = end;
            }
            *self_ptr.add(i) = (*f).self_;
        }
        ptr::copy_nonoverlapping(
            stack_base,
            ptr::addr_of_mut!((*s).stack) as *mut lv_t,
            used as usize,
        );
        (*s).stack_span.count = used;
        let depth = (*r).depth as usize;
        *self_ptr.add(depth) = (*r).result;
        *self_ptr.add(depth + 1) = (*r).the_result;
        (*s).self_span.count = (*r).depth + 2;
    }
}

unsafe fn linked_restore(d: *mut dg_runtime_t) {
    unsafe {
        let r = (*d).values;
        let s = (*d).linked_state as *const LinkedState;
        (*r).depth = (*s).depth;
        (*r).current = (*s).current;
        (*r).shared_count = (*s).shared_count;
        (*r).result = (*s).result;
        (*r).the_result = (*s).the_result;
        (*r).yielded = (*s).yielded;
        (*r).aborted = (*s).aborted;
        (*r).context = d as *mut c_void;
        ptr::copy_nonoverlapping(
            ptr::addr_of!((*s).roots) as *const lv_t,
            (*r).roots.as_mut_ptr(),
            LV_ROOTS as usize,
        );
        ptr::copy_nonoverlapping(
            ptr::addr_of!((*s).shared) as *const *const lv_movie_t,
            (*r).shared.as_mut_ptr(),
            LV_SHARED as usize,
        );
        ptr::copy_nonoverlapping(
            ptr::addr_of!((*s).frames) as *const lv_frame_t,
            (*r).frames.as_mut_ptr(),
            (*s).depth as usize,
        );
        ptr::copy_nonoverlapping(
            ptr::addr_of!((*s).stack) as *const lv_t,
            (*r).stack.as_mut_ptr(),
            (*s).stack_span.count as usize,
        );
        // Resolution caches depend on which movies supply script/global handlers.
        ptr::write_bytes((*r).call_cache.as_mut_ptr(), 0, (*r).call_cache.len());
        (*r).call_generation = (*r).call_generation.wrapping_add(1);
        (*r).name_id_for = ptr::null();
        (*r).symbol_for = ptr::null();
    }
}

unsafe fn linked_find(d: *const dg_runtime_t, channel: u32) -> *mut LinkedChild {
    unsafe {
        let mut c = (*d).linked_children as *mut LinkedChild;
        while !c.is_null() {
            if (*c).channel == channel {
                return c;
            }
            c = (*c).next;
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_linked_movie(
    d: *const dg_runtime_t,
    channel: c_uint,
) -> *const dg_runtime_t {
    unsafe {
        let child = linked_find(d, channel);
        if !child.is_null() {
            (*child).runtime
        } else {
            ptr::null()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_linked_begin(
    d: *mut dg_runtime_t,
    channel: c_uint,
) -> *mut dg_runtime_t {
    unsafe {
        if (*(*d).values).context != d as *mut c_void {
            lv_fail((*d).values, c"linked movie context mismatch".as_ptr());
            return ptr::null_mut();
        }
        let child = linked_find(d, channel);
        if child.is_null() || (*d).linked_state.is_null() {
            return ptr::null_mut();
        }
        linked_save(d);
        linked_restore((*child).runtime);
        (*child).runtime
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_linked_end(d: *mut dg_runtime_t) {
    unsafe {
        let child = (*(*d).values).context as *mut dg_runtime_t;
        if child == d || (*d).linked_state.is_null() {
            return;
        }
        if child.is_null() || (*child).linked_parent != d {
            lv_fail((*d).values, c"linked movie restore mismatch".as_ptr());
            return;
        }
        linked_save(child);
        linked_restore(d);
    }
}

unsafe fn linked_unroot(r: *mut lv_runtime_t, span: *mut lv_root_span_t) {
    unsafe {
        let mut p = ptr::addr_of_mut!((*r).external_roots);
        while !(*p).is_null() && *p != span {
            p = ptr::addr_of_mut!((**p).next);
        }
        if !(*p).is_null() {
            *p = (*span).next;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_linked_dispose(d: *mut dg_runtime_t) {
    unsafe {
        window_dispose(d);
        dg_flash_dispose(d);
        if !(*d).linked_parent.is_null() || !(*d).window_parent.is_null() {
            dg_stop_sounds(d);
        }
        while !(*d).linked_children.is_null() {
            let c = (*d).linked_children as *mut LinkedChild;
            (*d).linked_children = (*c).next as *mut dg_linked_child;
            let rt = (*c).runtime;
            dg_linked_dispose(rt);
            dg_films_dispose(rt);
            dg_images_dispose(rt);
            c_free(rt as *mut u8);
            c_free(c as *mut u8);
        }
        let s = (*d).linked_state as *mut LinkedState;
        if !s.is_null() {
            linked_unroot((*d).values, ptr::addr_of_mut!((*s).self_span));
            linked_unroot((*d).values, ptr::addr_of_mut!((*s).stack_span));
            linked_unroot((*d).values, ptr::addr_of_mut!((*s).roots_span));
            c_free(s as *mut u8);
            (*d).linked_state = ptr::null_mut();
        }
    }
}

unsafe fn linked_libraries_walk(
    parent: *mut dg_runtime_t,
    movie: *const dg_movie_t,
    root: u32,
    shared: &mut [*const dg_movie_t],
    count: &mut u32,
) -> bool {
    unsafe {
        for i in 0..(*movie).cast_count as usize {
            let id = u32::from((*(*movie).casts.add(i)).file);
            if id == 0 || id == u32::from((*movie).id) || id == root {
                continue;
            }
            let mut found = false;
            for j in 0..*count as usize {
                if u32::from((*shared[j]).id) == id {
                    found = true;
                }
            }
            if found {
                continue;
            }
            if *count >= DG_FILES - 1 || *count >= LV_SHARED {
                lv_fail(
                    (*parent).values,
                    c"linked movie external cast capacity".as_ptr(),
                );
                return false;
            }
            let cast = if let Some(find_movie) = (*parent).platform.find_movie {
                find_movie((*parent).context, ptr::null(), id)
            } else {
                ptr::null()
            };
            if cast.is_null() {
                lv_fail(
                    (*parent).values,
                    c"linked movie external cast missing".as_ptr(),
                );
                return false;
            }
            shared[*count as usize] = cast;
            *count += 1;
            if !linked_libraries_walk(parent, cast, root, shared, count) {
                return false;
            }
        }
        true
    }
}

unsafe fn linked_libraries(
    parent: *mut dg_runtime_t,
    movie: *const dg_movie_t,
    shared: &mut [*const dg_movie_t],
    count: &mut u32,
) -> bool {
    unsafe { linked_libraries_walk(parent, movie, u32::from((*movie).id), shared, count) }
}

unsafe fn linked_count(d: *const dg_runtime_t) -> u32 {
    unsafe {
        let mut count: u32 = 0;
        let mut c = (*d).linked_children as *const LinkedChild;
        while !c.is_null() {
            count += 1 + linked_count((*c).runtime);
            c = (*c).next;
        }
        count
    }
}

unsafe fn linked_create(
    parent: *mut dg_runtime_t,
    channel: u32,
    member: *const dg_member_t,
) -> *mut LinkedChild {
    unsafe {
        if (*member).width == 0 || (*member).height == 0 {
            lv_fail((*parent).values, c"linked movie has empty bounds".as_ptr());
            return ptr::null_mut();
        }
        let mut host = parent;
        while !(*host).linked_parent.is_null() {
            host = (*host).linked_parent;
        }
        if (*host).linked_next_instance >= u32::MAX / DG_SPRITES - 1 {
            lv_fail(
                (*parent).values,
                c"linked movie instance identity exhausted".as_ptr(),
            );
            return ptr::null_mut();
        }
        if linked_count(host) >= DG_LINKED_LIMIT || (*parent).linked_depth >= DG_LINKED_DEPTH {
            lv_fail(
                (*parent).values,
                c"linked movie nesting or instance capacity exceeded".as_ptr(),
            );
            return ptr::null_mut();
        }
        let movie = if (*member).linked_movie != 0 {
            if let Some(find_movie) = (*parent).platform.find_movie {
                find_movie((*parent).context, ptr::null(), u32::from((*member).linked_movie))
            } else {
                ptr::null()
            }
        } else {
            ptr::null()
        };
        if movie.is_null() {
            lv_fail(
                (*parent).values,
                c"linked movie target unavailable".as_ptr(),
            );
            return ptr::null_mut();
        }
        let mut p: *const dg_runtime_t = parent;
        while !p.is_null() {
            if !(*p).movie.is_null() && (*(*p).movie).id == (*movie).id {
                lv_fail((*parent).values, c"recursive linked movie".as_ptr());
                return ptr::null_mut();
            }
            p = (*p).linked_parent;
        }
        let mut shared = [ptr::null::<dg_movie_t>(); DG_FILES as usize];
        let mut shared_count: u32 = 0;
        if !linked_libraries(parent, movie, &mut shared, &mut shared_count)
            || !linked_state_new(parent)
        {
            return ptr::null_mut();
        }
        let entry = c_calloc(1, size_of::<LinkedChild>()) as *mut LinkedChild;
        let child = if !entry.is_null() {
            c_calloc(1, size_of::<dg_runtime_t>()) as *mut dg_runtime_t
        } else {
            ptr::null_mut()
        };
        if child.is_null() {
            c_free(entry as *mut u8);
            lv_fail(
                (*parent).values,
                c"linked movie allocation failed".as_ptr(),
            );
            return ptr::null_mut();
        }
        (*child).values = (*parent).values;
        (*child).platform = (*parent).platform;
        (*child).context = (*parent).context;
        (*child).profile = (*parent).profile;
        (*child).linked_parent = parent;
        (*child).linked_depth = (*parent).linked_depth + 1;
        (*host).linked_next_instance += 1;
        (*child).linked_instance = (*host).linked_next_instance;
        (*child).linked_flags = (*member).linked_flags;
        (*child).ticks = (*parent).ticks;
        (*child).clock = (*parent).clock;
        (*child).sound_level = (*parent).sound_level;
        (*child).color_depth = (*parent).color_depth;
        (*child).float_precision = (*parent).float_precision;
        (*child).idle_handler_period = if dg_p_d7_up(&(*parent).profile) { 1 } else { 0 };
        for ch in 0..DG_SOUND_CHANNELS as usize {
            (*child).channel_volume[ch] = (*parent).channel_volume[ch];
        }
        if ((*member).linked_flags & 8) == 0 {
            (*child).platform.sound = None;
            (*child).platform.sound_busy = None;
            (*child).platform.sound_pause = None;
            (*child).platform.sound_position = None;
            (*child).platform.stream_duration = None;
            (*child).platform.sound_break_loop = None;
            (*child).platform.play_file = None;
        }
        if !linked_state_new(child) {
            c_free(child as *mut u8);
            c_free(entry as *mut u8);
            return ptr::null_mut();
        }
        (*entry).runtime = child;
        (*entry).channel = channel;
        (*entry).member = (*member).id;
        (*entry).next = (*parent).linked_children as *mut LinkedChild;
        (*parent).linked_children = entry as *mut dg_linked_child;
        linked_save(parent);
        linked_restore(child);
        let ok = dg_enter(child, movie, 1, shared.as_ptr(), shared_count);
        linked_save(child);
        linked_restore(parent);
        if !ok {
            return ptr::null_mut();
        }
        (*parent).visual_revision = (*parent).visual_revision.wrapping_add(1);
        entry
    }
}

unsafe fn linked_remove(parent: *mut dg_runtime_t, link: *mut *mut LinkedChild) {
    unsafe {
        let entry = *link;
        // Finish the child's sprite/movie lifecycle in its own context before its
        // roots and frame continuations are released. Suspended handlers are ended.
        let child = dg_linked_begin(parent, (*entry).channel);
        if !child.is_null() {
            (*(*child).values).depth = 0;
            for i in 1..DG_SPRITES {
                if (*(*child).values).failed {
                    break;
                }
                if (*child).sprites[i as usize].value.type_ != 0
                    && dg_sprite_event(child, c"endsprite".as_ptr(), i, 0)
                {
                    lv_run((*child).values, DG_SERVICE_BUDGET);
                }
                (*(*child).values).depth = 0;
            }
            if dg_event(child, c"stopmovie".as_ptr(), 0) {
                lv_run((*child).values, DG_SERVICE_BUDGET);
            }
            (*(*child).values).depth = 0;
            dg_stop_sounds(child);
            dg_linked_end(parent);
        }
        *link = (*entry).next;
        if (*parent).linked_focus == (*entry).channel {
            (*parent).linked_focus = 0;
        }
        let rt = (*entry).runtime;
        dg_linked_dispose(rt);
        dg_films_dispose(rt);
        dg_images_dispose(rt);
        c_free(rt as *mut u8);
        c_free(entry as *mut u8);
        (*parent).visual_revision = (*parent).visual_revision.wrapping_add(1);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_reset(d: *mut dg_runtime_t) {
    unsafe {
        while !(*d).linked_children.is_null() {
            linked_remove(
                d,
                ptr::addr_of_mut!((*d).linked_children) as *mut *mut LinkedChild,
            );
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_reset_member(d: *mut dg_runtime_t, member: u32) {
    unsafe {
        let mut link = ptr::addr_of_mut!((*d).linked_children) as *mut *mut LinkedChild;
        while !(*link).is_null() {
            if (**link).member == member {
                linked_remove(d, link);
            } else {
                link = ptr::addr_of_mut!((**link).next);
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_update(parent: *mut dg_runtime_t, budget: c_uint) -> bool {
    unsafe {
        let r = (*parent).values;
        let mut any = false;
        for word in 0..((DG_SPRITES + 31) / 32) as usize {
            any |= (*parent).linked_channels[word] != 0;
        }
        if !any && (*parent).linked_children.is_null() {
            return !(*r).failed;
        }
        let mut link = ptr::addr_of_mut!((*parent).linked_children) as *mut *mut LinkedChild;
        while !(*link).is_null() {
            let entry = *link;
            let s = ptr::addr_of!((*parent).sprites[(*entry).channel as usize]);
            let m = dg_member(parent, (*s).value.member);
            if (*s).value.type_ == 0
                || !(*s).visible
                || m.is_null()
                || (*m).type_ != 9
                || (*m).id != (*entry).member
            {
                linked_remove(parent, link);
            } else {
                link = ptr::addr_of_mut!((*entry).next);
            }
        }
        for i in 1..DG_SPRITES {
            if (*r).failed {
                break;
            }
            if ((*parent).linked_channels[(i >> 5) as usize] & (1u32 << (i & 31))) == 0 {
                continue;
            }
            let s = ptr::addr_of!((*parent).sprites[i as usize]);
            if !(*s).visible || (*s).value.type_ == 0 {
                continue;
            }
            let m = dg_member(parent, (*s).value.member);
            if m.is_null() || (*m).type_ != 9 {
                continue;
            }
            let mut entry = linked_find(parent, i);
            if entry.is_null() {
                entry = linked_create(parent, i, m);
            }
            if entry.is_null() {
                break;
            }
            let mut quad = [0.0f32; 8];
            let mut u = 0.0f32;
            let mut v = 0.0f32;
            dg_sprite_quad(parent, s, quad.as_mut_ptr());
            let mut inside = dg_quad_uv(
                quad.as_ptr(),
                (*parent).mouse_x as f32 + 0.5,
                (*parent).mouse_y as f32 + 0.5,
                &mut u,
                &mut v,
            ) && dg_hit(parent, (*parent).mouse_x, (*parent).mouse_y) == i;
            if (*s).custom_quad {
                if (*s).flip_h {
                    u = 1.0 - u;
                }
                if (*s).flip_v {
                    v = 1.0 - v;
                }
            }
            inside = inside && dg_linked_uv(&*m, &*s, &mut u, &mut v);
            let x = if inside {
                i32::from((*m).linked_left)
                    + f32::min((i32::from((*m).width) - 1) as f32, u * f32::from((*m).width))
                        as i32
            } else {
                -32768
            };
            let y = if inside {
                i32::from((*m).linked_top)
                    + f32::min(
                        (i32::from((*m).height) - 1) as f32,
                        v * f32::from((*m).height),
                    ) as i32
            } else {
                -32768
            };
            let child = dg_linked_begin(parent, i);
            if child.is_null() {
                break;
            }
            if (*parent).linked_focus == i
                && (*parent).mouse_down
                && !(*child).mouse_down
                && !inside
            {
                (*parent).linked_focus = 0;
            }
            let revision = (*child).visual_revision;
            let previous_volume = (*child).channel_volume;
            let paused = (*s).film_paused || (*child).linked_paused;
            // Stopping the playhead retains sprite interaction. Pin its host-frame
            // serial while stopped, rather than suspending the entire interpreter.
            if paused {
                (*child).linked_frame_serial = (*parent).frame_serial;
            }
            {
                if (*child).ticks < (*parent).ticks {
                    (*child).ticks = (*parent).ticks.wrapping_sub(1);
                    (*child).clock = (*parent).clock.wrapping_sub(1_000_000);
                    dg_tick(
                        child,
                        x,
                        y,
                        (inside || (*child).mouse_down) && (*parent).mouse_down,
                        budget,
                    );
                } else {
                    dg_service(child, budget);
                }
                if (*child).next_movie[0] != 0 && dg_transition_ready(child) {
                    let mut stem = [0 as c_char; 64];
                    copy_stem(&mut stem, (*child).next_movie.as_ptr());
                    let next = if let Some(find_movie) = (*parent).platform.find_movie {
                        find_movie((*parent).context, stem.as_ptr(), 0)
                    } else {
                        ptr::null()
                    };
                    let mut shared = [ptr::null::<dg_movie_t>(); DG_FILES as usize];
                    let mut count: u32 = 0;
                    if next.is_null() || !linked_libraries(parent, next, &mut shared, &mut count) {
                        lv_fail(r, c"linked movie transition target missing".as_ptr());
                    } else {
                        dg_enter(
                            child,
                            next,
                            (*child).next_movie_frame,
                            shared.as_ptr(),
                            count,
                        );
                    }
                }
                dg_update_stage(child);
            }
            if ((*child).linked_flags & 8) != 0 {
                for ch in 0..DG_SOUND_CHANNELS as usize {
                    if (*child).channel_volume[ch] != previous_volume[ch]
                        && (*dg_sound_host(child)).linked_sound_owner[ch] == child
                    {
                        (*parent).channel_volume[ch] = (*child).channel_volume[ch];
                    }
                }
            }
            dg_linked_end(parent);
            if (*child).visual_revision != revision {
                (*parent).visual_revision = (*parent).visual_revision.wrapping_add(1);
            }
        }
        !(*r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_key(
    parent: *mut dg_runtime_t,
    code: c_uint,
    character: c_uint,
    down: bool,
) -> bool {
    unsafe {
        let mut routed = false;
        let mut c = (*parent).linked_children as *mut LinkedChild;
        while !c.is_null() {
            let child = (*c).runtime;
            let held = ((*child).keys_down[(code >> 5) as usize] & (1u32 << (code & 31))) != 0;
            // Release follows the instance that received the press even after focus
            // moves. Physical key state remains visible in each enclosing runtime.
            if (down
                && (*c).channel == (*parent).linked_focus
                && ((*child).linked_flags & 16) != 0)
                || (!down && held)
            {
                dg_key(child, code, character, down);
                routed = true;
            }
            c = (*c).next;
        }
        routed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_get(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if lv_type(owner) != LV_SPRITE {
            return false;
        }
        let n = lv_id(owner) as u32;
        let child = dg_linked_movie(d, n);
        let m = if n < DG_SPRITES {
            dg_member(d, (*d).sprites[n as usize].value.member)
        } else {
            ptr::null()
        };
        if m.is_null() || (*m).type_ != 9 {
            return false;
        }
        let ln = lv_name_id((*d).values, name);
        if ln == LN_FRAME {
            *out = lv_num(f64::from(if !child.is_null() {
                (*child).frame
            } else {
                1
            }));
        } else if ln == LN_PLAYING {
            let playing = !child.is_null()
                && !(*child).linked_paused
                && !(*d).sprites[n as usize].film_paused;
            *out = lv_num(if playing { 1.0 } else { 0.0 });
        } else {
            return false;
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn linked_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if argc == 0 || lv_type(*a) != LV_SPRITE {
            return false;
        }
        let n = lv_id(*a) as u32;
        let m = if n < DG_SPRITES {
            dg_member(d, (*d).sprites[n as usize].value.member)
        } else {
            ptr::null()
        };
        if m.is_null() || (*m).type_ != 9 {
            return false;
        }
        let ln = lv_name_id((*d).values, name);
        let seek = matches!(
            ln,
            LN_GOTOFRAME | LN_SPRITE_GO | LN_GOTOANDPLAY | LN_GOTOANDSTOP
        );
        if !seek && !matches!(ln, LN_PLAY | LN_STOP | LN_REWIND) {
            return false;
        }
        if argc != if seek { 2 } else { 1 } {
            lv_fail((*d).values, c"linked movie control arguments".as_ptr());
            return true;
        }
        if linked_find(d, n).is_null() && linked_create(d, n, m).is_null() {
            return true;
        }
        let child = dg_linked_begin(d, n);
        if child.is_null() {
            return true;
        }
        if seek || ln == LN_REWIND {
            let frame = if ln == LN_REWIND {
                1
            } else {
                dg_frame_number(child, *a.add(1))
            };
            (*(*child).values).depth = 0;
            (*(*child).values).yielded = false;
            if frame != 0 {
                dg_seek(child, frame);
            }
        }
        if ln == LN_STOP || ln == LN_GOTOANDSTOP {
            (*child).linked_paused = true;
        }
        if ln == LN_PLAY || ln == LN_GOTOANDPLAY {
            (*child).linked_paused = false;
        }
        (*d).sprites[n as usize].film_paused = (*child).linked_paused;
        dg_update_stage(child);
        dg_linked_end(d);
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
        *out = lv_num(1.0);
        true
    }
}

// Named MIAW contexts use the same heap/global table as the stage, with a
// separate score, tempo, lifecycle and suspended interpreter stack. Reuse the
// context/root transport used by linked movies without their host-clock or
// script restrictions. The selected corpus authors only window("control").

// The stage owns the secondary window's metadata, even when the active
// interpreter is inside that window. Use the stage's traced root table so
// titles survive collection and context switches without a fixed byte limit.
#[repr(C)]
#[derive(Default)]
pub(super) struct WindowProperties {
    pub title: lv_t,
    pub kind: lv_t,
    pub title_visible: lv_t,
    pub opened: lv_t,
}

pub(super) unsafe fn window_properties(d: *mut dg_runtime_t) -> *mut WindowProperties {
    const START: usize = crate::c_abi::DG_HELD_RESULT_ROOT as usize + 1;
    const _: () = assert!(size_of::<WindowProperties>() == 4 * size_of::<lv_t>());
    const _: () = assert!(START + 4 <= LV_ROOTS as usize - 2);
    unsafe {
        let root = window_root(d);
        let r = (*root).values;
        let saved = (*root).linked_state.cast::<LinkedState>();
        let roots = if (*r).context == root.cast() || saved.is_null() {
            ptr::addr_of_mut!((*r).roots)
        } else {
            ptr::addr_of_mut!((*saved).roots)
        };
        roots.cast::<lv_t>().add(START).cast()
    }
}

unsafe fn window_root(mut d: *mut dg_runtime_t) -> *mut dg_runtime_t {
    unsafe {
        while !(*d).window_parent.is_null() {
            d = (*d).window_parent;
        }
        d
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_target(d: *mut dg_runtime_t) -> *mut dg_runtime_t {
    unsafe {
        while (*d).tell_depth != 0
            && (*d).tell_levels[((*d).tell_depth - 1) as usize] > (*(*d).values).depth
        {
            (*d).tell_depth -= 1;
        }
        if (*d).tell_depth != 0 {
            (*d).tell_targets[((*d).tell_depth - 1) as usize]
        } else {
            d
        }
    }
}

/// Resolve an unqualified script call against the active tell receiver's
/// current movie and shared casts without replacing the caller's execution stack.
pub(super) unsafe fn window_told_handler(
    base: *mut dg_runtime_t,
    name: *const c_char,
) -> Option<(*const lv_movie_t, *const crate::c_abi::lv_handler_t)> {
    unsafe {
        let target = window_target(base);
        if target == base || (*target).linked_state.is_null() {
            return None;
        }
        let state = &*((*target).linked_state.cast::<LinkedState>());
        for movie in core::iter::once(state.current)
            .chain(state.shared[..state.shared_count as usize].iter().copied())
        {
            let handler = crate::c_abi::lv_find((*base).values, movie, name, 0);
            if !handler.is_null() {
                return Some((movie, handler));
            }
        }
        None
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_access_target(
    d: *mut dg_runtime_t,
    mut owner: lv_t,
) -> *mut dg_runtime_t {
    unsafe {
        if (*d).window_parent.is_null() && (*d).window_runtime.is_null() && (*d).tell_depth == 0 {
            return d;
        }
        let target = window_target(d);
        let root = window_root(d);
        if lv_type(owner) == LV_SOUND
            && (!(*d).window_parent.is_null() || !(*root).window_runtime.is_null())
        {
            return root;
        }
        // A character/word range retains the cast member it addresses, including
        // when a shared controller object sends it back to the stage.
        for _depth in 0..8u32 {
            if lv_type(owner) != LV_PROPLIST {
                break;
            }
            let mut next: lv_t = 0;
            let count = lv_count((*d).values, owner);
            for i in 1..=count {
                let key = lv_at((*d).values, owner, i * 2 - 1);
                if (lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL)
                    && cstr_eq_ci(lv_cstr((*d).values, key), b"_textRange")
                {
                    next = lv_at((*d).values, owner, i * 2);
                }
            }
            if lv_type(next) == LV_VOID {
                break;
            }
            owner = next;
        }
        if lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD {
            let file = dg_id_file(lv_id(owner) as u32);
            // A cast member has one mutable value even when addressed through a
            // resident window interface. Prefer the stage for shared cast archives;
            // window-only libraries use the controller's persistent member roots.
            if !(*root).movie.is_null() && d10_stage_uses(root, dg_loaded(root, file)) {
                return root;
            }
            if !(*root).window_runtime.is_null()
                && !dg_loaded((*root).window_runtime, file).is_null()
            {
                return (*root).window_runtime;
            }
        }
        target
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_member_context(
    d: *mut dg_runtime_t,
    member: u32,
) -> *mut dg_runtime_t {
    unsafe {
        if member != 0 {
            window_access_target(d, lv_make(LV_MEMBER, member as i32))
        } else {
            window_root(d)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_native_begin(
    base: *mut dg_runtime_t,
    owner: lv_t,
) -> *mut dg_runtime_t {
    unsafe {
        if (*base).window_native {
            return ptr::null_mut();
        }
        let target = window_access_target(base, owner);
        if target == base || (*target).linked_state.is_null() || !linked_state_new(base) {
            return ptr::null_mut();
        }
        // Only the native service's member roots change. The caller's Lingo frames
        // and continuation remain active, including nested tell stage/end blocks.
        linked_save(base);
        let ts = (*target).linked_state as *const LinkedState;
        ptr::copy_nonoverlapping(
            ptr::addr_of!((*ts).roots) as *const lv_t,
            (*(*base).values).roots.as_mut_ptr(),
            LV_ROOTS as usize,
        );
        (*base).window_native = true;
        target
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_native_end(base: *mut dg_runtime_t, target: *mut dg_runtime_t) {
    unsafe {
        if target.is_null() {
            return;
        }
        let ts = (*target).linked_state as *mut LinkedState;
        let bs = (*base).linked_state as *const LinkedState;
        ptr::copy_nonoverlapping(
            (*(*base).values).roots.as_ptr(),
            ptr::addr_of_mut!((*ts).roots) as *mut lv_t,
            LV_ROOTS as usize,
        );
        ptr::copy_nonoverlapping(
            ptr::addr_of!((*bs).roots) as *const lv_t,
            (*(*base).values).roots.as_mut_ptr(),
            LV_ROOTS as usize,
        );
        (*base).window_native = false;
        let root = window_root(target);
        if target != root
            && (*root).window_visible
            && (*target).visual_revision != (*root).window_revision
        {
            (*root).window_revision = (*target).visual_revision;
            (*root).visual_revision = (*root).visual_revision.wrapping_add(1);
        }
        if (*root).window_forget
            && target == (*root).window_runtime
            && base != target
            && (*(*base).values).context == base as *mut c_void
        {
            window_dispose(root);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_tell(
    d: *mut dg_runtime_t,
    ln: c_uint,
    argc: c_uint,
    a: *const lv_t,
) -> bool {
    unsafe {
        if ln == LN_TELL_END {
            if (*d).tell_depth != 0 {
                (*d).tell_depth -= 1;
            }
            (*d).tell_window = (*d).tell_depth != 0
                && (*d).tell_targets[((*d).tell_depth - 1) as usize] != window_root(d);
            return true;
        }
        if ln != LN_TELL_WINDOW && ln != LN_TELL_STAGE {
            return false;
        }
        if (ln == LN_TELL_WINDOW && argc != 1) || (ln == LN_TELL_STAGE && argc != 0) {
            dg_error(d, c"window tell".as_ptr(), c"argument count".as_ptr());
            return true;
        }
        let root = window_root(d);
        let mut target = root;
        if ln == LN_TELL_WINDOW {
            let arg0 = *a;
            if lv_type(arg0) != LV_WINDOW && !cstr_eq_ci(lv_cstr((*d).values, arg0), b"control") {
                dg_error(d, c"window tell".as_ptr(), c"unsupported window".as_ptr());
                return true;
            }
            target = (*root).window_runtime;
            if target.is_null() {
                dg_error(d, c"window tell".as_ptr(), c"movie not loaded".as_ptr());
                return true;
            }
        }
        if (*d).tell_depth as usize == (*d).tell_targets.len() {
            dg_error(d, c"window tell".as_ptr(), c"nesting capacity".as_ptr());
            return true;
        }
        let idx = (*d).tell_depth as usize;
        (*d).tell_levels[idx] = (*(*d).values).depth;
        (*d).tell_targets[idx] = target;
        (*d).tell_depth += 1;
        (*d).tell_window = target != root;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_window_begin(d: *mut dg_runtime_t) -> *mut dg_runtime_t {
    unsafe {
        if (*(*d).values).context != d as *mut c_void
            || (*d).window_runtime.is_null()
            || (*d).linked_state.is_null()
        {
            return ptr::null_mut();
        }
        linked_save(d);
        linked_restore((*d).window_runtime);
        (*d).window_runtime
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_window_end(d: *mut dg_runtime_t) {
    unsafe {
        let child = (*(*d).values).context as *mut dg_runtime_t;
        if child.is_null() || (*child).window_parent != d {
            dg_error(d, c"window context".as_ptr(), c"restore mismatch".as_ptr());
            return;
        }
        linked_save(child);
        linked_restore(d);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_load(mut d: *mut dg_runtime_t, movie: *const dg_movie_t) -> bool {
    unsafe {
        d = window_root(d);
        let r = (*d).values;
        if movie.is_null() {
            dg_error(d, c"window movie".as_ptr(), c"missing target".as_ptr());
            return false;
        }
        if !(*d).window_runtime.is_null() && (*(*d).window_runtime).movie == movie {
            return true;
        }
        if !(*d).window_runtime.is_null() && (*r).context == (*d).window_runtime as *mut c_void {
            // A window cannot replace the interpreter currently servicing its setter.
            // Queue the same ordinary movie cleanup/transition as an authored go.
            write_c_buf(
                &mut (*(*d).window_runtime).next_movie,
                cstr_bytes((*(*movie).code).name),
            );
            (*(*d).window_runtime).next_movie_frame = 1;
            return true;
        }
        let mut shared = [ptr::null::<dg_movie_t>(); DG_FILES as usize];
        let mut count: u32 = 0;
        if !linked_libraries(d, movie, &mut shared, &mut count) || !linked_state_new(d) {
            return false;
        }
        let mut child = (*d).window_runtime;
        if child.is_null() {
            child = c_calloc(1, size_of::<dg_runtime_t>()) as *mut dg_runtime_t;
            if child.is_null() {
                dg_error(d, c"window movie".as_ptr(), c"allocation failed".as_ptr());
                return false;
            }
            (*child).values = r;
            (*child).platform = (*d).platform;
            (*child).context = (*d).context;
            (*child).profile = (*d).profile;
            (*child).window_parent = d;
            (*child).ticks = (*d).ticks;
            (*child).clock = (*d).clock;
            (*child).sound_level = (*d).sound_level;
            (*child).color_depth = (*d).color_depth;
            (*child).float_precision = (*d).float_precision;
            (*child).idle_handler_period = if dg_p_d7_up(&(*d).profile) { 1 } else { 0 };
            (*d).linked_next_instance += 1;
            (*child).linked_instance = (*d).linked_next_instance;
            (*child).channel_volume = (*d).channel_volume;
            if !linked_state_new(child) {
                c_free(child as *mut u8);
                return false;
            }
            (*d).window_runtime = child;
        }
        // Loading a fileName runs its movie initialization before the next authored
        // statement can call its global interfaces. Save the *active* interpreter,
        // which may itself be the controller making a request through tell stage.
        let active = (*r).context as *mut dg_runtime_t;
        if active.is_null() || !linked_state_new(active) {
            return false;
        }
        linked_save(active);
        linked_restore(child);
        (*r).depth = 0;
        (*r).yielded = false;
        (*r).aborted = false;
        (*child).tell_depth = 0;
        let mut ok = dg_enter(child, movie, 1, shared.as_ptr(), count);
        // Loading/telling a window initializes its global interfaces synchronously.
        // A single normal 288-instruction tick can stop half way through startMovie.
        // Keep the initialization bounded independently of the gameplay clock.
        for round in 0..4096u32 {
            if !ok {
                break;
            }
            ok = dg_service(child, DG_SERVICE_BUDGET);
            if !(*child).start_movie_pending && (*r).depth == 0 {
                break;
            }
            if round == 4095 {
                dg_error(
                    d,
                    c"window initialization".as_ptr(),
                    c"instruction budget exceeded".as_ptr(),
                );
                ok = false;
            }
        }
        linked_save(child);
        linked_restore(active);
        (*d).window_movie = movie;
        if (*d).window_home.is_null() {
            (*d).window_home = movie;
        }
        (*child).window_home = (*d).window_home;
        write_c_buf(
            &mut (*d).window_movie_name,
            cstr_bytes((*(*movie).code).name),
        );
        (*d).window_open = true;
        (*d).window_forget = false;
        (*d).window_revision = (*child).visual_revision;
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
        // Sharing immutable code does not broadcast the window's lifecycle into
        // the stage; d10_window_only keeps those event lists separate.
        if active == d {
            d10_window_share(d);
        }
        if let Some(trace) = (*d).platform.trace {
            trace((*d).context, c"WINDOW_MOVIE_ATTACHED".as_ptr());
        }
        ok && !(*r).failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_dispose(d: *mut dg_runtime_t) {
    unsafe {
        let child = (*d).window_runtime;
        if child.is_null() {
            return;
        }
        let active = (*(*d).values).context as *mut dg_runtime_t;
        if !active.is_null() && active != child && linked_state_new(active) {
            linked_save(active);
            linked_restore(child);
            (*(*child).values).depth = 0;
            for i in 1..DG_SPRITES {
                if (*(*child).values).failed {
                    break;
                }
                if (*child).sprites[i as usize].value.type_ != 0
                    && dg_sprite_event(child, c"endsprite".as_ptr(), i, 0)
                {
                    lv_run((*child).values, DG_SERVICE_BUDGET);
                }
                (*(*child).values).depth = 0;
            }
            if dg_event(child, c"stopmovie".as_ptr(), 0) {
                lv_run((*child).values, DG_SERVICE_BUDGET);
            }
            (*(*child).values).depth = 0;
            dg_stop_sounds(child);
            linked_save(child);
            linked_restore(active);
        }
        (*d).window_runtime = ptr::null_mut();
        window_set_modal(d, false);
        dg_linked_dispose(child);
        dg_films_dispose(child);
        dg_images_dispose(child);
        c_free(child as *mut u8);
        (*d).window_movie = ptr::null();
        // Immutable controller code may still be referenced by shared objects.
        // Retaining its home descriptor also keeps its movie events out of stage
        // broadcasts after forget; the independent score/roots have been released.
        (*d).window_movie_name[0] = 0;
        (*d).window_movie_queue[0] = 0;
        *window_properties(d) = WindowProperties::default();
        (*d).window_open = false;
        (*d).window_visible = false;
        (*d).window_focus = false;
        (*d).window_pointer = false;
        (*d).window_forget = false;
        (*d).tell_depth = 0;
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
    }
}

pub(super) unsafe fn window_is_modal(d: *const dg_runtime_t) -> bool {
    unsafe {
        !(*d).linked_state.is_null() && (*((*d).linked_state.cast::<LinkedState>())).window_modal
    }
}

pub(super) unsafe fn window_set_modal(d: *mut dg_runtime_t, modal: bool) {
    unsafe {
        if linked_state_new(d) {
            (*((*d).linked_state.cast::<LinkedState>())).window_modal = modal;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_pointer(
    d: *mut dg_runtime_t,
    x: *mut c_int,
    y: *mut c_int,
    down: *mut bool,
) {
    unsafe {
        if (*d).window_runtime.is_null() {
            return;
        }
        let inside = (*d).window_visible
            && *x >= (*d).window_rect[0]
            && *x < (*d).window_rect[2]
            && *y >= (*d).window_rect[1]
            && *y < (*d).window_rect[3];
        let modal = (*d).window_visible && window_is_modal(d);
        let pressed = *down && !(*d).window_pointer_down;
        if pressed {
            (*d).window_focus = inside || modal;
            (*d).window_pointer = inside;
        }
        (*d).window_pointer_x = if inside || (*d).window_pointer {
            *x - (*d).window_rect[0]
        } else {
            -32768
        };
        (*d).window_pointer_y = if inside || (*d).window_pointer {
            *y - (*d).window_rect[1]
        } else {
            -32768
        };
        (*d).window_pointer_down = *down;
        if modal || (*d).window_pointer || (inside && !(*d).mouse_down) {
            *x = -32768;
            *y = -32768;
            *down = false;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_key(
    d: *mut dg_runtime_t,
    code: c_uint,
    character: c_uint,
    down: bool,
) -> bool {
    unsafe {
        let child = (*d).window_runtime;
        if child.is_null() {
            return false;
        }
        let held = ((*child).keys_down[(code >> 5) as usize] & (1u32 << (code & 31))) != 0;
        if (!down && held)
            || (down && (*d).window_visible && ((*d).window_focus || window_is_modal(d)))
        {
            dg_key(child, code, character, down);
            return true;
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn window_update(d: *mut dg_runtime_t, budget: c_uint) -> bool {
    unsafe {
        if !(*d).window_parent.is_null() || (*d).window_runtime.is_null() {
            return !(*(*d).values).failed;
        }
        if (*d).window_forget {
            window_dispose(d);
            return !(*(*d).values).failed;
        }
        let child = dg_window_begin(d);
        if child.is_null() {
            return !(*(*d).values).failed;
        }
        let mut changed_movie = false;
        // Hidden windows still own an independent 60Hz clock and authored tempo.
        if (*child).ticks < (*d).ticks {
            (*child).ticks = (*d).ticks.wrapping_sub(1);
            (*child).clock = (*d).clock.wrapping_sub(1_000_000);
            dg_tick(
                child,
                (*d).window_pointer_x,
                (*d).window_pointer_y,
                (*d).window_pointer_down && (*d).window_pointer,
                budget,
            );
        } else {
            dg_service(child, budget);
        }
        if dg_transition_ready(child) {
            let mut stem = [0 as c_char; 64];
            copy_stem(&mut stem, (*child).next_movie.as_ptr());
            let movie = if let Some(find_movie) = (*d).platform.find_movie {
                find_movie((*d).context, stem.as_ptr(), 0)
            } else {
                ptr::null()
            };
            let mut shared = [ptr::null::<dg_movie_t>(); DG_FILES as usize];
            let mut count: u32 = 0;
            if movie.is_null() || !linked_libraries(d, movie, &mut shared, &mut count) {
                dg_error(d, c"window transition".as_ptr(), stem.as_ptr());
            } else {
                dg_enter(
                    child,
                    movie,
                    (*child).next_movie_frame,
                    shared.as_ptr(),
                    count,
                );
                (*d).window_movie = movie;
                changed_movie = true;
                write_c_buf(
                    &mut (*d).window_movie_name,
                    cstr_bytes((*(*movie).code).name),
                );
            }
        }
        dg_update_stage(child);
        dg_window_end(d);
        if changed_movie {
            d10_window_share(d);
        }
        if !(*d).window_pointer_down {
            (*d).window_pointer = false;
        }
        if (*child).visual_revision != (*d).window_revision {
            (*d).window_revision = (*child).visual_revision;
            if (*d).window_visible {
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            }
        }
        !(*(*d).values).failed
    }
}
