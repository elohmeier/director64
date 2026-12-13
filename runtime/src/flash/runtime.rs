//! Independent Flash display-list instances, timeline execution, AVM1 host
//! callbacks, drawing API, event/stream audio, hit-testing, and Director
//! playback-rate controls.
//!
//! Replaces `runtime/flash/flash_runtime.c`. Format facts follow Adobe SWF19;
//! this implementation does not reuse another player's implementation code.

use core::ffi::{c_char, c_int, c_uint, c_void};
use core::mem::{size_of, zeroed};
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::c_abi::{
    DG_AVM1_BUSY, DG_AVM1_ERROR, DG_FIELDS, DG_SPRITES, LN_FIXEDRATE, LN_FRAMERATE,
    LN_PAUSEDATSTART, LN_PLAYBACKMODE, LV_MEMBER, LV_PROPLIST, LV_SPRITE, LV_STRING, LV_SYMBOL,
    LV_VOID, dg_avm1_boolean, dg_avm1_callable, dg_avm1_create, dg_avm1_dispose, dg_avm1_get,
    dg_avm1_globals, dg_avm1_host_t, dg_avm1_invoke, dg_avm1_library_bind, dg_avm1_library_class,
    dg_avm1_library_create, dg_avm1_library_dispose, dg_avm1_library_event, dg_avm1_library_host,
    dg_avm1_library_key, dg_avm1_library_pointer, dg_avm1_library_prototype,
    dg_avm1_library_service, dg_avm1_library_t, dg_avm1_number, dg_avm1_object, dg_avm1_own_get,
    dg_avm1_own_set, dg_avm1_owns, dg_avm1_run, dg_avm1_set, dg_avm1_start, dg_avm1_string,
    dg_avm1_t, dg_avm1_truth, dg_error, dg_film_frame_t, dg_film_layer_t, dg_film_pose,
    dg_flash_action_t, dg_flash_audio_t, dg_flash_button_t, dg_flash_clip_t, dg_flash_field_t,
    dg_flash_instance_t, dg_flash_layer_view_t, dg_flash_lingo_url, dg_flash_path_t,
    dg_flash_point_t, dg_flash_sound_t, dg_flash_state, dg_flash_view_t,
    dg_hit, dg_member, dg_member_looping, dg_member_t, dg_quad_uv, dg_runtime_t, dg_sprite,
    dg_sprite_changed, dg_sprite_quad, dg_sprite_t, dg_text_style_t, lv_at, lv_count, lv_cstr,
    lv_fail, lv_has_reference, lv_num, lv_number, lv_root_span_t, lv_runtime_t, lv_symbol, lv_t,
    lv_text, lv_truth,
};
use crate::c_alloc::{c_calloc, c_free, c_malloc, c_realloc};
use crate::c_helpers::{cstr_bytes, cstr_eq_ci, lv_id, lv_name_id, lv_type};

const FLASH_INSTANCE_LIMIT: u32 = 2048;
const FLASH_QUEUE_LIMIT: usize = 1024;
const FLASH_ACTION_LIMIT: u32 = 4096;
const FLASH_VOICE_LIMIT: usize = 64;
const PI_F32: f32 = 3.14159265358979323846f32;

const ROOT_OBJECT: usize = 0;
const ROOT_CONSTRUCTOR: usize = 1;

#[repr(C)]
#[derive(Copy, Clone)]
struct FlashActionJob {
    instance: *mut FlashInstance,
    code: *const u8,
    length: c_uint,
    constructor: bool,
}

#[repr(C)]
#[derive(Copy, Clone)]
struct FlashVoice {
    value: dg_flash_audio_t,
    tick: u32,
}

static FLASH_VOICE_SERIAL: AtomicU32 = AtomicU32::new(0);

#[repr(C)]
struct FlashInstance {
    next: *mut FlashInstance,
    parent: *mut FlashInstance,
    movie: *mut FlashMovie,
    placement: *const dg_film_layer_t,
    clip: *const dg_flash_clip_t,
    button: *const dg_flash_button_t,
    field: *const dg_flash_field_t,
    root: lv_root_span_t,
    roots: [lv_t; 2], // [0] = object, [1] = constructor (pinned via `root`)
    id: u32,
    generation: u32,
    visit: u32,
    depth: c_uint,
    frame: c_uint,
    overridden: c_uint,
    matrix: [f32; 6],
    bounds: [f32; 4],
    alpha: f32,
    scale_sign: [f32; 2],
    cxform: [i16; 8],
    paths: *mut dg_flash_path_t,
    points: *mut dg_flash_point_t,
    path_count: c_uint,
    point_count: c_uint,
    path_capacity: c_uint,
    point_capacity: c_uint,
    pen: dg_flash_path_t,
    pen_x: f32,
    pen_y: f32,
    path_open: bool,
    owned_field: *mut dg_flash_field_t,
    owned_style: *mut dg_text_style_t,
    name: *mut c_char,
    alive: bool,
    playing: bool,
    visible: bool,
    dynamic: bool,
    color_override: bool,
}

#[repr(C)]
struct FlashMovie {
    next: *mut FlashMovie,
    director: *mut dg_runtime_t,
    member: *const dg_member_t,
    sprite: c_uint,
    count: c_uint,
    retired: c_uint,
    visit: c_uint,
    queue_first: c_uint,
    queue_count: c_uint,
    last_tick: c_uint,
    pending_frame: c_uint,
    vm: *mut dg_avm1_t,
    library: *mut dg_avm1_library_t,
    instances: *mut FlashInstance,
    root: *mut FlashInstance,
    drag: *mut FlashInstance,
    hover: *mut FlashInstance,
    pressed: *mut FlashInstance,
    initialized: *mut bool,
    queue: [FlashActionJob; FLASH_QUEUE_LIMIT],
    voices: [FlashVoice; FLASH_VOICE_LIMIT],
    drag_dx: f32,
    drag_dy: f32,
    drag_bounds: [f32; 4],
    mouse_x: f32,
    mouse_y: f32,
    busy: bool,
    drag_bounded: bool,
    mouse_down: bool,
    pending_enter: bool,
}

#[repr(C)]
struct FlashState {
    movies: *mut FlashMovie,
    serial: u32,
}

#[inline]
fn as_inst(p: *const dg_flash_instance_t) -> *const FlashInstance {
    p as *const FlashInstance
}

#[inline]
fn as_inst_mut(p: *mut dg_flash_instance_t) -> *mut FlashInstance {
    p as *mut FlashInstance
}

#[inline]
fn to_abi_inst(p: *mut FlashInstance) -> *mut dg_flash_instance_t {
    p as *mut dg_flash_instance_t
}

#[inline]
fn as_state_mut(p: *mut dg_flash_state) -> *mut FlashState {
    p as *mut FlashState
}

#[inline]
unsafe fn dg_is_flash_audio(m: *const dg_member_t) -> bool {
    unsafe {
        !m.is_null()
            && (*m).source_xtra == 1
            && !(*m).flash_audio_positions.is_null()
            && !(*m).video_audio.is_null()
            && *(*m).video_audio != 0
            && (*m).rate != 0
    }
}

#[inline]
unsafe fn dg_media_duration(m: *const dg_member_t) -> f64 {
    unsafe {
        if dg_is_flash_audio(m) {
            f64::from((*m).samples) * 600.0 / f64::from((*m).rate)
        } else {
            f64::from((*m).samples)
        }
    }
}

unsafe extern "C" fn flash_host_trace(context: *mut c_void, text: *const c_char) {
    unsafe {
        let movie = context as *mut FlashMovie;
        let director = (*movie).director;
        if let Some(trace_fn) = (*director).platform.trace {
            trace_fn((*director).context, text);
        }
    }
}

unsafe fn flash_root_unlink(r: *mut lv_runtime_t, span: *mut lv_root_span_t) {
    unsafe {
        let mut at: *mut *mut lv_root_span_t = &raw mut (*r).external_roots;
        while !(*at).is_null() && *at != span {
            at = &raw mut (**at).next;
        }
        if !(*at).is_null() {
            *at = (*span).next;
        }
    }
}

unsafe fn flash_clip(m: *const dg_member_t, id: c_uint) -> *const dg_flash_clip_t {
    unsafe {
        for i in 0..usize::from((*m).flash_clip_count) {
            let clip = (*m).flash_clips.add(i);
            if u32::from((*clip).id) == id {
                return clip;
            }
        }
        ptr::null()
    }
}

unsafe fn flash_button(m: *const dg_member_t, id: c_uint) -> *const dg_flash_button_t {
    unsafe {
        for i in 0..usize::from((*m).flash_button_count) {
            let button = (*m).flash_buttons.add(i);
            if u32::from((*button).id) == id {
                return button;
            }
        }
        ptr::null()
    }
}

unsafe fn flash_field(m: *const dg_member_t, id: c_uint) -> *const dg_flash_field_t {
    unsafe {
        for i in 0..usize::from((*m).flash_field_count) {
            let field = (*m).flash_fields.add(i);
            if u32::from((*field).id) == id {
                return field;
            }
        }
        ptr::null()
    }
}

unsafe fn flash_frame(i: *const FlashInstance) -> *const dg_film_frame_t {
    unsafe {
        if !(*i).button.is_null() {
            let idx = if (*i).frame < 3 {
                (*i).frame as usize
            } else {
                0
            };
            return &raw const (*(*i).button).states[idx];
        }
        if (*i).clip.is_null() || (*(*i).clip).frame_count == 0 {
            return ptr::null();
        }
        let frames = if !(*(*i).clip).frames.is_null() {
            (*(*i).clip).frames
        } else {
            (*(*(*i).movie).member).film_frames
        };
        if frames.is_null() {
            ptr::null()
        } else {
            frames.add(((*i).frame % u32::from((*(*i).clip).frame_count)) as usize)
        }
    }
}

unsafe fn flash_changed(i: *mut FlashInstance) {
    unsafe {
        let mut d = (*(*i).movie).director;
        dg_sprite_changed(d, (*(*i).movie).sprite);
        // Child playheads and AVM properties do not alter the Director sprite's
        // record. Its staged comparison therefore cannot invalidate these pixels.
        while !d.is_null() {
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            (*d).mouse_hit_valid = false;
            d = (*d).linked_parent;
        }
    }
}

unsafe fn flash_queue(i: *mut FlashInstance, action: *const dg_flash_action_t) {
    unsafe {
        let m = (*i).movie;
        if (*action).length == 0 {
            return;
        }
        if (*action).code.is_null() || (*m).queue_count as usize == FLASH_QUEUE_LIMIT {
            lv_fail(
                (*(*m).director).values,
                c"Flash action queue capacity or missing bytecode".as_ptr(),
            );
            return;
        }
        let at = ((*m).queue_first as usize + (*m).queue_count as usize) % FLASH_QUEUE_LIMIT;
        (*m).queue_count += 1;
        (*m).queue[at] = FlashActionJob {
            instance: i,
            code: (*action).code,
            length: (*action).length,
            constructor: false,
        };
    }
}

unsafe fn flash_actions(i: *mut FlashInstance, frame: c_uint, event: u32) {
    unsafe {
        if !(*i).clip.is_null() {
            for n in 0..usize::from((*(*i).clip).action_count) {
                let a = (*(*i).clip).actions.add(n);
                let matched = if event != 0 {
                    ((*a).event & event) != 0
                } else {
                    (*a).event == 0 && u32::from((*a).frame) == frame
                };
                if matched {
                    flash_queue(i, a);
                }
            }
        }
        if event != 0 && !(*i).placement.is_null() {
            for n in 0..usize::from((*(*i).placement).action_count) {
                let a = (*(*i).placement).actions.add(n);
                if ((*a).event & event) != 0 {
                    flash_queue(i, a);
                }
            }
        }
    }
}

unsafe fn flash_run(m: *mut FlashMovie, mut budget: c_uint) -> bool {
    unsafe {
        let mut actions: u32 = 0;
        while !(*(*(*m).director).values).failed {
            if (*m).busy {
                if budget == 0 {
                    return true;
                }
                let slice = budget.min(256);
                budget -= slice;
                let status = dg_avm1_run((*m).vm, slice);
                if status == DG_AVM1_BUSY {
                    continue;
                }
                (*m).busy = false;
                if status == DG_AVM1_ERROR {
                    return false;
                }
            }
            if (*m).queue_count == 0 {
                return true;
            }
            if budget == 0 {
                return true;
            }
            actions += 1;
            if actions > FLASH_ACTION_LIMIT {
                lv_fail(
                    (*(*m).director).values,
                    c"Flash frame action cycle exceeded budget".as_ptr(),
                );
                return false;
            }
            let job = (*m).queue[(*m).queue_first as usize];
            (*m).queue_first = (((*m).queue_first as usize + 1) % FLASH_QUEUE_LIMIT) as c_uint;
            (*m).queue_count -= 1;
            if job.constructor {
                let mut result: lv_t = 0;
                if !dg_avm1_invoke(
                    (*m).vm,
                    (*job.instance).roots[ROOT_CONSTRUCTOR],
                    (*job.instance).roots[ROOT_OBJECT],
                    0,
                    ptr::null(),
                    budget,
                    &raw mut result,
                ) {
                    return false;
                }
                budget = 0;
                continue;
            }
            // Unload actions keep their receiver alive after display-list removal.
            if !dg_avm1_start(
                (*m).vm,
                (*job.instance).roots[ROOT_OBJECT],
                job.code,
                job.length,
            ) {
                return false;
            }
            (*m).busy = true;
        }
        false
    }
}

unsafe fn flash_find(m: *mut FlashMovie, object: lv_t) -> *mut FlashInstance {
    unsafe {
        let mut i = (*m).instances;
        while !i.is_null() {
            if (*i).roots[ROOT_OBJECT] == object {
                return i;
            }
            i = (*i).next;
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_object_instance(
    d: *mut dg_runtime_t,
    object: lv_t,
) -> *mut dg_flash_instance_t {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut m = (*state).movies;
            while !m.is_null() {
                let i = flash_find(m, object);
                if !i.is_null() {
                    return to_abi_inst(i);
                }
                m = (*m).next;
            }
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_vm_for_object(
    d: *mut dg_runtime_t,
    object: lv_t,
) -> *mut dg_avm1_t {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut m = (*state).movies;
            while !m.is_null() {
                if dg_avm1_owns((*m).vm, object) {
                    return (*m).vm;
                }
                m = (*m).next;
            }
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_root(
    d: *mut dg_runtime_t,
    sprite: c_uint,
) -> *mut dg_flash_instance_t {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut m = (*state).movies;
            while !m.is_null() {
                if (*m).sprite == sprite {
                    return to_abi_inst((*m).root);
                }
                m = (*m).next;
            }
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_child(
    parent: *mut dg_flash_instance_t,
    depth: c_uint,
) -> *mut dg_flash_instance_t {
    unsafe {
        let parent = as_inst_mut(parent);
        if parent.is_null() {
            return ptr::null_mut();
        }
        let mut i = (*(*parent).movie).instances;
        while !i.is_null() {
            if (*i).alive && (*i).parent == parent && (*i).depth == depth {
                return to_abi_inst(i);
            }
            i = (*i).next;
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_parent(i: *mut dg_flash_instance_t) -> *mut dg_flash_instance_t {
    unsafe {
        let i = as_inst_mut(i);
        if i.is_null() {
            ptr::null_mut()
        } else {
            to_abi_inst((*i).parent)
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_vm(i: *mut dg_flash_instance_t) -> *mut dg_avm1_t {
    unsafe {
        let i = as_inst_mut(i);
        if i.is_null() {
            ptr::null_mut()
        } else {
            (*(*i).movie).vm
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_object(i: *mut dg_flash_instance_t) -> lv_t {
    unsafe {
        let i = as_inst_mut(i);
        if i.is_null() {
            0
        } else {
            (*i).roots[ROOT_OBJECT]
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_placement(
    i: *const dg_flash_instance_t,
) -> *const dg_film_layer_t {
    unsafe {
        let i = as_inst(i);
        if i.is_null() {
            ptr::null()
        } else {
            (*i).placement
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_view(
    i: *const dg_flash_instance_t,
    out: *mut dg_flash_view_t,
) -> bool {
    unsafe {
        let i = as_inst(i);
        if i.is_null() || !(*i).alive {
            return false;
        }
        *out = dg_flash_view_t {
            member: (*(*i).movie).member,
            frame: flash_frame(i),
            field: (*i).field,
            object: (*i).roots[ROOT_OBJECT],
            sprite: (*(*i).movie).sprite,
            frame_number: (*i).frame + 1,
            frame_count: if !(*i).clip.is_null() {
                c_uint::from((*(*i).clip).frame_count)
            } else {
                1
            },
            id: (*i).id,
            matrix: (*i).matrix,
            bounds: (*i).bounds,
            alpha: (*i).alpha,
            has_cxform: (*i).color_override,
            cxform: if (*i).color_override {
                (*i).cxform
            } else {
                [0; 8]
            },
            visible: (*i).visible,
            playing: (*i).playing,
        };
        true
    }
}

unsafe fn flash_matrix(i: *mut FlashInstance, p: *const dg_film_layer_t) {
    unsafe {
        let mut authored: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        if !p.is_null() && (*p).affine {
            for n in 0..6 {
                authored[n] = (*p).matrix[n] as f32 / 65536.0;
            }
        } else if !p.is_null() {
            authored[4] = (*p).origin_x as f32 / 65536.0;
            authored[5] = (*p).origin_y as f32 / 65536.0;
        }
        if ((*i).overridden & 1) == 0 {
            (*i).matrix[4] = authored[4];
        }
        if ((*i).overridden & 2) == 0 {
            (*i).matrix[5] = authored[5];
        }
        if ((*i).overridden & 4) == 0 {
            ptr::copy_nonoverlapping(authored.as_ptr(), (*i).matrix.as_mut_ptr(), 4);
            (*i).scale_sign = [1.0, 1.0];
        }
    }
}

unsafe fn flash_new(
    m: *mut FlashMovie,
    parent: *mut FlashInstance,
    p: *const dg_film_layer_t,
    clip_id: c_uint,
    name: *const c_char,
    depth: c_uint,
    dynamic: bool,
) -> *mut FlashInstance {
    unsafe {
        if (*m).count >= FLASH_INSTANCE_LIMIT {
            lv_fail((*(*m).director).values, c"Flash instance capacity".as_ptr());
            return ptr::null_mut();
        }
        let i = c_calloc(1, size_of::<FlashInstance>()) as *mut FlashInstance;
        if i.is_null() {
            lv_fail(
                (*(*m).director).values,
                c"Flash instance allocation".as_ptr(),
            );
            return ptr::null_mut();
        }
        (*i).movie = m;
        (*i).parent = parent;
        (*i).placement = p;
        (*i).depth = depth;
        (*i).dynamic = dynamic;
        (*i).alive = true;
        (*i).playing = true;
        (*i).visible = true;
        (*i).alpha = 100.0;
        (*i).generation = if !p.is_null() {
            (*p).placement_generation
        } else {
            0
        };
        let state = as_state_mut((*(*m).director).flash_state);
        (*state).serial = (*state).serial.wrapping_add(1);
        (*i).id = (*state).serial;
        (*i).clip = if parent.is_null() || clip_id != 0 {
            flash_clip((*m).member, clip_id)
        } else {
            ptr::null()
        };
        (*i).button = if !p.is_null() && (*p).button_id != 0 {
            flash_button((*m).member, c_uint::from((*p).button_id))
        } else {
            ptr::null()
        };
        (*i).field = if !p.is_null() && (*p).field_id != 0 {
            flash_field((*m).member, c_uint::from((*p).field_id))
        } else {
            ptr::null()
        };
        if (clip_id != 0 && (*i).clip.is_null())
            || (!p.is_null() && (*p).button_id != 0 && (*i).button.is_null())
            || (!p.is_null() && (*p).field_id != 0 && (*i).field.is_null())
        {
            c_free(i as *mut u8);
            lv_fail(
                (*(*m).director).values,
                c"Flash character definition missing".as_ptr(),
            );
            return ptr::null_mut();
        }
        let bounds: *const [i32; 4] = if !(*i).clip.is_null() {
            &raw const (*(*i).clip).local_bounds
        } else if !(*i).button.is_null() {
            &raw const (*(*i).button).local_bounds
        } else if !(*i).field.is_null() {
            &raw const (*(*i).field).local_bounds
        } else {
            ptr::null()
        };
        if !bounds.is_null() {
            for n in 0..4 {
                (*i).bounds[n] = (*bounds)[n] as f32 / 65536.0;
            }
        } else if !p.is_null() {
            (*i).bounds[0] = f32::from((*p).value.x);
            (*i).bounds[1] = f32::from((*p).value.y);
            (*i).bounds[2] = f32::from((*p).value.width);
            (*i).bounds[3] = f32::from((*p).value.height);
        }
        let name_bytes = if name.is_null() {
            b"" as &[u8]
        } else {
            cstr_bytes(name)
        };
        let len = name_bytes.len();
        (*i).name = c_malloc(len + 1) as *mut c_char;
        if (*i).name.is_null() {
            c_free(i as *mut u8);
            lv_fail(
                (*(*m).director).values,
                c"Flash instance name allocation".as_ptr(),
            );
            return ptr::null_mut();
        }
        ptr::copy_nonoverlapping(name_bytes.as_ptr(), (*i).name as *mut u8, len);
        *(*i).name.add(len) = 0;
        flash_matrix(i, p);
        let mut prototype = dg_avm1_library_prototype(
            (*m).library,
            if !(*i).field.is_null() {
                c"TextField".as_ptr()
            } else {
                c"MovieClip".as_ptr()
            },
        );
        if !(*i).clip.is_null() && !parent.is_null() {
            for n in 0..usize::from((*(*m).member).flash_export_count) {
                let exp = (*(*m).member).flash_exports.add(n);
                if (*exp).id == (*(*i).clip).id {
                    let constructor = dg_avm1_library_class((*m).library, (*exp).name);
                    if dg_avm1_callable((*m).vm, constructor) {
                        (*i).roots[ROOT_CONSTRUCTOR] = constructor;
                        let candidate = dg_avm1_get((*m).vm, constructor, c"prototype".as_ptr());
                        if lv_type(candidate) == LV_PROPLIST {
                            prototype = candidate;
                        }
                    }
                }
            }
        }
        (*i).roots[ROOT_OBJECT] = dg_avm1_object((*m).vm, prototype);
        (*i).root = lv_root_span_t {
            next: (*(*(*m).director).values).external_roots,
            values: (*i).roots.as_ptr(),
            count: 2,
        };
        (*(*(*m).director).values).external_roots = &raw mut (*i).root;
        (*i).next = (*m).instances;
        (*m).instances = i;
        (*m).count += 1;
        if !(*i).field.is_null() {
            let field_text = if !(*(*i).field).text.is_null() {
                (*(*i).field).text
            } else {
                c"".as_ptr()
            };
            dg_avm1_own_set(
                (*m).vm,
                (*i).roots[ROOT_OBJECT],
                c"text".as_ptr(),
                lv_text((*(*m).director).values, field_text, false),
            );
        }
        if parent.is_null() {
            (*m).root = i;
            return i;
        }
        flash_actions(i, 0, 0x0200); // CLIPEVENTFLAGS byte 1 bit 1: initialize
        flash_sync_children(i);
        flash_actions(i, 0, 0x40000); // construct
        if (*i).roots[ROOT_CONSTRUCTOR] != 0 {
            if (*m).queue_count as usize == FLASH_QUEUE_LIMIT {
                lv_fail(
                    (*(*m).director).values,
                    c"Flash constructor queue capacity".as_ptr(),
                );
            } else {
                let at =
                    ((*m).queue_first as usize + (*m).queue_count as usize) % FLASH_QUEUE_LIMIT;
                (*m).queue_count += 1;
                (*m).queue[at] = FlashActionJob {
                    instance: i,
                    code: ptr::null(),
                    length: 0,
                    constructor: true,
                };
            }
        }
        flash_sound_events(i, 1);
        flash_actions(i, 1, 0);
        flash_actions(i, 0, 1); // frame1, then load
        i
    }
}

unsafe fn flash_remove(i: *mut FlashInstance) {
    unsafe {
        if i.is_null() || !(*i).alive {
            return;
        }
        let mut c = (*(*i).movie).instances;
        while !c.is_null() {
            if (*c).alive && (*c).parent == i {
                flash_remove(c);
            }
            c = (*c).next;
        }
        flash_actions(i, 0, 4);
        (*i).alive = false;
        (*(*i).movie).retired += 1;
        if (*(*i).movie).drag == i {
            (*(*i).movie).drag = ptr::null_mut();
        }
        if (*(*i).movie).hover == i {
            (*(*i).movie).hover = ptr::null_mut();
        }
        if (*(*i).movie).pressed == i {
            (*(*i).movie).pressed = ptr::null_mut();
        }
        flash_changed(i);
    }
}

unsafe fn flash_sync_children(parent: *mut FlashInstance) {
    unsafe {
        let frame = flash_frame(parent);
        (*(*parent).movie).visit = (*(*parent).movie).visit.wrapping_add(1);
        let serial = (*(*parent).movie).visit;
        if !frame.is_null() {
            for n in 0..usize::from((*frame).count) {
                let p = (*frame).layers.add(n);
                if (*p).clip_id == 0
                    && (*p).button_id == 0
                    && (*p).field_id == 0
                    && ((*p).name.is_null() || *(*p).name == 0)
                {
                    continue;
                }
                let mut i = as_inst_mut(dg_flash_child(to_abi_inst(parent), c_uint::from((*p).channel)));
                let same = !i.is_null()
                    && !(*i).dynamic
                    && (*i).generation == (*p).placement_generation
                    && (((*p).clip_id == 0 && (*i).clip.is_null())
                        || (!(*i).clip.is_null() && (*(*i).clip).id == (*p).clip_id))
                    && (((*p).button_id == 0 && (*i).button.is_null())
                        || (!(*i).button.is_null() && (*(*i).button).id == (*p).button_id))
                    && (((*p).field_id == 0 && (*i).field.is_null())
                        || (!(*i).field.is_null() && (*(*i).field).id == (*p).field_id));
                if !i.is_null() && (*i).dynamic {
                    (*i).visit = serial;
                    continue;
                }
                if !i.is_null() && !same {
                    flash_remove(i);
                    i = ptr::null_mut();
                }
                if i.is_null() {
                    i = flash_new(
                        (*parent).movie,
                        parent,
                        p,
                        c_uint::from((*p).clip_id),
                        (*p).name,
                        c_uint::from((*p).channel),
                        false,
                    );
                }
                if !i.is_null() {
                    (*i).placement = p;
                    (*i).visit = serial;
                    flash_matrix(i, p);
                }
            }
        }
        let mut i = (*(*parent).movie).instances;
        while !i.is_null() {
            if (*i).alive && (*i).parent == parent && !(*i).dynamic && (*i).visit != serial {
                flash_remove(i);
            }
            i = (*i).next;
        }
    }
}

unsafe fn flash_enter(i: *mut FlashInstance, mut frame: c_uint, actions: bool) {
    unsafe {
        if (*i).clip.is_null() || (*(*i).clip).frame_count == 0 {
            return;
        }
        frame %= c_uint::from((*(*i).clip).frame_count);
        if (*i).parent.is_null() {
            let m = (*i).movie;
            let mut queued = false;
            let init_count = usize::from((*(*m).member).flash_initializer_count);
            for n in 0..init_count {
                let init = (*(*m).member).flash_initializers.add(n);
                if !*(*m).initialized.add(n) && c_uint::from((*init).action.frame) <= frame + 1 {
                    for k in 0..init_count {
                        if (*(*(*m).member).flash_initializers.add(k)).clip_id == (*init).clip_id {
                            *(*m).initialized.add(k) = true;
                        }
                    }
                    flash_queue(i, &raw const (*init).action);
                    queued = true;
                }
            }
            if queued {
                (*m).pending_enter = true;
                (*m).pending_frame = frame;
                if (*m).busy || !flash_run(m, 100_000) || (*m).busy || (*m).queue_count != 0 {
                    return;
                }
                (*m).pending_enter = false;
            }
        }
        let changed = (*i).frame != frame;
        (*i).frame = frame;
        flash_sync_children(i);
        if changed {
            flash_changed(i);
        }
        if (*i).parent.is_null() {
            let m = (*i).movie;
            (*(*m).director).sprites[(*m).sprite as usize].film_frame = frame;
        }
        if actions {
            flash_sound_events(i, frame + 1);
            flash_actions(i, frame + 1, 0);
        }
    }
}

unsafe fn flash_frame_number(i: *mut FlashInstance, value: lv_t) -> c_uint {
    unsafe {
        if lv_type(value) == LV_STRING && !(*i).clip.is_null() {
            let label = cstr_bytes(lv_cstr((*(*(*i).movie).director).values, value));
            for n in 0..usize::from((*(*i).clip).label_count) {
                let entry = (*(*i).clip).labels.add(n);
                if label == cstr_bytes((*entry).name) {
                    return if (*entry).frame != 0 {
                        c_uint::from((*entry).frame - 1)
                    } else {
                        0
                    };
                }
            }
        }
        let number = dg_avm1_number((*(*i).movie).vm, value);
        let max: c_uint = if !(*i).clip.is_null() {
            c_uint::from((*(*i).clip).frame_count)
        } else {
            1
        };
        if !number.is_finite() || number < 1.0 {
            return 0;
        }
        if number > f64::from(max) {
            max.wrapping_sub(1)
        } else {
            (number as c_uint).wrapping_sub(1)
        }
    }
}

unsafe fn flash_seek_instance(i: *mut FlashInstance, frame: c_uint, play: bool) {
    unsafe {
        (*i).playing = play;
        if (*i).parent.is_null() {
            let m = (*i).movie;
            (*(*m).director).sprites[(*m).sprite as usize].film_paused = !play;
        }
        flash_enter(i, frame, true);
        flash_changed(i);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_seek(
    d: *mut dg_runtime_t,
    sprite: c_uint,
    frame: c_uint,
    play: bool,
) {
    unsafe {
        let i = as_inst_mut(dg_flash_root(d, sprite));
        if !i.is_null() {
            flash_seek_instance(i, frame, play);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_play(d: *mut dg_runtime_t, sprite: c_uint, play: bool) {
    unsafe {
        let i = as_inst_mut(dg_flash_root(d, sprite));
        if !i.is_null() {
            (*i).playing = play;
            (*d).sprites[sprite as usize].film_paused = !play;
        }
    }
}

unsafe fn flash_name_equal(a: *const c_char, b: *const c_char, fold: bool) -> bool {
    unsafe {
        let ab = cstr_bytes(a);
        let bb = cstr_bytes(b);
        if fold {
            ab.eq_ignore_ascii_case(bb)
        } else {
            ab == bb
        }
    }
}

unsafe fn flash_named(parent: *mut FlashInstance, name: *const c_char) -> *mut FlashInstance {
    unsafe {
        if parent.is_null() {
            return ptr::null_mut();
        }
        let fold = (*(*(*parent).movie).member).flash_version <= 6;
        let mut i = (*(*parent).movie).instances;
        while !i.is_null() {
            if (*i).alive && (*i).parent == parent && flash_name_equal((*i).name, name, fold) {
                return i;
            }
            i = (*i).next;
        }
        ptr::null_mut()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_named(
    parent: *mut dg_flash_instance_t,
    name: *const c_char,
    fold_case: bool,
) -> *mut dg_flash_instance_t {
    unsafe {
        let parent = as_inst_mut(parent);
        if !fold_case {
            return to_abi_inst(flash_named(parent, name));
        }
        if !parent.is_null() {
            let target = cstr_bytes(name);
            let mut i = (*(*parent).movie).instances;
            while !i.is_null() {
                if (*i).alive
                    && (*i).parent == parent
                    && cstr_bytes((*i).name).eq_ignore_ascii_case(target)
                {
                    return to_abi_inst(i);
                }
                i = (*i).next;
            }
        }
        ptr::null_mut()
    }
}

unsafe extern "C" fn flash_host_target(
    ctx: *mut c_void,
    _vm: *mut dg_avm1_t,
    object: lv_t,
    mut path: *const c_char,
) -> lv_t {
    unsafe {
        let m = ctx as *mut FlashMovie;
        let mut i = flash_find(m, object);
        if i.is_null() {
            i = (*m).root;
        }
        if *path as u8 == b'/' {
            i = (*m).root;
            path = path.add(1);
        }
        let mut part = [0u8; 128];
        while *path != 0 && !i.is_null() {
            let mut n = 0usize;
            while *path != 0 && !matches!(*path as u8, b'/' | b'.' | b':') {
                if n + 1 == part.len() {
                    lv_fail(
                        (*(*m).director).values,
                        c"Flash target component too long".as_ptr(),
                    );
                    return 0;
                }
                part[n] = *path as u8;
                n += 1;
                path = path.add(1);
            }
            part[n] = 0;
            if *path != 0 {
                path = path.add(1);
            }
            if n == 0 {
                continue;
            }
            let comp = &part[..n];
            if comp == b"_root" || comp == b"_level0" {
                i = (*m).root;
            } else if comp == b"_parent" {
                i = (*i).parent;
            } else if comp != b"this" {
                i = flash_named(i, part.as_ptr() as *const c_char);
            }
        }
        if i.is_null() {
            0
        } else {
            (*i).roots[ROOT_OBJECT]
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_target(
    instance: *mut dg_flash_instance_t,
    path: *const c_char,
) -> lv_t {
    unsafe {
        let instance = as_inst_mut(instance);
        if instance.is_null() {
            0
        } else {
            let m = (*instance).movie;
            flash_host_target(m as *mut c_void, (*m).vm, (*instance).roots[ROOT_OBJECT], path)
        }
    }
}

unsafe fn flash_world(mut i: *const FlashInstance, out: &mut [f32; 6]) {
    unsafe {
        *out = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        while !i.is_null() && !(*i).parent.is_null() {
            let m = &(*i).matrix;
            let old = *out;
            out[0] = m[0] * old[0] + m[2] * old[1];
            out[1] = m[1] * old[0] + m[3] * old[1];
            out[2] = m[0] * old[2] + m[2] * old[3];
            out[3] = m[1] * old[2] + m[3] * old[3];
            out[4] = m[0] * old[4] + m[2] * old[5] + m[4];
            out[5] = m[1] * old[4] + m[3] * old[5] + m[5];
            i = (*i).parent;
        }
    }
}

fn flash_inverse(m: &[f32; 6], x: &mut f32, y: &mut f32) -> bool {
    let det = m[0] * m[3] - m[1] * m[2];
    if det.abs() < 0.0000001 {
        return false;
    }
    let dx = *x - m[4];
    let dy = *y - m[5];
    *x = (m[3] * dx - m[2] * dy) / det;
    *y = (-m[1] * dx + m[0] * dy) / det;
    true
}

unsafe fn flash_point_local(i: *mut FlashInstance, x: &mut f32, y: &mut f32) -> bool {
    unsafe {
        let mut matrix = [0.0f32; 6];
        flash_world(i, &mut matrix);
        flash_inverse(&matrix, x, y)
    }
}

unsafe fn flash_point_global(i: *mut FlashInstance, x: &mut f32, y: &mut f32) {
    unsafe {
        let mut m = [0.0f32; 6];
        flash_world(i, &mut m);
        let xx = *x;
        let yy = *y;
        *x = m[0] * xx + m[2] * yy + m[4];
        *y = m[1] * xx + m[3] * yy + m[5];
    }
}

fn flash_bounds_add(bounds: &mut [f32; 4], any: &mut bool, box_rect: &[f32; 4], matrix: &[f32; 6]) {
    for corner in 0..4u32 {
        let x = box_rect[0] + if corner == 1 || corner == 2 { box_rect[2] } else { 0.0 };
        let y = box_rect[1] + if corner >= 2 { box_rect[3] } else { 0.0 };
        let px = matrix[0] * x + matrix[2] * y + matrix[4];
        let py = matrix[1] * x + matrix[3] * y + matrix[5];
        if !*any {
            bounds[0] = px;
            bounds[2] = px;
            bounds[1] = py;
            bounds[3] = py;
            *any = true;
        } else {
            bounds[0] = bounds[0].min(px);
            bounds[1] = bounds[1].min(py);
            bounds[2] = bounds[2].max(px);
            bounds[3] = bounds[3].max(py);
        }
    }
}

unsafe fn flash_local_bounds(
    i: *mut FlashInstance,
    bounds: &mut [f32; 4],
    nesting: c_uint,
) -> bool {
    unsafe {
        if nesting >= 32 {
            lv_fail(
                (*(*(*i).movie).director).values,
                c"Flash bounds nesting exceeded".as_ptr(),
            );
            return false;
        }
        let mut any = false;
        let mut box_rect = [0.0f32; 4];
        let identity: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        if !(*i).field.is_null() || (!(*i).placement.is_null() && !(*(*i).placement).asset.is_null())
        {
            flash_bounds_add(bounds, &mut any, &(*i).bounds, &identity);
        }
        for path in 0..(*i).path_count as usize {
            let p = (*i).paths.add(path);
            let margin = if (*p).stroked {
                (*p).line_width.max(1.0) / 2.0
            } else {
                0.0
            };
            if !(*p).stroked && !(*p).filled {
                continue;
            }
            for point in 0..(*p).count as usize {
                let xy = *(*i).points.add((*p).first as usize + point);
                let dot = [xy.x - margin, xy.y - margin, margin * 2.0, margin * 2.0];
                flash_bounds_add(bounds, &mut any, &dot, &identity);
            }
        }
        let count = dg_flash_layer_count(to_abi_inst(i));
        for n in 0..count {
            let mut layer: dg_flash_layer_view_t = zeroed();
            if !dg_flash_layer_at(to_abi_inst(i), n, &raw mut layer) {
                continue;
            }
            let p = layer.layer;
            if !p.is_null() && (*p).clip_depth != 0 {
                continue;
            }
            if !layer.instance.is_null() {
                let inst = as_inst_mut(layer.instance);
                if flash_local_bounds(inst, &mut box_rect, nesting + 1) {
                    flash_bounds_add(bounds, &mut any, &box_rect, &(*inst).matrix);
                }
            } else if !p.is_null() && !(*p).asset.is_null() {
                let mut matrix: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
                if (*p).affine {
                    for k in 0..6 {
                        matrix[k] = (*p).matrix[k] as f32 / 65536.0;
                    }
                }
                box_rect[0] = f32::from((*p).value.x);
                box_rect[1] = f32::from((*p).value.y);
                box_rect[2] = f32::from((*p).value.width);
                box_rect[3] = f32::from((*p).value.height);
                flash_bounds_add(bounds, &mut any, &box_rect, &matrix);
            }
        }
        if any {
            bounds[2] -= bounds[0];
            bounds[3] -= bounds[1];
        } else {
            *bounds = [0.0; 4];
        }
        any
    }
}

unsafe fn flash_bounds_in(
    i: *mut FlashInstance,
    target: *mut FlashInstance,
    bounds: &mut [f32; 4],
) {
    unsafe {
        let mut local = [0.0f32; 4];
        flash_local_bounds(i, &mut local, 0);
        let left = local[0];
        let top = local[1];
        let right = left + local[2];
        let bottom = top + local[3];
        let mut x = [left, right, right, left];
        let mut y = [top, top, bottom, bottom];
        for n in 0..4 {
            flash_point_global(i, &mut x[n], &mut y[n]);
            if !target.is_null() {
                flash_point_local(target, &mut x[n], &mut y[n]);
            }
            if n == 0 {
                bounds[0] = x[n];
                bounds[2] = x[n];
                bounds[1] = y[n];
                bounds[3] = y[n];
            } else {
                bounds[0] = bounds[0].min(x[n]);
                bounds[1] = bounds[1].min(y[n]);
                bounds[2] = bounds[2].max(x[n]);
                bounds[3] = bounds[3].max(y[n]);
            }
        }
    }
}

unsafe extern "C" fn flash_host_get(
    ctx: *mut c_void,
    vm: *mut dg_avm1_t,
    object: lv_t,
    mut key: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let m = ctx as *mut FlashMovie;
        let i = flash_find(m, object);
        if i.is_null() {
            return false;
        }
        let mut folded = [0u8; 128];
        let raw_bytes = cstr_bytes(key);
        if (*(*m).member).flash_version <= 6
            && raw_bytes.first() == Some(&b'_')
            && raw_bytes.len() < folded.len()
        {
            for (idx, &b) in raw_bytes.iter().enumerate() {
                folded[idx] = b.to_ascii_lowercase();
            }
            folded[raw_bytes.len()] = 0;
            key = folded.as_ptr() as *const c_char;
        }
        if !(*i).alive {
            *out = 0;
            return true;
        }
        let child = flash_named(i, key);
        if !child.is_null() {
            *out = (*child).roots[ROOT_OBJECT];
            return true;
        }
        let key_bytes = cstr_bytes(key);
        if key_bytes == b"_parent" {
            *out = if !(*i).parent.is_null() {
                (*(*i).parent).roots[ROOT_OBJECT]
            } else {
                0
            };
            return true;
        }
        if key_bytes == b"_root" || key_bytes == b"_level0" {
            *out = (*(*m).root).roots[ROOT_OBJECT];
            return true;
        }
        if key_bytes == b"_name" {
            *out = lv_text((*(*m).director).values, (*i).name, false);
            return true;
        }
        if key_bytes == b"_currentframe" {
            *out = lv_num(f64::from((*i).frame + 1));
            return true;
        }
        if key_bytes == b"_totalframes" || key_bytes == b"_framesloaded" {
            *out = lv_num(if !(*i).clip.is_null() {
                f64::from((*(*i).clip).frame_count)
            } else {
                1.0
            });
            return true;
        }
        if key_bytes == b"_visible" {
            *out = dg_avm1_boolean((*i).visible);
            return true;
        }
        if !(*i).field.is_null() {
            if dg_avm1_own_get(vm, object, key, out) {
                return true;
            }
            if (*(*i).field).style.is_null()
                && (key_bytes == b"size" || key_bytes == b"font" || key_bytes == b"textColor")
            {
                lv_fail(
                    (*(*m).director).values,
                    c"Flash text field is missing its font descriptor".as_ptr(),
                );
                *out = 0;
                return true;
            }
            if key_bytes == b"size" {
                *out = lv_num(f64::from((*(*(*i).field).style).size));
                return true;
            }
            if key_bytes == b"font" {
                *out = lv_text(
                    (*(*m).director).values,
                    (*(*(*i).field).style).font_name,
                    false,
                );
                return true;
            }
            if key_bytes == b"textColor" {
                *out = lv_num(f64::from((*(*(*i).field).style).color));
                return true;
            }
            if key_bytes == b"wordWrap" {
                *out = dg_avm1_boolean((*(*i).field).word_wrap != 0);
                return true;
            }
            if key_bytes == b"multiline" {
                *out = dg_avm1_boolean((*(*i).field).multiline != 0);
                return true;
            }
            if key_bytes == b"embedFonts" {
                *out = dg_avm1_boolean((*(*i).field).embed_fonts);
                return true;
            }
        }
        let number: f32 = if key_bytes == b"_x" {
            (*i).matrix[4]
        } else if key_bytes == b"_y" {
            (*i).matrix[5]
        } else if key_bytes == b"_alpha" {
            (*i).alpha
        } else if key_bytes == b"_xmouse" || key_bytes == b"_ymouse" {
            let mut x = (*m).mouse_x;
            let mut y = (*m).mouse_y;
            flash_point_local(i, &mut x, &mut y);
            if key_bytes == b"_xmouse" { x } else { y }
        } else if key_bytes == b"_xscale" {
            (*i).matrix[0].hypot((*i).matrix[1]) * 100.0 * (*i).scale_sign[0]
        } else if key_bytes == b"_yscale" {
            (*i).matrix[2].hypot((*i).matrix[3]) * 100.0 * (*i).scale_sign[1]
        } else if key_bytes == b"_rotation" {
            ((*i).matrix[1] * (*i).scale_sign[0]).atan2((*i).matrix[0] * (*i).scale_sign[0]) * 180.0
                / PI_F32
        } else if key_bytes == b"_width" || key_bytes == b"_height" {
            let width = key_bytes == b"_width";
            let mut box_rect = [0.0f32; 4];
            flash_local_bounds(i, &mut box_rect, 0);
            if !(*i).field.is_null() {
                (*i).bounds[if width { 2 } else { 3 }]
            } else if width {
                (*i).matrix[0].abs() * box_rect[2] + (*i).matrix[2].abs() * box_rect[3]
            } else {
                (*i).matrix[1].abs() * box_rect[2] + (*i).matrix[3].abs() * box_rect[3]
            }
        } else {
            return false;
        };
        *out = lv_num(f64::from(number));
        true
    }
}

unsafe extern "C" fn flash_host_set(
    ctx: *mut c_void,
    vm: *mut dg_avm1_t,
    object: lv_t,
    mut key: *const c_char,
    value: lv_t,
) -> bool {
    unsafe {
        let m = ctx as *mut FlashMovie;
        let i = flash_find(m, object);
        if i.is_null() {
            return false;
        }
        let mut folded = [0u8; 128];
        let raw_bytes = cstr_bytes(key);
        if (*(*m).member).flash_version <= 6
            && raw_bytes.first() == Some(&b'_')
            && raw_bytes.len() < folded.len()
        {
            for (idx, &b) in raw_bytes.iter().enumerate() {
                folded[idx] = b.to_ascii_lowercase();
            }
            folded[raw_bytes.len()] = 0;
            key = folded.as_ptr() as *const c_char;
        }
        if !(*i).alive {
            return true;
        }
        let key_bytes = cstr_bytes(key);
        if key_bytes == b"_visible" {
            (*i).visible = dg_avm1_truth(vm, value);
            flash_changed(i);
            return true;
        }
        if key_bytes == b"_name" {
            let text = dg_avm1_string(vm, value);
            let s = cstr_bytes(lv_cstr((*(*m).director).values, text));
            let name = c_malloc(s.len() + 1) as *mut c_char;
            if name.is_null() {
                lv_fail((*(*m).director).values, c"Flash name allocation".as_ptr());
                return true;
            }
            ptr::copy_nonoverlapping(s.as_ptr(), name as *mut u8, s.len());
            *name.add(s.len()) = 0;
            c_free((*i).name as *mut u8);
            (*i).name = name;
            return true;
        }
        let geometry = matches!(
            key_bytes,
            b"_x" | b"_y" | b"_alpha" | b"_xscale" | b"_yscale" | b"_rotation" | b"_width" | b"_height"
        );
        if !geometry {
            if !(*i).field.is_null() && (key_bytes == b"text" || key_bytes == b"htmlText") {
                dg_avm1_own_set(vm, object, c"text".as_ptr(), dg_avm1_string(vm, value));
                flash_changed(i);
                return true;
            }
            if !(*i).field.is_null()
                && matches!(
                    key_bytes,
                    b"embedFonts" | b"wordWrap" | b"multiline" | b"textColor"
                )
            {
                dg_avm1_own_set(vm, object, key, value);
                flash_changed(i);
                return true;
            }
            return false;
        }
        let number = dg_avm1_number(vm, value);
        if !number.is_finite() || number.abs() > 1_000_000.0 {
            lv_fail((*(*m).director).values, c"invalid Flash geometry".as_ptr());
            return true;
        }
        let n = number as f32;
        if key_bytes == b"_x" {
            (*i).matrix[4] = n;
            (*i).overridden |= 1;
        } else if key_bytes == b"_y" {
            (*i).matrix[5] = n;
            (*i).overridden |= 2;
        } else if key_bytes == b"_alpha" {
            (*i).alpha = n.min(100.0).max(0.0);
        } else if !(*i).field.is_null() && (key_bytes == b"_width" || key_bytes == b"_height") {
            (*i).bounds[if key_bytes == b"_width" { 2 } else { 3 }] = n.max(0.0);
        } else if key_bytes == b"_rotation" {
            let delta = n * PI_F32 / 180.0
                - ((*i).matrix[1] * (*i).scale_sign[0]).atan2((*i).matrix[0] * (*i).scale_sign[0]);
            let c = delta.cos();
            let s = delta.sin();
            let a = (*i).matrix[0];
            let b = (*i).matrix[1];
            let cc = (*i).matrix[2];
            let dd = (*i).matrix[3];
            (*i).matrix[0] = a * c - b * s;
            (*i).matrix[1] = a * s + b * c;
            (*i).matrix[2] = cc * c - dd * s;
            (*i).matrix[3] = cc * s + dd * c;
            (*i).overridden |= 4;
        } else {
            let x = key_bytes == b"_width" || key_bytes == b"_xscale";
            let at = if x { 0usize } else { 2usize };
            let old = (*i).matrix[at].hypot((*i).matrix[at + 1]);
            if key_bytes == b"_xscale" || key_bytes == b"_yscale" {
                let scale = n / 100.0;
                let sign_idx = if x { 0 } else { 1 };
                if old != 0.0 {
                    let ratio = scale / (old * (*i).scale_sign[sign_idx]);
                    (*i).matrix[at] *= ratio;
                    (*i).matrix[at + 1] *= ratio;
                } else {
                    (*i).matrix[at] = if x { scale } else { 0.0 };
                    (*i).matrix[at + 1] = if x { 0.0 } else { scale };
                }
                (*i).scale_sign[sign_idx] = if scale < 0.0 { -1.0 } else { 1.0 };
            } else {
                // Original Adobe Flash32 source-free geometry probes: _width/_height
                // derive both column scales from the axis-aligned transformed bounds.
                // This also preserves Flash's unintuitive behavior at 90 degrees.
                let mut box_rect = [0.0f32; 4];
                flash_local_bounds(i, &mut box_rect, 0);
                let mut unit: [f32; 4] = [
                    (*i).matrix[0],
                    (*i).matrix[1],
                    (*i).matrix[2],
                    (*i).matrix[3],
                ];
                for column in 0..2usize {
                    let length =
                        unit[column * 2].hypot(unit[column * 2 + 1]) * (*i).scale_sign[column];
                    if length != 0.0 {
                        unit[column * 2] /= length;
                        unit[column * 2 + 1] /= length;
                    }
                }
                let uw = unit[0].abs() * box_rect[2] + unit[2].abs() * box_rect[3];
                let uh = unit[1].abs() * box_rect[2] + unit[3].abs() * box_rect[3];
                let width =
                    (*i).matrix[0].abs() * box_rect[2] + (*i).matrix[2].abs() * box_rect[3];
                let height =
                    (*i).matrix[1].abs() * box_rect[2] + (*i).matrix[3].abs() * box_rect[3];
                let sx = if uw != 0.0 {
                    (if x { n } else { width }) / uw
                } else {
                    0.0
                };
                let sy = if uh != 0.0 {
                    (if x { height } else { n }) / uh
                } else {
                    0.0
                };
                (*i).matrix[0] = unit[0] * sx;
                (*i).matrix[1] = unit[1] * sx;
                (*i).matrix[2] = unit[2] * sy;
                (*i).matrix[3] = unit[3] * sy;
                (*i).scale_sign[0] = if sx < 0.0 { -1.0 } else { 1.0 };
                (*i).scale_sign[1] = if sy < 0.0 { -1.0 } else { 1.0 };
            }
            (*i).overridden |= 4;
        }
        flash_changed(i);
        true
    }
}

unsafe extern "C" fn flash_host_call(
    ctx: *mut c_void,
    vm: *mut dg_avm1_t,
    name: *const c_char,
    receiver: lv_t,
    argc: c_uint,
    argv: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let m = ctx as *mut FlashMovie;
        let i = flash_find(m, receiver);
        let name_bytes = cstr_bytes(name);
        let method_bytes = match name_bytes.iter().position(|&b| b == b'.') {
            Some(pos) => &name_bytes[pos + 1..],
            None => name_bytes,
        };
        if method_bytes == b"stopAllSounds" {
            let state = as_state_mut((*(*m).director).flash_state);
            if !state.is_null() {
                let mut movie = (*state).movies;
                while !movie.is_null() {
                    for n in 0..FLASH_VOICE_LIMIT {
                        (*movie).voices[n].value.playing = false;
                    }
                    movie = (*movie).next;
                }
            }
            *out = 0;
            return true;
        }
        if method_bytes == b"getURL" {
            if argc != 0 {
                let url = lv_cstr((*(*m).director).values, dg_avm1_string(vm, *argv));
                if !dg_flash_lingo_url((*m).director, url) {
                    lv_fail(
                        (*(*m).director).values,
                        c"unsupported Flash URL scheme".as_ptr(),
                    );
                    return true;
                }
            }
            *out = 0;
            return true;
        }
        if i.is_null() {
            return false;
        }
        *out = 0;
        if !(*i).alive {
            return true;
        }
        if flash_drawing(i, method_bytes, argc, argv, out) {
            return true;
        }
        if name_bytes.starts_with(b"Color.") {
            let mut transform: [i16; 8] = [256, 256, 256, 256, 0, 0, 0, 0];
            if (*i).color_override {
                transform = (*i).cxform;
            } else if !(*i).placement.is_null() && (*(*i).placement).has_cxform {
                transform = (*(*i).placement).cxform;
            }
            if method_bytes == b"setRGB" {
                if argc != 0 {
                    let color = dg_avm1_number(vm, *argv) as i64 as u32;
                    transform[0] = 0;
                    transform[1] = 0;
                    transform[2] = 0;
                    transform[4] = ((color >> 16) & 255) as i16;
                    transform[5] = ((color >> 8) & 255) as i16;
                    transform[6] = (color & 255) as i16;
                }
            } else if method_bytes == b"getRGB" {
                let rgb = (u32::from((transform[4] as u16) & 255) << 16)
                    | (u32::from((transform[5] as u16) & 255) << 8)
                    | u32::from((transform[6] as u16) & 255);
                *out = lv_num(f64::from(rgb));
                return true;
            } else if method_bytes == b"setTransform" {
                if argc != 0 {
                    const KEYS: [&core::ffi::CStr; 8] =
                        [c"ra", c"ga", c"ba", c"aa", c"rb", c"gb", c"bb", c"ab"];
                    for n in 0..8 {
                        let value = dg_avm1_get(vm, *argv, KEYS[n].as_ptr());
                        if value != 0 {
                            let number =
                                dg_avm1_number(vm, value) * if n < 4 { 2.56 } else { 1.0 };
                            if number.is_finite() {
                                transform[n] = number.min(32767.0).max(-32768.0) as i16;
                            }
                        }
                    }
                }
            } else if method_bytes == b"getTransform" {
                *out = dg_avm1_object(
                    vm,
                    dg_avm1_library_prototype((*m).library, c"Object".as_ptr()),
                );
                const KEYS: [&core::ffi::CStr; 8] =
                    [c"ra", c"ga", c"ba", c"aa", c"rb", c"gb", c"bb", c"ab"];
                for n in 0..8 {
                    dg_avm1_own_set(
                        vm,
                        *out,
                        KEYS[n].as_ptr(),
                        lv_num(f64::from(transform[n]) / if n < 4 { 2.56 } else { 1.0 }),
                    );
                }
                return true;
            } else {
                return false;
            }
            (*i).cxform = transform;
            (*i).color_override = true;
            flash_changed(i);
            return true;
        }
        if method_bytes == b"play" || method_bytes == b"stop" {
            (*i).playing = method_bytes == b"play";
            if (*i).parent.is_null() {
                (*(*m).director).sprites[(*m).sprite as usize].film_paused = !(*i).playing;
            }
            return true;
        }
        if method_bytes == b"gotoAndPlay" || method_bytes == b"gotoAndStop" {
            if argc != 0 {
                flash_seek_instance(
                    i,
                    flash_frame_number(i, *argv),
                    method_bytes == b"gotoAndPlay",
                );
            }
            return true;
        }
        if method_bytes == b"nextFrame" || method_bytes == b"prevFrame" {
            let mut frame = (*i).frame;
            if method_bytes == b"nextFrame" {
                if !(*i).clip.is_null() && frame + 1 < c_uint::from((*(*i).clip).frame_count) {
                    frame += 1;
                }
            } else if frame != 0 {
                frame -= 1;
            }
            flash_seek_instance(i, frame, false);
            return true;
        }
        if method_bytes == b"getDepth" {
            *out = lv_num(f64::from((*i).depth as i32 - 16384));
            return true;
        }
        if method_bytes == b"getNextHighestDepth" {
            let mut max: c_uint = 16384;
            let mut c = (*m).instances;
            while !c.is_null() {
                if (*c).alive && (*c).parent == i && (*c).depth >= max {
                    max = (*c).depth + 1;
                }
                c = (*c).next;
            }
            *out = lv_num(f64::from(max - 16384));
            return true;
        }
        if method_bytes == b"getInstanceAtDepth" {
            let c = if argc != 0 {
                let d = dg_avm1_number(vm, *argv) + 16384.0;
                if d.is_finite() && d >= 0.0 && d <= f64::from(u32::MAX) {
                    as_inst_mut(dg_flash_child(to_abi_inst(i), d as c_uint))
                } else {
                    ptr::null_mut()
                }
            } else {
                ptr::null_mut()
            };
            *out = if !c.is_null() {
                (*c).roots[ROOT_OBJECT]
            } else {
                0
            };
            return true;
        }
        if method_bytes == b"removeMovieClip" {
            if !(*i).parent.is_null() {
                flash_remove(i);
            }
            return true;
        }
        if method_bytes == b"removeTextField" {
            if !(*i).field.is_null() && !(*i).parent.is_null() {
                flash_remove(i);
            }
            return true;
        }
        if method_bytes == b"localToGlobal" || method_bytes == b"globalToLocal" {
            if argc != 0 {
                let mut x = dg_avm1_number(vm, dg_avm1_get(vm, *argv, c"x".as_ptr())) as f32;
                let mut y = dg_avm1_number(vm, dg_avm1_get(vm, *argv, c"y".as_ptr())) as f32;
                if method_bytes == b"localToGlobal" {
                    flash_point_global(i, &mut x, &mut y);
                } else {
                    flash_point_local(i, &mut x, &mut y);
                }
                dg_avm1_set(vm, *argv, c"x".as_ptr(), lv_num(f64::from(x)));
                dg_avm1_set(vm, *argv, c"y".as_ptr(), lv_num(f64::from(y)));
            }
            return true;
        }
        if method_bytes == b"getBounds" {
            let target = if argc != 0 { flash_find(m, *argv) } else { i };
            let mut bounds = [0.0f32; 4];
            flash_bounds_in(i, target, &mut bounds);
            *out = dg_avm1_object(
                vm,
                dg_avm1_library_prototype((*m).library, c"Object".as_ptr()),
            );
            const KEYS: [&core::ffi::CStr; 4] = [c"xMin", c"yMin", c"xMax", c"yMax"];
            for n in 0..4 {
                dg_avm1_own_set(vm, *out, KEYS[n].as_ptr(), lv_num(f64::from(bounds[n])));
            }
            return true;
        }
        if method_bytes == b"hitTest" {
            let mut hit = false;
            let mut a = [0.0f32; 4];
            flash_bounds_in(i, ptr::null_mut(), &mut a);
            if argc >= 2 {
                let mut x = dg_avm1_number(vm, *argv) as f32;
                let mut y = dg_avm1_number(vm, *argv.add(1)) as f32;
                hit = x >= a[0] && y >= a[1] && x < a[2] && y < a[3];
                if hit && argc > 2 && dg_avm1_truth(vm, *argv.add(2)) {
                    hit = flash_point_local(i, &mut x, &mut y)
                        && flash_display_hit(i, x, y, 0, false);
                }
            } else if argc != 0 {
                let other = flash_find(m, *argv);
                if !other.is_null() {
                    let mut b = [0.0f32; 4];
                    flash_bounds_in(other, ptr::null_mut(), &mut b);
                    hit = a[0] < b[2] && a[2] > b[0] && a[1] < b[3] && a[3] > b[1];
                }
            }
            *out = dg_avm1_boolean(hit);
            return true;
        }
        if method_bytes == b"swapDepths" {
            if argc != 0 && !(*i).parent.is_null() {
                let mut other = flash_find(m, *argv);
                let depth = if !other.is_null() {
                    f64::from((*other).depth)
                } else {
                    dg_avm1_number(vm, *argv) + 16384.0
                };
                if depth.is_finite()
                    && (0.0..=1_064_959.0).contains(&depth)
                    && (other.is_null() || (*other).parent == (*i).parent)
                {
                    if other.is_null() {
                        other = as_inst_mut(dg_flash_child(to_abi_inst((*i).parent), depth as c_uint));
                    }
                    if !other.is_null() {
                        (*other).depth = (*i).depth;
                        (*other).dynamic = true;
                    }
                    (*i).depth = depth as c_uint;
                    (*i).dynamic = true;
                    flash_changed(i);
                }
            }
            return true;
        }
        if method_bytes == b"startDrag" {
            (*m).drag = i;
            let mut x = (*m).mouse_x;
            let mut y = (*m).mouse_y;
            if !(*i).parent.is_null() {
                flash_point_local((*i).parent, &mut x, &mut y);
            }
            let center = argc != 0 && dg_avm1_truth(vm, *argv);
            (*m).drag_dx = if center { 0.0 } else { (*i).matrix[4] - x };
            (*m).drag_dy = if center { 0.0 } else { (*i).matrix[5] - y };
            (*m).drag_bounded = argc >= 5;
            if (*m).drag_bounded {
                for n in 0..4 {
                    (*m).drag_bounds[n] = dg_avm1_number(vm, *argv.add(n + 1)) as f32;
                }
            }
            return true;
        }
        if method_bytes == b"stopDrag" {
            (*m).drag = ptr::null_mut();
            return true;
        }
        if method_bytes == b"getTextFormat" || method_bytes == b"getNewTextFormat" {
            *out = dg_avm1_object(
                vm,
                dg_avm1_library_prototype((*m).library, c"TextFormat".as_ptr()),
            );
            const KEYS: [(&core::ffi::CStr, &core::ffi::CStr); 11] = [
                (c"font", c"font"),
                (c"size", c"size"),
                (c"color", c"textColor"),
                (c"bold", c"bold"),
                (c"italic", c"italic"),
                (c"underline", c"underline"),
                (c"align", c"align"),
                (c"leftMargin", c"leftMargin"),
                (c"rightMargin", c"rightMargin"),
                (c"indent", c"indent"),
                (c"leading", c"leading"),
            ];
            for &(fmt_key, field_key) in &KEYS {
                let value = dg_avm1_get(vm, receiver, field_key.as_ptr());
                if value != 0 {
                    dg_avm1_own_set(vm, *out, fmt_key.as_ptr(), value);
                }
            }
            return true;
        }
        if method_bytes == b"setTextFormat" || method_bytes == b"setNewTextFormat" {
            if argc != 0 {
                let format = *argv.add(argc as usize - 1);
                const KEYS: [(&core::ffi::CStr, &core::ffi::CStr); 11] = [
                    (c"font", c"font"),
                    (c"size", c"size"),
                    (c"color", c"textColor"),
                    (c"bold", c"bold"),
                    (c"italic", c"italic"),
                    (c"underline", c"underline"),
                    (c"align", c"align"),
                    (c"leftMargin", c"leftMargin"),
                    (c"rightMargin", c"rightMargin"),
                    (c"indent", c"indent"),
                    (c"leading", c"leading"),
                ];
                for &(fmt_key, field_key) in &KEYS {
                    let value = dg_avm1_get(vm, format, fmt_key.as_ptr());
                    if value != 0 {
                        dg_avm1_own_set(vm, receiver, field_key.as_ptr(), value);
                    }
                }
                flash_changed(i);
            }
            return true;
        }
        // Adobe AS2 MovieClip reference: creation is at a parent-local position;
        // duplicates restart at frame one and initObject is available to
        // constructors.
        if method_bytes == b"createTextField" {
            if argc < 6 {
                return true;
            }
            let depth = dg_avm1_number(vm, *argv.add(1)) + 16384.0;
            if !depth.is_finite() || !(0.0..=1_064_959.0).contains(&depth) {
                return true;
            }
            let mut geometry = [0.0f64; 4];
            for n in 0..4 {
                geometry[n] = dg_avm1_number(vm, *argv.add(n + 2));
                if !geometry[n].is_finite() || geometry[n].abs() > 32767.0 {
                    return true;
                }
            }
            let child_name = lv_cstr((*(*m).director).values, dg_avm1_string(vm, *argv));
            let old = as_inst_mut(dg_flash_child(to_abi_inst(i), depth as c_uint));
            if !old.is_null() {
                flash_remove(old);
            }
            let child = flash_new(m, i, ptr::null(), 0, child_name, depth as c_uint, true);
            if child.is_null() {
                return true;
            }
            (*child).owned_field = c_calloc(1, size_of::<dg_flash_field_t>()) as *mut dg_flash_field_t;
            (*child).owned_style = c_calloc(1, size_of::<dg_text_style_t>()) as *mut dg_text_style_t;
            if (*child).owned_field.is_null() || (*child).owned_style.is_null() {
                lv_fail(
                    (*(*m).director).values,
                    c"Flash text field allocation".as_ptr(),
                );
                return true;
            }
            // A dynamic field's default face must be resolved from the selected media
            // before rendering. Font 255 is deliberately not a substitute glyph atlas.
            *(*child).owned_style = dg_text_style_t {
                font_name: c"Times New Roman".as_ptr(),
                font_id: 255,
                size: 12,
                align: 0,
                ascent: 12,
                descent: 0,
                leading: 0,
                line_height: 14,
                color: 0,
                advances: ptr::null(),
                kerning: ptr::null(),
                kerning_count: 0,
                advance_count: 0,
            };
            *(*child).owned_field = dg_flash_field_t {
                name: (*child).name,
                variable: ptr::null(),
                text: c"".as_ptr(),
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                margin_left: 0,
                margin_right: 0,
                indent: 0,
                align: 0,
                word_wrap: 0,
                multiline: 0,
                leading: 0,
                style: (*child).owned_style,
                local_bounds: [0; 4],
                id: 0,
                embed_fonts: false,
            };
            (*child).field = (*child).owned_field;
            (*child).playing = false;
            (*child).matrix[4] = geometry[0] as f32;
            (*child).matrix[5] = geometry[1] as f32;
            (*child).bounds[2] = (geometry[2] as f32).max(0.0);
            (*child).bounds[3] = (geometry[3] as f32).max(0.0);
            dg_avm1_set(
                vm,
                (*child).roots[ROOT_OBJECT],
                c"__proto__".as_ptr(),
                dg_avm1_library_prototype((*m).library, c"TextField".as_ptr()),
            );
            dg_avm1_own_set(
                vm,
                (*child).roots[ROOT_OBJECT],
                c"text".as_ptr(),
                lv_text((*(*m).director).values, c"".as_ptr(), false),
            );
            dg_avm1_own_set(
                vm,
                (*child).roots[ROOT_OBJECT],
                c"type".as_ptr(),
                lv_text((*(*m).director).values, c"dynamic".as_ptr(), false),
            );
            dg_avm1_own_set(
                vm,
                (*child).roots[ROOT_OBJECT],
                c"selectable".as_ptr(),
                dg_avm1_boolean(true),
            );
            if (*(*m).member).flash_version >= 8 {
                *out = (*child).roots[ROOT_OBJECT];
            }
            flash_changed(child);
            return true;
        }
        if method_bytes == b"duplicateMovieClip" {
            if argc < 2 || (*i).parent.is_null() || !(*i).field.is_null() || !(*i).button.is_null()
            {
                return true;
            }
            let depth = dg_avm1_number(vm, *argv.add(1)) + 16384.0;
            if !depth.is_finite() || !(0.0..=1_064_959.0).contains(&depth) {
                return true;
            }
            let child_name = lv_cstr((*(*m).director).values, dg_avm1_string(vm, *argv));
            let old = as_inst_mut(dg_flash_child(to_abi_inst((*i).parent), depth as c_uint));
            if !old.is_null() {
                flash_remove(old);
            }
            let clip_id = if !(*i).clip.is_null() {
                c_uint::from((*(*i).clip).id)
            } else {
                0
            };
            let child = flash_new(
                m,
                (*i).parent,
                (*i).placement,
                clip_id,
                child_name,
                depth as c_uint,
                true,
            );
            if child.is_null() {
                return true;
            }
            (*child).matrix = (*i).matrix;
            (*child).scale_sign = (*i).scale_sign;
            (*child).overridden = 7;
            (*child).alpha = (*i).alpha;
            (*child).visible = (*i).visible;
            (*child).color_override = (*i).color_override;
            (*child).cxform = (*i).cxform;
            if (*i).point_count != 0 {
                let pts_bytes = (*i).point_count as usize * size_of::<dg_flash_point_t>();
                let paths_bytes = (*i).path_count as usize * size_of::<dg_flash_path_t>();
                (*child).points = c_malloc(pts_bytes) as *mut dg_flash_point_t;
                (*child).paths = c_malloc(paths_bytes) as *mut dg_flash_path_t;
                if (*child).points.is_null() || (*child).paths.is_null() {
                    lv_fail(
                        (*(*m).director).values,
                        c"Flash duplicate graphics allocation".as_ptr(),
                    );
                    return true;
                }
                ptr::copy_nonoverlapping(
                    (*i).points,
                    (*child).points,
                    (*i).point_count as usize,
                );
                ptr::copy_nonoverlapping((*i).paths, (*child).paths, (*i).path_count as usize);
                (*child).point_capacity = (*i).point_count;
                (*child).point_count = (*i).point_count;
                (*child).path_capacity = (*i).path_count;
                (*child).path_count = (*i).path_count;
                (*child).pen = (*i).pen;
                (*child).pen_x = (*i).pen_x;
                (*child).pen_y = (*i).pen_y;
                (*child).path_open = (*i).path_open;
            }
            if argc > 2 && lv_type(*argv.add(2)) == LV_PROPLIST {
                let init_obj = *argv.add(2);
                let r = (*(*m).director).values;
                let count = lv_count(r, init_obj);
                for n in 1..=count {
                    let key = lv_at(r, init_obj, n * 2 - 1);
                    if lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL {
                        dg_avm1_set(
                            vm,
                            (*child).roots[ROOT_OBJECT],
                            lv_cstr(r, key),
                            lv_at(r, init_obj, n * 2),
                        );
                    }
                }
            }
            *out = (*child).roots[ROOT_OBJECT];
            flash_changed(child);
            return true;
        }
        if method_bytes == b"attachMovie" || method_bytes == b"createEmptyMovieClip" {
            let attach = method_bytes == b"attachMovie";
            let offset: usize = if attach { 1 } else { 0 };
            if (argc as usize) < offset + 2 {
                return true;
            }
            let mut id: c_uint = 0;
            if attach {
                let symbol = cstr_bytes(lv_cstr((*(*m).director).values, dg_avm1_string(vm, *argv)));
                for n in 0..usize::from((*(*m).member).flash_export_count) {
                    let exp = (*(*m).member).flash_exports.add(n);
                    if symbol == cstr_bytes((*exp).name) {
                        id = c_uint::from((*exp).id);
                    }
                }
                if id == 0 {
                    return true;
                }
            }
            let child_name =
                lv_cstr((*(*m).director).values, dg_avm1_string(vm, *argv.add(offset)));
            let depth = dg_avm1_number(vm, *argv.add(offset + 1)) + 16384.0;
            if !depth.is_finite() || !(0.0..=1_064_959.0).contains(&depth) {
                return true;
            }
            let old = as_inst_mut(dg_flash_child(to_abi_inst(i), depth as c_uint));
            if !old.is_null() {
                flash_remove(old);
            }
            let child = flash_new(m, i, ptr::null(), id, child_name, depth as c_uint, true);
            if !child.is_null() {
                *out = (*child).roots[ROOT_OBJECT];
                if attach && argc > 3 && lv_type(*argv.add(3)) == LV_PROPLIST {
                    let init_obj = *argv.add(3);
                    let r = (*(*m).director).values;
                    let count = lv_count(r, init_obj);
                    for n in 1..=count {
                        let key = lv_at(r, init_obj, n * 2 - 1);
                        if lv_type(key) == LV_STRING || lv_type(key) == LV_SYMBOL {
                            dg_avm1_set(
                                vm,
                                (*child).roots[ROOT_OBJECT],
                                lv_cstr(r, key),
                                lv_at(r, init_obj, n * 2),
                            );
                        }
                    }
                }
                flash_changed(child);
            }
            return true;
        }
        false
    }
}

unsafe fn flash_instance_free(i: *mut FlashInstance) {
    unsafe {
        flash_root_unlink((*(*(*i).movie).director).values, &raw mut (*i).root);
        c_free((*i).name as *mut u8);
        c_free((*i).paths as *mut u8);
        c_free((*i).points as *mut u8);
        c_free((*i).owned_field as *mut u8);
        c_free((*i).owned_style as *mut u8);
        c_free(i as *mut u8);
    }
}

unsafe fn flash_collect(m: *mut FlashMovie) {
    unsafe {
        let r = (*(*m).director).values;
        // Collect only between complete action batches. Pending unload jobs and
        // suspended AVM frames can still hold native instance pointers.
        if (*m).retired < 32 || (*m).busy || (*m).queue_count != 0 || (*r).atomic_depth != 0 {
            return;
        }
        // Retired display objects must not keep themselves (or each other) alive.
        // Trace all remaining script/VM/library roots before reclaiming their native
        // storage. Externally held removed MovieClip objects keep their identity.
        let mut i = (*m).instances;
        while !i.is_null() {
            if !(*i).alive {
                (*i).root.count = 0;
            }
            i = (*i).next;
        }
        let mut at: *mut *mut FlashInstance = &raw mut (*m).instances;
        while !(*at).is_null() {
            let inst = *at;
            if !(*inst).alive
                && !lv_has_reference(r, LV_PROPLIST, lv_id((*inst).roots[ROOT_OBJECT]))
            {
                *at = (*inst).next;
                (*m).count -= 1;
                (*m).retired -= 1;
                flash_instance_free(inst);
            } else {
                if !(*inst).alive {
                    (*inst).root.count = 2;
                    // Every descendant was removed with its parent. Dead-object getters
                    // are inert, so no native link into a reclaimed ancestor is needed.
                    (*inst).parent = ptr::null_mut();
                }
                at = &raw mut (*inst).next;
            }
        }
    }
}

unsafe fn flash_movie_dispose(m: *mut FlashMovie) {
    unsafe {
        dg_avm1_library_dispose((*m).library);
        dg_avm1_dispose((*m).vm);
        let mut i = (*m).instances;
        while !i.is_null() {
            let next = (*i).next;
            flash_instance_free(i);
            i = next;
        }
        c_free((*m).initialized as *mut u8);
        c_free(m as *mut u8);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_dispose(d: *mut dg_runtime_t) {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if state.is_null() {
            return;
        }
        let mut m = (*state).movies;
        while !m.is_null() {
            let next = (*m).next;
            flash_movie_dispose(m);
            m = next;
        }
        c_free(state as *mut u8);
        (*d).flash_state = ptr::null_mut();
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_sync(d: *mut dg_runtime_t) {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut at: *mut *mut FlashMovie = &raw mut (*state).movies;
            while !(*at).is_null() {
                let m = *at;
                let s = &(*d).sprites[(*m).sprite as usize];
                if s.value.type_ == 0 || s.value.member != (*(*m).member).id {
                    *at = (*m).next;
                    flash_movie_dispose(m);
                } else {
                    at = &raw mut (*m).next;
                }
            }
        }
        for channel in 1..DG_SPRITES {
            if (*(*d).values).failed {
                break;
            }
            let s = &(*d).sprites[channel as usize];
            if s.value.type_ == 0 {
                continue;
            }
            let member = dg_member(d, s.value.member);
            if member.is_null()
                || (*member).flash_clip_count == 0
                || (*member).film_frames.is_null()
                || !dg_flash_root(d, channel).is_null()
            {
                continue;
            }
            if (*d).flash_state.is_null() {
                (*d).flash_state = c_calloc(1, size_of::<FlashState>()) as *mut dg_flash_state;
            }
            let m = c_calloc(1, size_of::<FlashMovie>()) as *mut FlashMovie;
            if (*d).flash_state.is_null() || m.is_null() {
                c_free(m as *mut u8);
                lv_fail((*d).values, c"Flash runtime allocation".as_ptr());
                return;
            }
            (*m).director = d;
            (*m).member = member;
            (*m).sprite = channel;
            (*m).last_tick = u32::MAX;
            let init_slots = if (*member).flash_initializer_count != 0 {
                usize::from((*member).flash_initializer_count)
            } else {
                1
            };
            (*m).initialized = c_calloc(init_slots, size_of::<bool>()) as *mut bool;
            if (*m).initialized.is_null() {
                c_free(m as *mut u8);
                lv_fail(
                    (*d).values,
                    c"Flash initialization table allocation".as_ptr(),
                );
                return;
            }
            let host = dg_avm1_host_t {
                get: Some(flash_host_get),
                set: Some(flash_host_set),
                call: Some(flash_host_call),
                target: Some(flash_host_target),
                trace: Some(flash_host_trace),
            };
            (*m).library = dg_avm1_library_create(host, m as *mut c_void);
            (*m).vm = if !(*m).library.is_null() {
                let version = if (*member).flash_version != 0 {
                    c_uint::from((*member).flash_version)
                } else {
                    8
                };
                dg_avm1_create(
                    (*d).values,
                    version,
                    dg_avm1_library_host(),
                    (*m).library as *mut c_void,
                )
            } else {
                ptr::null_mut()
            };
            if (*m).vm.is_null() || !dg_avm1_library_bind((*m).library, (*m).vm) {
                flash_movie_dispose(m);
                return;
            }
            let st = as_state_mut((*d).flash_state);
            (*m).next = (*st).movies;
            (*st).movies = m;
            let root = flash_new(m, ptr::null_mut(), ptr::null(), 0, c"".as_ptr(), 0, false);
            if root.is_null() {
                return;
            }
            (*root).playing = !(*d).sprites[channel as usize].film_paused;
            let globals = dg_avm1_globals((*m).vm);
            dg_avm1_own_set((*m).vm, globals, c"_root".as_ptr(), (*root).roots[ROOT_OBJECT]);
            dg_avm1_own_set(
                (*m).vm,
                globals,
                c"_level0".as_ptr(),
                (*root).roots[ROOT_OBJECT],
            );
            flash_enter(root, 0, true);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_advance(
    d: *mut dg_runtime_t,
    sprite: c_uint,
    target_root_frame: c_uint,
) -> bool {
    unsafe {
        let root = as_inst_mut(dg_flash_root(d, sprite));
        if root.is_null() {
            return false;
        }
        let m = (*root).movie;
        let revision = (*d).visual_revision;
        if !flash_run(m, 100_000) {
            return false;
        }
        if (*m).busy || (*m).queue_count != 0 {
            return false;
        }
        let serial = (*as_state_mut((*(*m).director).flash_state)).serial;
        // Each pre-existing child advances independently. Newly placed children
        // show their first frame for this opportunity instead of skipping it.
        let mut i = (*m).instances;
        while !i.is_null() {
            if (*i).alive && i != root && (*i).id <= serial {
                flash_actions(i, 0, 2);
                dg_avm1_library_event(
                    (*m).library,
                    (*i).roots[ROOT_OBJECT],
                    c"onEnterFrame".as_ptr(),
                    0,
                    ptr::null(),
                );
                if (*i).playing && !(*i).clip.is_null() && (*(*i).clip).frame_count > 1 {
                    flash_enter(i, (*i).frame + 1, true);
                }
            }
            i = (*i).next;
        }
        flash_actions(root, 0, 2);
        dg_avm1_library_event(
            (*m).library,
            (*root).roots[ROOT_OBJECT],
            c"onEnterFrame".as_ptr(),
            0,
            ptr::null(),
        );
        let steps = if target_root_frame >= (*root).frame {
            target_root_frame - (*root).frame
        } else {
            1
        };
        if steps > 4096 {
            lv_fail(
                (*d).values,
                c"Flash stream frame catch-up exceeded budget".as_ptr(),
            );
            return false;
        }
        for _ in 0..steps {
            if !(*root).playing || (*(*d).values).failed {
                break;
            }
            let mut looping = (*(*m).member).film_loop != 0;
            for k in 0..(*d).loop_count as usize {
                if (*d).loop_members[k] == (*(*m).member).id {
                    looping = (*d).loop_values[k];
                }
            }
            if !looping && (*root).frame + 1 >= c_uint::from((*(*root).clip).frame_count) {
                dg_flash_play(d, sprite, false);
                break;
            }
            flash_enter(root, (*root).frame + 1, true);
            if !flash_run(m, 100_000) {
                break;
            }
            if (*m).busy || (*m).queue_count != 0 {
                break;
            }
        }
        flash_run(m, 100_000);
        revision != (*d).visual_revision
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_service(
    d: *mut dg_runtime_t,
    instruction_budget: c_uint,
) -> bool {
    unsafe {
        dg_flash_sync(d);
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut m = (*state).movies;
            while !m.is_null() && !(*(*d).values).failed {
                if !flash_run(m, instruction_budget) {
                    return false;
                }
                if (*m).pending_enter && !(*m).busy && (*m).queue_count == 0 {
                    let frame = (*m).pending_frame;
                    (*m).pending_enter = false;
                    flash_enter((*m).root, frame, true);
                }
                if (*m).last_tick != (*d).ticks {
                    (*m).last_tick = (*d).ticks;
                    dg_avm1_library_service((*m).library, u64::from((*d).ticks) * 1000 / 60);
                }
                flash_collect(m);
                m = (*m).next;
            }
        }
        !(*(*d).values).failed
    }
}

unsafe fn flash_layer_live(parent: *mut FlashInstance, p: *const dg_film_layer_t) -> bool {
    unsafe {
        if (*p).clip_id == 0
            && (*p).button_id == 0
            && (*p).field_id == 0
            && ((*p).name.is_null() || *(*p).name == 0)
        {
            return true;
        }
        !dg_flash_child(to_abi_inst(parent), c_uint::from((*p).channel)).is_null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_layer_count(parent: *mut dg_flash_instance_t) -> c_uint {
    unsafe {
        let parent = as_inst_mut(parent);
        if parent.is_null() || !(*parent).alive {
            return 0;
        }
        let frame = flash_frame(parent);
        let mut count: c_uint = 0;
        if !frame.is_null() {
            for n in 0..usize::from((*frame).count) {
                if flash_layer_live(parent, (*frame).layers.add(n)) {
                    count += 1;
                }
            }
        }
        let mut i = (*(*parent).movie).instances;
        while !i.is_null() {
            if (*i).alive && (*i).dynamic && (*i).parent == parent {
                let mut replaced = false;
                if !frame.is_null() {
                    for n in 0..usize::from((*frame).count) {
                        if c_uint::from((*(*frame).layers.add(n)).channel) == (*i).depth {
                            replaced = true;
                        }
                    }
                }
                if !replaced {
                    count += 1;
                }
            }
            i = (*i).next;
        }
        count
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_layer_at(
    parent: *mut dg_flash_instance_t,
    index: c_uint,
    out: *mut dg_flash_layer_view_t,
) -> bool {
    unsafe {
        let parent = as_inst_mut(parent);
        if parent.is_null() || !(*parent).alive {
            return false;
        }
        let frame = flash_frame(parent);
        let mut previous: c_uint = 0;
        let mut first = true;
        for at in 0..=index {
            let mut best: c_uint = u32::MAX;
            let mut layer: *const dg_film_layer_t = ptr::null();
            let mut instance: *mut FlashInstance = ptr::null_mut();
            if !frame.is_null() {
                for n in 0..usize::from((*frame).count) {
                    let p = (*frame).layers.add(n);
                    if !flash_layer_live(parent, p) {
                        continue;
                    }
                    let ch = c_uint::from((*p).channel);
                    if (first || ch > previous) && ch < best {
                        best = ch;
                        layer = p;
                        instance = as_inst_mut(dg_flash_child(to_abi_inst(parent), best));
                    }
                }
            }
            let mut i = (*(*parent).movie).instances;
            while !i.is_null() {
                if (*i).alive
                    && (*i).dynamic
                    && (*i).parent == parent
                    && (first || (*i).depth > previous)
                    && (*i).depth <= best
                {
                    best = (*i).depth;
                    instance = i;
                    layer = ptr::null();
                }
                i = (*i).next;
            }
            if best == u32::MAX {
                return false;
            }
            if at == index {
                *out = dg_flash_layer_view_t {
                    layer,
                    instance: to_abi_inst(instance),
                    depth: best,
                };
                return true;
            }
            first = false;
            previous = best;
        }
        false
    }
}

unsafe fn flash_definition_hit(
    m: *mut FlashMovie,
    frame: *const dg_film_frame_t,
    x: f32,
    y: f32,
    nesting: c_uint,
    geometric: bool,
) -> bool {
    unsafe {
        if frame.is_null() || nesting >= 32 {
            return false;
        }
        for n in (0..usize::from((*frame).count)).rev() {
            let p = (*frame).layers.add(n);
            let mut px = x;
            let mut py = y;
            let mut matrix: [f32; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
            if (*p).affine {
                for k in 0..6 {
                    matrix[k] = (*p).matrix[k] as f32 / 65536.0;
                }
            }
            if !flash_inverse(&matrix, &mut px, &mut py) {
                continue;
            }
            let mut hit = false;
            if !(*p).asset.is_null()
                && *(*p).asset != 0
                && (*p).value.width != 0
                && (*p).value.height != 0
            {
                let u = (px - f32::from((*p).value.x)) / f32::from((*p).value.width);
                let v = (py - f32::from((*p).value.y)) / f32::from((*p).value.height);
                if (0.0..1.0).contains(&u) && (0.0..1.0).contains(&v) {
                    let mut member: dg_member_t = zeroed();
                    member.type_ = 1;
                    member.asset = if geometric { (*p).mask_asset } else { (*p).asset };
                    member.width = (*p).value.width as u16;
                    member.height = (*p).value.height as u16;
                    if geometric && (member.asset.is_null() || *member.asset == 0) {
                        lv_fail(
                            (*(*m).director).values,
                            c"Flash geometric mask hit asset is missing".as_ptr(),
                        );
                        return false;
                    }
                    hit = match (*(*m).director).platform.hit {
                        None => true,
                        Some(hit_fn) => hit_fn(
                            (*(*m).director).context,
                            &raw const member,
                            8,
                            (u * f32::from(member.width)) as c_int,
                            (v * f32::from(member.height)) as c_int,
                        ),
                    };
                }
            } else if (*p).clip_id != 0 {
                let clip = flash_clip((*m).member, c_uint::from((*p).clip_id));
                if !clip.is_null() && !(*clip).frames.is_null() {
                    hit = flash_definition_hit(m, (*clip).frames, px, py, nesting + 1, geometric);
                }
            } else if (*p).button_id != 0 {
                let button = flash_button((*m).member, c_uint::from((*p).button_id));
                if !button.is_null() {
                    hit = flash_definition_hit(
                        m,
                        &raw const (*button).states[3],
                        px,
                        py,
                        nesting + 1,
                        geometric,
                    );
                }
            }
            if hit {
                for mask in 0..n {
                    let mask_layer = (*frame).layers.add(mask);
                    if (*mask_layer).clip_depth >= (*p).channel && (*mask_layer).clip_depth != 0 {
                        let mut coverage = *mask_layer;
                        coverage.clip_depth = 0;
                        let single = dg_film_frame_t {
                            count: 1,
                            layers: &raw const coverage,
                        };
                        if !flash_definition_hit(m, &raw const single, x, y, nesting + 1, true) {
                            hit = false;
                            break;
                        }
                    }
                }
                if hit && (*p).clip_depth == 0 {
                    return true;
                }
            }
        }
        false
    }
}

unsafe fn flash_graphics_hit(i: *mut FlashInstance, x: f32, y: f32, geometric: bool) -> bool {
    unsafe {
        for p in 0..(*i).path_count as usize {
            let path = (*i).paths.add(p);
            let points = (*i).points.add((*path).first as usize);
            let count = (*path).count as usize;
            if (*path).filled && count >= 3 {
                let mut inside = false;
                let mut previous = count - 1;
                for n in 0..count {
                    let ax = (*points.add(n)).x;
                    let ay = (*points.add(n)).y;
                    let bx = (*points.add(previous)).x;
                    let by = (*points.add(previous)).y;
                    if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
                        inside = !inside;
                    }
                    previous = n;
                }
                if inside {
                    return true;
                }
            }
            if (*path).stroked && !geometric {
                for n in 1..count {
                    let ax = (*points.add(n - 1)).x;
                    let ay = (*points.add(n - 1)).y;
                    let dx = (*points.add(n)).x - ax;
                    let dy = (*points.add(n)).y - ay;
                    let length = dx * dx + dy * dy;
                    let t = if length != 0.0 {
                        ((x - ax) * dx + (y - ay) * dy) / length
                    } else {
                        0.0
                    };
                    let t = t.min(1.0).max(0.0);
                    let xx = x - ax - t * dx;
                    let yy = y - ay - t * dy;
                    let radius = (*path).line_width.max(1.0) / 2.0;
                    if xx * xx + yy * yy <= radius * radius {
                        return true;
                    }
                }
            }
        }
        false
    }
}

unsafe fn flash_layer_hit(
    parent: *mut FlashInstance,
    layer: *const dg_flash_layer_view_t,
    mut x: f32,
    mut y: f32,
    nesting: c_uint,
    geometric: bool,
) -> bool {
    unsafe {
        if !(*layer).instance.is_null() {
            let inst = as_inst_mut((*layer).instance);
            if !flash_inverse(&(*inst).matrix, &mut x, &mut y) {
                return false;
            }
            return flash_display_hit(inst, x, y, nesting + 1, geometric);
        }
        if (*layer).layer.is_null() {
            return false;
        }
        let mut p = *(*layer).layer;
        p.clip_depth = 0;
        let frame = dg_film_frame_t {
            count: 1,
            layers: &raw const p,
        };
        flash_definition_hit((*parent).movie, &raw const frame, x, y, nesting + 1, geometric)
    }
}

unsafe fn flash_masks_hit(
    parent: *mut FlashInstance,
    depth: c_uint,
    x: f32,
    y: f32,
    nesting: c_uint,
) -> bool {
    unsafe {
        let count = dg_flash_layer_count(to_abi_inst(parent));
        for n in 0..count {
            let mut mask: dg_flash_layer_view_t = zeroed();
            if !dg_flash_layer_at(to_abi_inst(parent), n, &raw mut mask) {
                continue;
            }
            if !mask.layer.is_null()
                && (*mask.layer).clip_depth != 0
                && mask.depth < depth
                && c_uint::from((*mask.layer).clip_depth) >= depth
                && !flash_layer_hit(parent, &raw const mask, x, y, nesting + 1, true)
            {
                return false;
            }
        }
        true
    }
}

unsafe fn flash_display_hit(
    i: *mut FlashInstance,
    x: f32,
    y: f32,
    nesting: c_uint,
    geometric: bool,
) -> bool {
    unsafe {
        if i.is_null() || !(*i).alive || nesting >= 32 {
            return false;
        }
        if !(*i).field.is_null()
            && geometric
            && !dg_avm1_truth(
                (*(*i).movie).vm,
                dg_avm1_get((*(*i).movie).vm, (*i).roots[ROOT_OBJECT], c"embedFonts".as_ptr()),
            )
        {
            return false;
        }
        if !(*i).field.is_null() && geometric {
            if x < (*i).bounds[0]
                || y < (*i).bounds[1]
                || x >= (*i).bounds[0] + (*i).bounds[2]
                || y >= (*i).bounds[1] + (*i).bounds[3]
            {
                return false;
            }
            let d = (*(*i).movie).director;
            let Some(field_hit) = (*d).platform.flash_field_hit else {
                lv_fail(
                    (*d).values,
                    c"Flash embedded-text mask hit provider unavailable".as_ptr(),
                );
                return false;
            };
            return field_hit((*d).context, d, to_abi_inst(i), x, y);
        }
        if !(*i).field.is_null() {
            return x >= (*i).bounds[0]
                && y >= (*i).bounds[1]
                && x < (*i).bounds[0] + (*i).bounds[2]
                && y < (*i).bounds[1] + (*i).bounds[3];
        }
        if !(*i).placement.is_null() && !(*(*i).placement).asset.is_null() {
            let mut p = *(*i).placement;
            p.affine = false;
            p.clip_depth = 0;
            let frame = dg_film_frame_t {
                count: 1,
                layers: &raw const p,
            };
            if flash_definition_hit((*i).movie, &raw const frame, x, y, nesting + 1, geometric) {
                return true;
            }
        }
        if flash_graphics_hit(i, x, y, geometric) {
            return true;
        }
        let count = dg_flash_layer_count(to_abi_inst(i));
        for n in (0..count).rev() {
            let mut layer: dg_flash_layer_view_t = zeroed();
            if !dg_flash_layer_at(to_abi_inst(i), n, &raw mut layer)
                || (!layer.layer.is_null() && (*layer.layer).clip_depth != 0)
            {
                continue;
            }
            if flash_layer_hit(i, &raw const layer, x, y, nesting + 1, geometric)
                && flash_masks_hit(i, layer.depth, x, y, nesting + 1)
            {
                return true;
            }
        }
        false
    }
}

unsafe fn flash_pointer_target(
    parent: *mut FlashInstance,
    x: f32,
    y: f32,
    nesting: c_uint,
) -> *mut FlashInstance {
    unsafe {
        if parent.is_null() || !(*parent).alive || !(*parent).visible || nesting >= 32 {
            return ptr::null_mut();
        }
        let count = dg_flash_layer_count(to_abi_inst(parent));
        for n in (0..count).rev() {
            let mut layer: dg_flash_layer_view_t = zeroed();
            if !dg_flash_layer_at(to_abi_inst(parent), n, &raw mut layer) || layer.instance.is_null()
            {
                continue;
            }
            let child = as_inst_mut(layer.instance);
            if !(*child).alive
                || !(*child).visible
                || (!layer.layer.is_null() && (*layer.layer).clip_depth != 0)
            {
                continue;
            }
            if !flash_masks_hit(parent, layer.depth, x, y, nesting + 1) {
                continue;
            }
            let mut xx = x;
            let mut yy = y;
            if !flash_inverse(&(*child).matrix, &mut xx, &mut yy) {
                continue;
            }
            if !(*child).button.is_null() {
                if flash_definition_hit(
                    (*child).movie,
                    &raw const (*(*child).button).states[3],
                    xx,
                    yy,
                    0,
                    false,
                ) {
                    return child;
                }
            } else {
                let hit = flash_pointer_target(child, xx, yy, nesting + 1);
                if !hit.is_null() {
                    return hit;
                }
                let vm = (*(*child).movie).vm;
                let press = dg_avm1_get(vm, (*child).roots[ROOT_OBJECT], c"onPress".as_ptr());
                let enabled = dg_avm1_get(vm, (*child).roots[ROOT_OBJECT], c"enabled".as_ptr());
                if (enabled == 0 || dg_avm1_truth(vm, enabled))
                    && dg_avm1_callable(vm, press)
                    && flash_display_hit(child, xx, yy, 0, false)
                {
                    return child;
                }
            }
        }
        ptr::null_mut()
    }
}

unsafe fn flash_button_event(
    i: *mut FlashInstance,
    condition: c_uint,
    callback: &'static core::ffi::CStr,
    state: c_uint,
) {
    unsafe {
        if i.is_null() || !(*i).alive {
            return;
        }
        if !(*i).button.is_null() {
            if (*i).frame != state {
                (*i).frame = state;
                flash_sync_children(i);
                flash_changed(i);
            }
            let target = if !(*i).parent.is_null() { (*i).parent } else { i };
            for n in 0..usize::from((*(*i).button).action_count) {
                let a = (*(*i).button).actions.add(n);
                if ((*a).event & condition) != 0 {
                    flash_queue(target, a);
                }
            }
        }
        let clip_event: u32 = match callback.to_bytes() {
            b"onPress" => 0x400,
            b"onRelease" => 0x800,
            b"onReleaseOutside" => 0x1000,
            b"onRollOver" => 0x2000,
            b"onRollOut" => 0x4000,
            b"onDragOver" => 0x8000,
            _ => 0x10000,
        };
        flash_actions(i, 0, clip_event);
        dg_avm1_library_event(
            (*(*i).movie).library,
            (*i).roots[ROOT_OBJECT],
            callback.as_ptr(),
            0,
            ptr::null(),
        );
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_pointer(
    d: *mut dg_runtime_t,
    stage_x: c_int,
    stage_y: c_int,
    down: bool,
) {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if state.is_null() {
            return;
        }
        let channel = dg_hit(d, stage_x, stage_y);
        let mut m = (*state).movies;
        while !m.is_null() && !(*(*d).values).failed {
            let sprite = &(*d).sprites[(*m).sprite as usize];
            let mut quad = [0.0f32; 8];
            let mut u: f32 = 0.0;
            let mut v: f32 = 0.0;
            dg_sprite_quad(d, sprite, quad.as_mut_ptr());
            let inside = dg_quad_uv(
                quad.as_ptr(),
                stage_x as f32 + 0.5,
                stage_y as f32 + 0.5,
                &raw mut u,
                &raw mut v,
            );
            // Extend the affine map outside the root for drag/release capture.
            if !inside {
                let matrix: [f32; 6] = [
                    quad[2] - quad[0],
                    quad[3] - quad[1],
                    quad[6] - quad[0],
                    quad[7] - quad[1],
                    quad[0],
                    quad[1],
                ];
                u = stage_x as f32 + 0.5;
                v = stage_y as f32 + 0.5;
                flash_inverse(&matrix, &mut u, &mut v);
            }
            if sprite.custom_quad {
                if sprite.flip_h {
                    u = 1.0 - u;
                }
                if sprite.flip_v {
                    v = 1.0 - v;
                }
            }
            let x = u * f32::from((*(*m).member).width);
            let y = v * f32::from((*(*m).member).height);
            let moved = x != (*m).mouse_x || y != (*m).mouse_y;
            let press = down && !(*m).mouse_down;
            let release = !down && (*m).mouse_down;
            (*m).mouse_x = x;
            (*m).mouse_y = y;
            (*m).mouse_down = down;
            dg_avm1_library_pointer((*m).library, x as c_int, y as c_int, if down { 1 } else { 0 });
            let mut i = (*m).instances;
            while !i.is_null() {
                if (*i).alive {
                    if moved {
                        flash_actions(i, 0, 8);
                        dg_avm1_library_event(
                            (*m).library,
                            (*i).roots[ROOT_OBJECT],
                            c"onMouseMove".as_ptr(),
                            0,
                            ptr::null(),
                        );
                    }
                    if press {
                        flash_actions(i, 0, 16);
                        dg_avm1_library_event(
                            (*m).library,
                            (*i).roots[ROOT_OBJECT],
                            c"onMouseDown".as_ptr(),
                            0,
                            ptr::null(),
                        );
                    }
                    if release {
                        flash_actions(i, 0, 32);
                        dg_avm1_library_event(
                            (*m).library,
                            (*i).roots[ROOT_OBJECT],
                            c"onMouseUp".as_ptr(),
                            0,
                            ptr::null(),
                        );
                    }
                }
                i = (*i).next;
            }
            if !(*m).drag.is_null() && (*(*m).drag).alive {
                let mut dx = x;
                let mut dy = y;
                if !(*(*m).drag).parent.is_null() {
                    flash_point_local((*(*m).drag).parent, &mut dx, &mut dy);
                }
                dx += (*m).drag_dx;
                dy += (*m).drag_dy;
                if (*m).drag_bounded {
                    dx = dx.min((*m).drag_bounds[2]).max((*m).drag_bounds[0]);
                    dy = dy.min((*m).drag_bounds[3]).max((*m).drag_bounds[1]);
                }
                (*(*m).drag).matrix[4] = dx;
                (*(*m).drag).matrix[5] = dy;
                (*(*m).drag).overridden |= 3;
                flash_changed((*m).drag);
            }
            let hover = if inside && channel == (*m).sprite {
                flash_pointer_target((*m).root, x, y, 0)
            } else {
                ptr::null_mut()
            };
            if hover != (*m).hover {
                if !(*m).hover.is_null() {
                    flash_button_event(
                        (*m).hover,
                        if down { 16 } else { 2 },
                        if down { c"onDragOut" } else { c"onRollOut" },
                        0,
                    );
                }
                if !hover.is_null() {
                    flash_button_event(
                        hover,
                        if down { 32 } else { 1 },
                        if down { c"onDragOver" } else { c"onRollOver" },
                        if down { 2 } else { 1 },
                    );
                }
                (*m).hover = hover;
            }
            if press && !hover.is_null() {
                (*m).pressed = hover;
                flash_button_event(hover, 4, c"onPress", 2);
            }
            if release && !(*m).pressed.is_null() {
                let over = hover == (*m).pressed;
                flash_button_event(
                    (*m).pressed,
                    if over { 8 } else { 64 },
                    if over {
                        c"onRelease"
                    } else {
                        c"onReleaseOutside"
                    },
                    if over { 1 } else { 0 },
                );
                (*m).pressed = ptr::null_mut();
            }
            m = (*m).next;
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_key(
    d: *mut dg_runtime_t,
    mac_code: c_uint,
    character: c_uint,
    down: bool,
) {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if state.is_null() {
            return;
        }
        let mut key = match mac_code {
            123 => 37,
            124 => 39,
            125 => 40,
            126 => 38,
            36 => 13,
            48 => 9,
            49 => 32,
            51 => 8,
            53 => 27,
            56 | 60 => 16,
            59 | 62 => 17,
            58 | 61 => 18,
            _ => character,
        };
        if (b'a' as c_uint..=b'z' as c_uint).contains(&key) {
            key -= 32;
        }
        let mut m = (*state).movies;
        while !m.is_null() && !(*(*d).values).failed {
            dg_avm1_library_key((*m).library, key, character, down);
            let mut i = (*m).instances;
            while !i.is_null() {
                if (*i).alive {
                    flash_actions(i, 0, if down { 64 } else { 128 });
                    dg_avm1_library_event(
                        (*m).library,
                        (*i).roots[ROOT_OBJECT],
                        if down {
                            c"onKeyDown".as_ptr()
                        } else {
                            c"onKeyUp".as_ptr()
                        },
                        0,
                        ptr::null(),
                    );
                    if down && !(*i).placement.is_null() {
                        for n in 0..usize::from((*(*i).placement).action_count) {
                            let a = (*(*i).placement).actions.add(n);
                            if ((*a).event & 0x20000) != 0 && c_uint::from((*a).key) == character {
                                flash_queue(i, a);
                            }
                        }
                    }
                    if down && !(*i).button.is_null() {
                        let target = if !(*i).parent.is_null() { (*i).parent } else { i };
                        for n in 0..usize::from((*(*i).button).action_count) {
                            let a = (*(*i).button).actions.add(n);
                            if (((*a).event >> 9) & 127) == character && character != 0 {
                                flash_queue(target, a);
                            }
                        }
                    }
                }
                i = (*i).next;
            }
            m = (*m).next;
        }
    }
}

unsafe fn flash_voice_active(m: *mut FlashMovie, voice: *mut FlashVoice) -> bool {
    unsafe {
        let v = &raw mut (*voice).value;
        if !(*v).playing || (*v).sound.is_null() {
            return false;
        }
        (*v).position = u64::from((*(*m).director).ticks.wrapping_sub((*voice).tick))
            * u64::from((*(*v).sound).rate)
            / 60;
        let duration = u64::from((*v).end_sample - (*v).start_sample) * u64::from((*v).loops);
        if (*v).position >= duration {
            (*v).playing = false;
            return false;
        }
        true
    }
}

unsafe fn flash_sound_events(i: *mut FlashInstance, frame: c_uint) {
    unsafe {
        if (*i).clip.is_null() {
            return;
        }
        let m = (*i).movie;
        for n in 0..usize::from((*(*i).clip).sound_event_count) {
            let event = (*(*i).clip).sound_events.add(n);
            if c_uint::from((*event).frame) != frame {
                continue;
            }
            let mut sound: *const dg_flash_sound_t = ptr::null();
            for k in 0..usize::from((*(*m).member).flash_sound_count) {
                let candidate = (*(*m).member).flash_sounds.add(k);
                if (*candidate).id == (*event).sound {
                    sound = candidate;
                }
            }
            if sound.is_null()
                || (*sound).asset.is_null()
                || *(*sound).asset == 0
                || (*sound).rate == 0
            {
                lv_fail(
                    (*(*m).director).values,
                    c"Flash event sound definition missing".as_ptr(),
                );
                return;
            }
            let mut exists = false;
            let mut free_slot = FLASH_VOICE_LIMIT;
            for k in 0..FLASH_VOICE_LIMIT {
                let mut active = flash_voice_active(m, &raw mut (*m).voices[k]);
                if active && (*m).voices[k].value.sound == sound {
                    exists = true;
                    if ((*event).flags & 32) != 0 {
                        (*m).voices[k].value.playing = false;
                        active = false;
                    }
                }
                if !active && free_slot == FLASH_VOICE_LIMIT {
                    free_slot = k;
                }
            }
            if ((*event).flags & 32) != 0 || (((*event).flags & 16) != 0 && exists) {
                continue;
            }
            let start = if ((*event).flags & 1) != 0 {
                (*event).in_point
            } else {
                0
            };
            let mut end = if ((*event).flags & 2) != 0 {
                u64::from((*event).out_point) + 1
            } else {
                u64::from((*sound).samples)
            };
            if end > u64::from((*sound).samples) {
                end = u64::from((*sound).samples);
            }
            let loops: u16 = if ((*event).flags & 4) != 0 {
                (*event).loops
            } else {
                1
            };
            if u64::from(start) >= end || loops == 0 {
                continue;
            }
            let serial = FLASH_VOICE_SERIAL.load(Ordering::Relaxed);
            if free_slot == FLASH_VOICE_LIMIT || serial == u32::MAX {
                lv_fail(
                    (*(*m).director).values,
                    c"Flash event audio voice capacity".as_ptr(),
                );
                return;
            }
            let next_serial = serial + 1;
            FLASH_VOICE_SERIAL.store(next_serial, Ordering::Relaxed);
            (*m).voices[free_slot] = FlashVoice {
                tick: (*(*m).director).ticks,
                value: dg_flash_audio_t {
                    id: next_serial,
                    sprite: (*m).sprite,
                    sound,
                    event,
                    start_sample: start,
                    end_sample: end as u32,
                    loops,
                    position: 0,
                    gain: 1.0,
                    playing: true,
                    paused: false,
                },
            };
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_audio_count(d: *mut dg_runtime_t) -> c_uint {
    unsafe {
        let mut count: c_uint = 0;
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut m = (*state).movies;
            while !m.is_null() {
                for n in 0..FLASH_VOICE_LIMIT {
                    if flash_voice_active(m, &raw mut (*m).voices[n]) {
                        count += 1;
                    }
                }
                m = (*m).next;
            }
        }
        count
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_audio_at(
    d: *mut dg_runtime_t,
    mut index: c_uint,
    out: *mut dg_flash_audio_t,
) -> bool {
    unsafe {
        let state = as_state_mut((*d).flash_state);
        if !state.is_null() {
            let mut m = (*state).movies;
            while !m.is_null() {
                for n in 0..FLASH_VOICE_LIMIT {
                    if flash_voice_active(m, &raw mut (*m).voices[n]) {
                        if index == 0 {
                            *out = (*m).voices[n].value;
                            return true;
                        }
                        index -= 1;
                    }
                }
                m = (*m).next;
            }
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_graphics(
    i: *mut dg_flash_instance_t,
    paths: *mut *const dg_flash_path_t,
    points: *mut *const dg_flash_point_t,
) -> c_uint {
    unsafe {
        let i = as_inst_mut(i);
        if i.is_null() || !(*i).alive {
            *paths = ptr::null();
            *points = ptr::null();
            return 0;
        }
        *paths = (*i).paths;
        *points = (*i).points;
        (*i).path_count
    }
}

unsafe fn flash_draw_color(vm: *mut dg_avm1_t, color: lv_t, alpha: lv_t) -> u32 {
    unsafe {
        let rgb = (dg_avm1_number(vm, color) as i64 as u32) & 0x00ff_ffff;
        let mut a = if lv_type(alpha) == LV_VOID {
            100.0
        } else {
            dg_avm1_number(vm, alpha)
        };
        if !a.is_finite() {
            a = 0.0;
        }
        let coverage = (a.min(100.0).max(0.0) * 255.0 / 100.0) as u32;
        ((rgb >> 16) & 255) | (rgb & 0xff00) | ((rgb & 255) << 16) | (coverage << 24)
    }
}

unsafe fn flash_draw_point(i: *mut FlashInstance, x: f32, y: f32) -> bool {
    unsafe {
        if !x.is_finite() || !y.is_finite() || x.abs() > 1_000_000.0 || y.abs() > 1_000_000.0 {
            lv_fail(
                (*(*(*i).movie).director).values,
                c"invalid Flash drawing coordinate".as_ptr(),
            );
            return false;
        }
        if (*i).point_count == (*i).point_capacity {
            let capacity = if (*i).point_capacity != 0 {
                (*i).point_capacity * 2
            } else {
                16
            };
            if capacity > 8192 {
                lv_fail(
                    (*(*(*i).movie).director).values,
                    c"Flash drawing point capacity".as_ptr(),
                );
                return false;
            }
            let points = c_realloc(
                (*i).points as *mut u8,
                capacity as usize * size_of::<dg_flash_point_t>(),
            ) as *mut dg_flash_point_t;
            if points.is_null() {
                lv_fail(
                    (*(*(*i).movie).director).values,
                    c"Flash drawing point allocation".as_ptr(),
                );
                return false;
            }
            (*i).points = points;
            (*i).point_capacity = capacity;
        }
        *(*i).points.add((*i).point_count as usize) = dg_flash_point_t { x, y };
        (*i).point_count += 1;
        (*(*i).paths.add((*i).path_count as usize - 1)).count += 1;
        (*i).pen_x = x;
        (*i).pen_y = y;
        flash_changed(i);
        true
    }
}

unsafe fn flash_draw_path(i: *mut FlashInstance, x: f32, y: f32) -> bool {
    unsafe {
        if (*i).path_count == (*i).path_capacity {
            let capacity = if (*i).path_capacity != 0 {
                (*i).path_capacity * 2
            } else {
                8
            };
            if capacity > 1024 {
                lv_fail(
                    (*(*(*i).movie).director).values,
                    c"Flash drawing path capacity".as_ptr(),
                );
                return false;
            }
            let paths = c_realloc(
                (*i).paths as *mut u8,
                capacity as usize * size_of::<dg_flash_path_t>(),
            ) as *mut dg_flash_path_t;
            if paths.is_null() {
                lv_fail(
                    (*(*(*i).movie).director).values,
                    c"Flash drawing path allocation".as_ptr(),
                );
                return false;
            }
            (*i).paths = paths;
            (*i).path_capacity = capacity;
        }
        let slot = (*i).paths.add((*i).path_count as usize);
        *slot = (*i).pen;
        (*slot).first = (*i).point_count;
        (*slot).count = 0;
        (*i).path_count += 1;
        (*i).path_open = true;
        flash_draw_point(i, x, y)
    }
}

unsafe fn flash_drawing(
    i: *mut FlashInstance,
    method: &[u8],
    argc: c_uint,
    argv: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let vm = (*(*i).movie).vm;
        *out = 0;
        if method == b"lineStyle" {
            (*i).pen.stroked = argc > 0;
            (*i).path_open = false;
            if argc != 0 {
                let width = dg_avm1_number(vm, *argv);
                if !width.is_finite() || !(0.0..=255.0).contains(&width) {
                    lv_fail(
                        (*(*(*i).movie).director).values,
                        c"Flash line width out of range".as_ptr(),
                    );
                    return true;
                }
                (*i).pen.line_width = width as f32;
                (*i).pen.line = flash_draw_color(
                    vm,
                    if argc > 1 { *argv.add(1) } else { lv_num(0.0) },
                    if argc > 2 { *argv.add(2) } else { 0 },
                );
            }
            return true;
        }
        if method == b"beginFill" {
            (*i).pen.filled = argc > 0;
            (*i).path_open = false;
            if argc != 0 {
                (*i).pen.fill =
                    flash_draw_color(vm, *argv, if argc > 1 { *argv.add(1) } else { 0 });
            }
            return true;
        }
        if method == b"endFill" {
            (*i).pen.filled = false;
            (*i).path_open = false;
            return true;
        }
        if method == b"moveTo" {
            if argc >= 2 {
                flash_draw_path(
                    i,
                    dg_avm1_number(vm, *argv) as f32,
                    dg_avm1_number(vm, *argv.add(1)) as f32,
                );
            }
            return true;
        }
        if method == b"lineTo" {
            if argc >= 2 {
                if !(*i).path_open && !flash_draw_path(i, (*i).pen_x, (*i).pen_y) {
                    return true;
                }
                flash_draw_point(
                    i,
                    dg_avm1_number(vm, *argv) as f32,
                    dg_avm1_number(vm, *argv.add(1)) as f32,
                );
            }
            return true;
        }
        if method == b"clear" {
            (*i).path_count = 0;
            (*i).point_count = 0;
            (*i).path_open = false;
            (*i).pen = zeroed();
            (*i).pen_x = 0.0;
            (*i).pen_y = 0.0;
            flash_changed(i);
            return true;
        }
        false
    }
}

// Director's Flash Normal/Fixed/Lock-Step controls, independent instance
// clocks, and the stream-audio bridge. Rate values use 16.16 frames/second.

unsafe fn flash_setting(d: *mut dg_runtime_t, m: *const dg_member_t, create: bool) -> c_uint {
    unsafe {
        let mut n: c_uint = 0;
        while n < (*d).flash_playback_count && (*d).flash_playback[n as usize].member != (*m).id {
            n += 1;
        }
        if n == (*d).flash_playback_count && create {
            if n == DG_FIELDS {
                dg_error(
                    d,
                    c"Flash playback settings capacity".as_ptr(),
                    if !(*m).name.is_null() {
                        (*m).name
                    } else {
                        c"".as_ptr()
                    },
                );
                return DG_FIELDS;
            }
            let slot = &mut (*d).flash_playback[n as usize];
            slot.member = (*m).id;
            slot.mode = (*m).flash_playback_mode;
            slot.fixed_rate = (*m).flash_fixed_rate;
            slot.paused = ((*m).video_flags & 256) != 0;
            (*d).flash_playback_count += 1;
        }
        n
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_initial_paused(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
) -> bool {
    unsafe {
        let n = flash_setting(d, m, false);
        if n < (*d).flash_playback_count {
            (*d).flash_playback[n as usize].paused
        } else {
            ((*m).video_flags & 256) != 0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_rate(
    d: *mut dg_runtime_t,
    m: *const dg_member_t,
    s: *const dg_sprite_t,
    mode_out: *mut c_uint,
) -> u32 {
    unsafe {
        let mut mode = c_uint::from((*m).flash_playback_mode);
        let mut fixed = (*m).flash_fixed_rate;
        let n = flash_setting(d, m, false);
        if n < (*d).flash_playback_count {
            mode = c_uint::from((*d).flash_playback[n as usize].mode);
            fixed = (*d).flash_playback[n as usize].fixed_rate;
        }
        if !s.is_null() {
            if ((*s).flash_settings & 1) != 0 {
                mode = c_uint::from((*s).flash_mode);
            }
            if ((*s).flash_settings & 2) != 0 {
                fixed = (*s).flash_fixed_rate;
            }
        }
        if !mode_out.is_null() {
            *mode_out = mode;
        }
        // Source-free legacy models without intrinsic-rate metadata keep their
        // established lock-step behavior. Converted Flash always supplies a rate.
        if mode == 2 || (*m).flash_rate == 0 {
            0
        } else if mode == 1 {
            fixed
        } else {
            (*m).flash_rate
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_playback_property(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: *mut lv_t,
    write: bool,
) -> bool {
    unsafe {
        let ln = lv_name_id((*d).values, name);
        if ln != LN_PLAYBACKMODE
            && ln != LN_FIXEDRATE
            && ln != LN_PAUSEDATSTART
            && ln != LN_FRAMERATE
        {
            return false;
        }
        let s = if lv_type(owner) == LV_SPRITE {
            dg_sprite(d, owner)
        } else {
            ptr::null_mut()
        };
        let m = if !s.is_null() {
            dg_member(d, (*s).value.member)
        } else if lv_type(owner) == LV_MEMBER {
            dg_member(d, lv_id(owner) as u32)
        } else {
            ptr::null()
        };
        if m.is_null() || (*m).source_xtra != 1 {
            return false;
        }
        if ln == LN_FRAMERATE {
            if write {
                dg_error(d, c"Flash frameRate is read-only".as_ptr(), name);
            } else {
                *value = lv_num(f64::from((*m).flash_rate) / 65536.0);
            }
            return true;
        }
        let mut mode: c_uint = 0;
        let mut n = flash_setting(d, m, false);
        let _ = dg_flash_rate(d, m, s, &raw mut mode);
        let mut fixed = if n < (*d).flash_playback_count {
            (*d).flash_playback[n as usize].fixed_rate
        } else {
            (*m).flash_fixed_rate
        };
        let mut paused = dg_flash_initial_paused(d, m);
        if !s.is_null() && ((*s).flash_settings & 2) != 0 {
            fixed = (*s).flash_fixed_rate;
        }
        if !write {
            *value = if ln == LN_PAUSEDATSTART {
                lv_num(if paused { 1.0 } else { 0.0 })
            } else if ln == LN_PLAYBACKMODE {
                let sym = if mode == 2 {
                    c"lockStep".as_ptr()
                } else if mode == 1 {
                    c"fixed".as_ptr()
                } else {
                    c"normal".as_ptr()
                };
                lv_symbol((*d).values, sym)
            } else {
                lv_num(f64::from(fixed) / 65536.0)
            };
            return true;
        }
        if ln == LN_PLAYBACKMODE {
            let text = lv_cstr((*d).values, *value);
            if cstr_eq_ci(text, b"normal") {
                mode = 0;
            } else if cstr_eq_ci(text, b"fixed") {
                mode = 1;
            } else if cstr_eq_ci(text, b"lockstep") {
                mode = 2;
            } else {
                dg_error(d, c"invalid Flash playback mode".as_ptr(), text);
                return true;
            }
        } else if ln == LN_FIXEDRATE {
            let number = lv_number((*d).values, *value);
            if !number.is_finite() || number <= 0.0 || number > 999.0 {
                dg_error(d, c"invalid Flash fixed rate".as_ptr(), name);
                return true;
            }
            fixed = (number * 65536.0).round() as i64 as u32;
        } else {
            paused = lv_truth((*d).values, *value);
        }
        if ln == LN_PAUSEDATSTART && !s.is_null() {
            dg_error(d, c"Flash pausedAtStart requires member".as_ptr(), name);
            return true;
        }
        if !s.is_null() {
            if ln == LN_PLAYBACKMODE {
                (*s).flash_mode = mode as u8;
                (*s).flash_settings |= 1;
            } else {
                (*s).flash_fixed_rate = fixed;
                (*s).flash_settings |= 2;
            }
            (*s).flash_phase = if dg_is_flash_audio(m) {
                f64::from(dg_film_pose(m, s))
            } else {
                0.0
            };
        } else {
            n = flash_setting(d, m, true);
            if n == DG_FIELDS {
                return true;
            }
            (*d).flash_playback[n as usize].mode = mode as u8;
            (*d).flash_playback[n as usize].fixed_rate = fixed;
            (*d).flash_playback[n as usize].paused = paused;
            for i in 1..DG_SPRITES as usize {
                if (*d).sprites[i].value.member == (*m).id {
                    let sp = &raw mut (*d).sprites[i];
                    (*sp).flash_phase = if dg_is_flash_audio(m) {
                        f64::from(dg_film_pose(m, sp))
                    } else {
                        0.0
                    };
                }
            }
        }
        true
    }
}

unsafe fn flash_audio_position(
    m: *const dg_member_t,
    frame: c_uint,
    position: &mut f64,
) -> bool {
    unsafe {
        let mut previous = frame;
        while previous != 0 && *(*m).flash_audio_positions.add(previous as usize) == u32::MAX {
            previous -= 1;
        }
        let base = *(*m).flash_audio_positions.add(previous as usize);
        if base == u32::MAX {
            return false;
        }
        // A missing block does not stop a preceding block's audio. Seeking into
        // such a frame advances from its preceding authored sample anchor.
        let est = f64::from(base)
            + f64::from(frame - previous) * f64::from((*m).rate) * 65536.0
                / f64::from((*m).flash_rate);
        *position = f64::from((*m).samples).min(est);
        true
    }
}

unsafe fn flash_audio_sync(d: *mut dg_runtime_t, s: *mut dg_sprite_t, m: *const dg_member_t) {
    unsafe {
        if !dg_is_flash_audio(m) {
            return;
        }
        let frame = dg_film_pose(m, s);
        let mut mode: c_uint = 0;
        let rate = dg_flash_rate(d, m, s, &raw mut mode);
        let mut position: f64 = 0.0;
        let available = flash_audio_position(m, frame, &mut position);
        if (*s).media_frame != frame {
            let time = position * 600.0 / f64::from((*m).rate);
            let tolerance = if (*m).flash_rate != 0 {
                600.0 * 65536.0 / f64::from((*m).flash_rate)
            } else {
                10.0
            };
            if available
                && ((*s).media_frame == u32::MAX
                    || frame != (*s).media_frame.wrapping_add(1)
                    || (time - (*s).video_time).abs() > tolerance)
            {
                (*s).video_time = time;
                (*s).video_serial = (*s).video_serial.wrapping_add(1);
            }
            (*s).media_frame = frame;
        }
        let fps = if rate != 0 {
            f64::from(rate) / 65536.0
        } else if (*d).puppet_tempo != 0 {
            f64::from((*d).puppet_tempo)
        } else {
            f64::from((*d).tempo)
        };
        (*s).video_rate = if (*s).film_paused || !available {
            0.0
        } else {
            fps * 65536.0 / f64::from((*m).flash_rate)
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_tick(
    d: *mut dg_runtime_t,
    s: *mut dg_sprite_t,
    m: *const dg_member_t,
) {
    unsafe {
        let rate = dg_flash_rate(d, m, s, ptr::null_mut());
        let stream = dg_is_flash_audio(m);
        if rate != 0 && (!stream || !(*s).film_paused) {
            (*s).flash_phase += f64::from(rate) / (65536.0 * 60.0);
        }
        if !stream {
            if (*s).flash_phase > 2.0 {
                (*s).flash_phase = ((*s).flash_phase % 1.0) + 1.0;
            }
            return;
        }
        flash_audio_sync(d, s, m);
        if !(*s).film_paused && (*s).video_rate != 0.0 {
            (*s).video_time += 10.0 * (*s).video_rate;
            let dur = dg_media_duration(m);
            if (*s).video_time > dur {
                (*s).video_time = dur;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_seek_sprite(
    d: *mut dg_runtime_t,
    s: *mut dg_sprite_t,
    m: *const dg_member_t,
) {
    unsafe {
        if m.is_null() || (*m).source_xtra != 1 {
            return;
        }
        if (*m).flash_clip_count != 0 {
            let channel = s.offset_from((*d).sprites.as_ptr()) as c_uint;
            dg_flash_seek(d, channel, dg_film_pose(m, s), !(*s).film_paused);
        }
        (*s).flash_phase = if dg_is_flash_audio(m) {
            f64::from(dg_film_pose(m, s))
        } else {
            0.0
        };
        if dg_is_flash_audio(m) {
            (*s).media_frame = u32::MAX;
            flash_audio_sync(d, s, m);
        }
    }
}

// Called at a Director frame opportunity. Streaming sound is the time
// master and may skip displayed poses; modeled Stop actions still run.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_flash_step_sprite(
    d: *mut dg_runtime_t,
    s: *mut dg_sprite_t,
    m: *const dg_member_t,
) -> bool {
    unsafe {
        let rate = dg_flash_rate(d, m, s, ptr::null_mut());
        if rate != 0 && !dg_is_flash_audio(m) {
            if (*s).flash_phase + 1e-9 < 1.0 {
                return false;
            }
            (*s).flash_phase %= 1.0;
        }
        let channel = s.offset_from((*d).sprites.as_ptr()) as c_uint;
        if (*m).flash_variant_count > 1 {
            (*s).flash_clock =
                ((u32::from((*s).flash_clock) + 1) % u32::from((*m).flash_variant_count)) as u8;
            dg_sprite_changed(d, channel);
        }
        let old = dg_film_pose(m, s);
        let mut next = old + 1;
        if rate != 0 && dg_is_flash_audio(m) {
            next = ((*s).flash_phase + 1e-9) as c_uint;
        }
        if (*m).flash_clip_count != 0 {
            let changed = dg_flash_advance(d, channel, next);
            if dg_is_flash_audio(m) {
                if (*s).film_paused {
                    (*s).flash_phase = f64::from(dg_film_pose(m, s));
                } else if next >= c_uint::from((*m).film_count) {
                    (*s).flash_phase %= f64::from((*m).film_count);
                }
            }
            flash_audio_sync(d, s, m);
            return changed;
        }
        if (*s).film_paused {
            return false;
        }
        let looping = dg_member_looping(d, m);
        let steps = next.saturating_sub(old);
        let mut nearest = u32::MAX;
        let film_count = c_uint::from((*m).film_count);
        for i in 0..usize::from((*m).flash_stop_count) {
            let stop = c_uint::from(*(*m).flash_stops.add(i)).wrapping_sub(1);
            let distance = if stop > old {
                stop - old
            } else if looping {
                film_count - old + stop
            } else {
                u32::MAX
            };
            if distance != 0 && distance <= steps && distance < nearest {
                nearest = distance;
                next = stop;
                (*s).film_paused = true;
            }
        }
        let wrapped = !(*s).film_paused && next >= film_count;
        if !looping && next >= film_count {
            next = film_count - 1;
        } else if looping {
            next %= film_count;
        }
        (*s).film_frame = next;
        if wrapped && looping && dg_is_flash_audio(m) {
            (*s).flash_phase %= f64::from((*m).film_count);
            (*s).media_frame = u32::MAX;
        }
        if (*s).film_paused {
            dg_flash_seek_sprite(d, s, m);
        }
        flash_audio_sync(d, s, m);
        next != old
    }
}
