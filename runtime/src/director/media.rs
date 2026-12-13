//! Score transitions and local SWA streamed audio playback.
//!
//! Replaces `runtime/director/media.c`.

use core::ffi::c_char;

use crate::c_abi::{
    DG_FIELDS, LV_MEMBER, dg_error, dg_member, dg_member_t, dg_play_member, dg_runtime_t,
    lv_integer, lv_num, lv_number, lv_t, lv_text,
};
use crate::c_helpers::{cstr_bytes, cstr_eq_ci, lv_id, lv_type, write_c_buf};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn queue_transition(
    d: *mut dg_runtime_t,
    ty: u32,
    milliseconds: u32,
    chunk: u32,
    area: u32,
) -> bool {
    unsafe {
        if ty > 52 || area > 1 || chunk > 65535 || milliseconds > 65535 {
            dg_error(
                d,
                c"transition parameters out of range".as_ptr(),
                c"puppetTransition".as_ptr(),
            );
            return false;
        }
        if ty == 47 || ty == 48 {
            dg_error(
                d,
                c"transition geometry is not implemented".as_ptr(),
                c"puppetTransition".as_ptr(),
            );
            return false;
        }
        let dr = &mut *d;
        dr.transition_type = ty;
        let mut dur = (milliseconds.saturating_mul(60).saturating_add(999)) / 1000;
        if dur < 15 {
            dur = 15;
        }
        dr.transition_duration = dur;
        dr.transition_chunk = if chunk != 0 { chunk } else { 1 };
        dr.transition_area = area;
        dr.transition_serial = dr.transition_serial.wrapping_add(1);
        dr.transition_pending = ty != 0;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn puppet_transition(
    d: *mut dg_runtime_t,
    argc: u32,
    args: *const lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        if !(1..=4).contains(&argc) {
            dg_error(
                d,
                c"transition argument count".as_ptr(),
                c"puppetTransition".as_ptr(),
            );
            return true;
        }
        let args = core::slice::from_raw_parts(args, argc as usize);
        if lv_type(args[0]) == LV_MEMBER {
            let m = dg_member(d, lv_id(args[0]) as u32);
            if m.is_null() || (*m).type_ != 14 || !(*m).transition_present {
                dg_error(
                    d,
                    c"missing converted transition cast metadata".as_ptr(),
                    c"puppetTransition".as_ptr(),
                );
            } else {
                queue_transition(
                    d,
                    u32::from((*m).transition_type),
                    u32::from((*m).transition_ms),
                    u32::from((*m).transition_chunk),
                    u32::from((*m).transition_area),
                );
            }
            return true;
        }
        let ty = lv_integer(r, args[0]);
        let time = if argc > 1 { lv_integer(r, args[1]) } else { 1 };
        let chunk = if argc > 2 { lv_integer(r, args[2]) } else { 1 };
        let area = if argc > 3 { lv_integer(r, args[3]) } else { 1 };
        if ty < 0 || !(0..=262).contains(&time) || chunk < 0 || area < 0 {
            dg_error(
                d,
                c"transition parameters out of range".as_ptr(),
                c"puppetTransition".as_ptr(),
            );
        } else {
            queue_transition(
                d,
                ty as u32,
                (time as u32).saturating_mul(250),
                chunk as u32,
                area as u32,
            );
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn begin_transition(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let dr = &mut *d;
        if !dr.transition_pending || dr.transition_type == 0 {
            return false;
        }
        dr.transition_pending = false;
        dr.transition_active = true;
        dr.transition_start = dr.ticks;
        dr.frame_deadline = dr
            .frame_deadline
            .wrapping_add(u64::from(dr.transition_duration) * 1_000_000);
        dr.frame_stalled = true;
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn transition_waiting(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let dr = &mut *d;
        if !dr.transition_active {
            return false;
        }
        if dr.ticks.wrapping_sub(dr.transition_start) < dr.transition_duration
            && !dr.mouse_pressed
        {
            return true;
        }
        dr.transition_active = false;
        if dr.mouse_pressed {
            let elapsed = dr.ticks.wrapping_sub(dr.transition_start);
            if elapsed < dr.transition_duration {
                dr.frame_deadline = dr
                    .frame_deadline
                    .wrapping_sub(u64::from(dr.transition_duration - elapsed) * 1_000_000);
            }
            dr.mouse_pressed = false;
            dr.mouse_down = false;
            dr.mouse_released = false;
            dr.mouse_up_dispatch = false;
            dr.mouse_down_dispatch = false;
        }
        false
    }
}

unsafe fn swa_slot(d: *mut dg_runtime_t, m: *const dg_member_t, create: bool) -> i32 {
    unsafe {
        if m.is_null() || (*m).source_xtra != 6 || (*m).type_ != 6 {
            return -1;
        }
        let dr = &mut *d;
        for i in 0..dr.swa_count as usize {
            if dr.swa[i].member == (*m).id {
                return i as i32;
            }
        }
        if !create {
            return -1;
        }
        let i = dr.swa_count as usize;
        if i == DG_FIELDS as usize {
            dg_error(d, c"SWA member capacity".as_ptr(), (*m).name);
            return -1;
        }
        dr.swa_count += 1;
        dr.swa[i].member = (*m).id;
        dr.swa[i].volume = 255;
        dr.swa[i].channel = 4;
        i as i32
    }
}

unsafe fn swa_state(d: *mut dg_runtime_t, i: usize) -> u32 {
    unsafe {
        let dr = &mut *d;
        let ch = dr.swa[i].channel as usize;
        if dr.swa[i].state == 3 {
            let busy = dr
                .platform
                .sound_busy
                .is_some_and(|f| f(dr.context, ch as u32));
            if dr.sounds[ch] != dr.swa[i].member || !busy {
                dr.swa[i].state = 5;
            }
        }
        u32::from(dr.swa[i].state)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn swa_get(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if lv_type(owner) != LV_MEMBER {
            return false;
        }
        let m = dg_member(d, lv_id(owner) as u32);
        if m.is_null() || (*m).source_xtra != 6 {
            return false;
        }
        let r = (*d).values;
        let idx = swa_slot(d, m, true);
        if idx < 0 {
            return true;
        }
        let i = idx as usize;
        let mr = &*m;
        let available = !mr.asset.is_null()
            && *mr.asset != 0
            && mr.rate != 0
            && mr.samples != 0;
        if cstr_eq_ci(name, b"state") {
            *out = lv_num(f64::from(swa_state(d, i)));
        } else if cstr_eq_ci(name, b"percentplayed") {
            let state = swa_state(d, i);
            let dr = &*d;
            let pos = dr
                .platform
                .sound_position
                .map_or(0.0, |f| f64::from(f(dr.context, u32::from(dr.swa[i].channel))));
            let duration = if mr.rate != 0 {
                f64::from(mr.samples) * 1000.0 / f64::from(mr.rate)
            } else {
                0.0
            };
            let pct = if state == 5 {
                100.0
            } else if state == 3 && duration > 0.0 {
                (pos * 100.0 / duration).min(100.0)
            } else {
                0.0
            };
            *out = lv_num(pct);
        } else if cstr_eq_ci(name, b"percentstreamed") {
            *out = lv_num(if available { 100.0 } else { 0.0 });
        } else if cstr_eq_ci(name, b"duration") {
            *out = lv_num(if mr.rate != 0 {
                f64::from(mr.samples) * 1000.0 / f64::from(mr.rate)
            } else {
                0.0
            });
        } else if cstr_eq_ci(name, b"volume") {
            *out = lv_num(f64::from((*d).swa[i].volume));
        } else if cstr_eq_ci(name, b"soundchannel") {
            *out = lv_num(f64::from((*d).swa[i].channel) + 1.0);
        } else if cstr_eq_ci(name, b"samplerate") {
            *out = lv_num(f64::from(mr.rate));
        } else if cstr_eq_ci(name, b"url")
            || cstr_eq_ci(name, b"streamname")
            || cstr_eq_ci(name, b"filename")
        {
            let txt = if !mr.text.is_null() {
                mr.text
            } else {
                c"".as_ptr()
            };
            *out = lv_text(r, txt, false);
        } else {
            return false;
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn swa_set(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: lv_t,
) -> bool {
    unsafe {
        if lv_type(owner) != LV_MEMBER {
            return false;
        }
        let m = dg_member(d, lv_id(owner) as u32);
        if m.is_null() || (*m).source_xtra != 6 {
            return false;
        }
        let idx = swa_slot(d, m, true);
        if idx < 0 {
            return true;
        }
        let i = idx as usize;
        if cstr_eq_ci(name, b"volume") {
            let v = lv_number((*d).values, value).clamp(0.0, 255.0) as u16;
            let dr = &mut *d;
            dr.swa[i].volume = v;
            let ch = dr.swa[i].channel as usize;
            if dr.sounds[ch] == (*m).id {
                dr.channel_volume[ch] = v;
            }
            return true;
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn swa_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
    args: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if argc != 1 {
            return false;
        }
        let a0 = *args;
        if lv_type(a0) != LV_MEMBER {
            return false;
        }
        let m = dg_member(d, lv_id(a0) as u32);
        if m.is_null()
            || (*m).source_xtra != 6
            || !(cstr_eq_ci(name, b"play_frame")
                || cstr_eq_ci(name, b"play")
                || cstr_eq_ci(name, b"stop")
                || cstr_eq_ci(name, b"preloadbuffer"))
        {
            return false;
        }
        let idx = swa_slot(d, m, true);
        if idx < 0 {
            return true;
        }
        let i = idx as usize;
        let ch = (*d).swa[i].channel as usize;
        let mr = &*m;
        if cstr_eq_ci(name, b"stop") {
            if (*d).sounds[ch] == mr.id {
                dg_play_member(d, ch as u32, core::ptr::null());
            }
            if (*d).sounds[ch] == mr.id {
                (*d).sounds[ch] = 0;
            }
            (*d).swa[i].state = 0;
        } else if mr.asset.is_null() || *mr.asset == 0 || mr.rate == 0 || mr.samples == 0 {
            (*d).swa[i].state = 9;
            if let Some(trace) = (*d).platform.trace {
                let mut msg = [0 as c_char; 160];
                let mname = String::from_utf8_lossy(cstr_bytes(mr.name));
                let mtext = String::from_utf8_lossy(cstr_bytes(mr.text));
                let s = format!("SWA_FILE_ERROR {mname} {mtext}");
                write_c_buf(&mut msg, s.as_bytes());
                trace((*d).context, msg.as_ptr());
            }
        } else if cstr_eq_ci(name, b"preloadbuffer") {
            (*d).swa[i].state = 2;
        } else {
            let dr = &mut *d;
            dr.sound_puppet[ch] = true;
            dr.sounds[ch] = mr.id;
            dr.sound_serial[ch] = dr.sound_serial[ch].wrapping_add(1);
            dr.channel_volume[ch] = dr.swa[i].volume;
            dg_play_member(d, ch as u32, m);
            (*d).swa[i].state = 3;
        }
        *out = lv_num(0.0);
        true
    }
}
