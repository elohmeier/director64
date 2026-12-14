//! Director 5 extensions: media clock, packed casts, waits, and input.
//!
//! Replaces `runtime/director/d5.c`.

use core::ffi::c_char;

use crate::c_abi::{
    DG_BEHAVIOR_ROOT, DG_SOUND_CHANNELS, DG_SPRITES, LN_ACTORLIST, LN_ALERT, LN_CASTNUM,
    LN_CHECKFORROLLOVERS, LN_CLOSEXLIB, LN_COMMANDDOWN, LN_CONTINUE, LN_DIGITALVIDEOTIMESCALE,
    LN_DONTPASSEVENT, LN_DURATION, LN_ENDANYROLLOVERS, LN_FORGET, LN_IDLELOADMODE,
    LN_IDLELOADTAG, LN_LABEL, LN_MARKER, LN_MEMBERNUM, LN_MOUSEDOWNSCRIPT, LN_MOVIERATE,
    LN_MOVIETIME, LN_NUMBER, LN_OPEN, LN_OPENXLIB, LN_PASS, LN_PAUSE, LN_PRELOAD,
    LN_PRELOADEVENTABORT, LN_PRELOADMOVIE, LN_PRINTOMATIC, LN_PUPPETTRANSITION,
    LN_QUICKTIMEPRESENT, LN_RECT, LN_ROLLOVER, LN_RTKREGISTERMAC, LN_RTKREGISTERX16,
    LN_RTKREGISTERX32, LN_SOUND_PLAYFILE, LN_STARTTIME, LN_STILLDOWN, LN_STOPTIME, LN_TELL_END,
    LN_TELL_STAGE, LN_TITLEVISIBLE, LN_TYPE, LN_VOLUME, LN_WINDOW, LN_WINDOWTYPE, LN_FILENAME,
    LV_FIELD, LV_MEMBER, LV_ROOTS, LV_SPRITE, LV_STRING, LV_SYMBOL, LV_VOID, LV_WINDOW,
    dg_basename, dg_error, dg_event, dg_film_pose, dg_frame_number, dg_member, dg_member_cast,
    dg_member_t, dg_mouse_hit, dg_play_member, dg_runtime_t, dg_script_error, dg_sprite,
    dg_sprite_changed, dg_sprite_t, lv_at, lv_cstr, lv_global_id, lv_integer, lv_num, lv_number,
    lv_start_method, lv_t, lv_text, puppet_transition,
};
use crate::c_alloc::c_free;
use crate::c_helpers::{cstr_bytes, cstr_eq_ci, cstr_eq_ci_ptr, lv_id, lv_make, lv_name_id, lv_type, write_c_buf};

unsafe fn d5_number(d: *mut dg_runtime_t, id: u32) -> u32 {
    unsafe {
        let cast = dg_member_cast(d, id);
        (if cast > 1 { (cast - 1) << 17 } else { 0 }) | (id & 65535)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_media_init(d: *mut dg_runtime_t, s: *mut dg_sprite_t) {
    unsafe {
        let sr = &mut *s;
        if sr.media_member == sr.value.member {
            return;
        }
        let m = dg_member(d, sr.value.member);
        sr.media_member = sr.value.member;
        sr.media_frame = u32::MAX;
        sr.video_time = 0.0;
        sr.video_start = 0;
        sr.video_stop = 0;
        sr.video_volume = 255;
        sr.video_serial = sr.video_serial.wrapping_add(1);
        sr.video_rate = if !m.is_null() && (*m).type_ == 10 && ((*m).video_flags & 256) == 0 {
            1.0
        } else {
            0.0
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_get(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let otype = lv_type(owner);
        if otype == LV_VOID {
            match ln {
                LN_ROLLOVER => {
                    *out = lv_num(f64::from(dg_mouse_hit(d, (*d).mouse_x, (*d).mouse_y)));
                    return true;
                }
                LN_COMMANDDOWN => {
                    *out = lv_num(0.0);
                    return true;
                }
                LN_ACTORLIST => {
                    *out = (*r).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize];
                    return true;
                }
                LN_QUICKTIMEPRESENT => {
                    *out = lv_num(1.0);
                    return true;
                }
                LN_STILLDOWN => {
                    *out = lv_num(if (*d).mouse_down { 1.0 } else { 0.0 });
                    return true;
                }
                LN_DIGITALVIDEOTIMESCALE => {
                    *out = lv_num(60.0);
                    return true;
                }
                LN_MOUSEDOWNSCRIPT => {
                    *out = lv_text(r, (*d).mouse_down_script.as_ptr(), false);
                    return true;
                }
                _ => {}
            }
        } else if otype == LV_SPRITE {
            let s = dg_sprite(d, owner);
            if s.is_null() {
                return true;
            }
            d5_media_init(d, s);
            let sr = &*s;
            match ln {
                LN_CASTNUM | LN_MEMBERNUM => {
                    *out = lv_num(f64::from(d5_number(d, sr.value.member)));
                    return true;
                }
                LN_MOVIETIME => {
                    *out = lv_num(f64::from((sr.video_time / 10.0).ceil() as i32));
                    return true;
                }
                LN_MOVIERATE => {
                    *out = lv_num(sr.video_rate);
                    return true;
                }
                LN_STARTTIME => {
                    *out = lv_num(f64::from(sr.video_start / 10));
                    return true;
                }
                LN_STOPTIME => {
                    *out = lv_num(f64::from(sr.video_stop / 10));
                    return true;
                }
                LN_VOLUME => {
                    *out = lv_num(f64::from(sr.video_volume));
                    return true;
                }
                _ => {}
            }
        } else if otype == LV_MEMBER || otype == LV_FIELD {
            let m = dg_member(d, lv_id(owner) as u32);
            if ln == LN_NUMBER {
                *out = lv_num(f64::from(d5_number(d, lv_id(owner) as u32)));
                return true;
            }
            if !m.is_null() && (*m).type_ == 10 {
                if ln == LN_DURATION {
                    *out = lv_num((f64::from((*m).samples) / 10.0).ceil());
                    return true;
                }
                if ln == LN_TYPE {
                    *out = lv_text(r, c"digitalVideo".as_ptr(), true);
                    return true;
                }
            }
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_set(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let otype = lv_type(owner);
        if otype == LV_WINDOW
            && matches!(ln, LN_RECT | LN_FILENAME | LN_WINDOWTYPE | LN_TITLEVISIBLE)
        {
            return true;
        }
        if otype == LV_VOID {
            if ln == LN_ACTORLIST {
                (*r).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize] = value;
                return true;
            }
            if matches!(ln, LN_IDLELOADMODE | LN_PRELOADEVENTABORT | LN_IDLELOADTAG) {
                return true;
            }
            if ln == LN_MOUSEDOWNSCRIPT {
                write_c_buf(&mut (*d).mouse_down_script, cstr_bytes(lv_cstr(r, value)));
                return true;
            }
        } else if otype == LV_SPRITE {
            let s = dg_sprite(d, owner);
            if s.is_null() {
                return true;
            }
            d5_media_init(d, s);
            let sr = &mut *s;
            if ln == LN_MOVIETIME || ln == LN_STARTTIME {
                let v = f64::from(lv_integer(r, value)).max(0.0) * 10.0;
                sr.video_time = v;
                sr.video_serial = sr.video_serial.wrapping_add(1);
                if ln == LN_STARTTIME {
                    sr.video_start = v as u32;
                }
                return true;
            }
            if ln == LN_STOPTIME {
                sr.video_stop = (f64::from(lv_integer(r, value)).max(0.0) as u32).saturating_mul(10);
                return true;
            }
            if ln == LN_MOVIERATE {
                sr.video_rate = lv_number(r, value);
                sr.video_serial = sr.video_serial.wrapping_add(1);
                return true;
            }
            if ln == LN_VOLUME {
                sr.video_volume = lv_number(r, value).clamp(0.0, 255.0) as u32;
                return true;
            }
        }
        false
    }
}

unsafe fn d5_rollover_event(d: *mut dg_runtime_t, event: *const c_char, channel: u32) {
    unsafe {
        if channel == 0 || channel >= DG_SPRITES {
            return;
        }
        let s = &(*d).sprites[channel as usize];
        let script = s.value.script;
        let hit = (script != 0 && dg_event(d, event, script))
            || dg_event(d, event, s.value.member);
        let r = &mut *(*d).values;
        if hit && r.depth != 0 {
            let f = &mut r.frames[(r.depth - 1) as usize];
            if (*f.handler).arguments != 0 {
                *f.locals = lv_num(f64::from(channel));
            }
        }
    }
}

unsafe fn d5_external_sound(d: *mut dg_runtime_t, filename: *const c_char) -> *const dg_member_t {
    unsafe {
        let fname = cstr_bytes(filename);
        let mut stem = fname.len();
        if fname.len() >= 4
            && fname[fname.len() - 4] == b'.'
            && fname[fname.len() - 3].is_ascii_alphabetic()
            && fname[fname.len() - 2].is_ascii_alphabetic()
            && fname[fname.len() - 1].is_ascii_alphabetic()
        {
            stem -= 4;
        }
        let exts: [Option<&[u8]>; 3] = [None, Some(b".aif"), Some(b".wav")];
        let dr = &*d;
        for (pass, ext) in exts.iter().enumerate() {
            let mut found: *const dg_member_t = core::ptr::null();
            for f in 0..dr.loaded_count as usize {
                let mv = &*dr.loaded[f];
                for i in 0..mv.member_count as usize {
                    let m = mv.members.add(i);
                    if (*m).type_ != 6 {
                        continue;
                    }
                    if pass == 0 {
                        if cstr_eq_ci_ptr((*m).name, filename) {
                            found = m;
                        }
                        continue;
                    }
                    let mname = cstr_bytes((*m).name);
                    if mname.len() != stem + 4 {
                        continue;
                    }
                    if let Some(e) = ext {
                        if mname[stem..].eq_ignore_ascii_case(e)
                            && mname[..stem].eq_ignore_ascii_case(&fname[..stem])
                        {
                            found = m;
                        }
                    }
                }
            }
            if !found.is_null() {
                return found;
            }
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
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
        if (ln == LN_OPENXLIB || ln == LN_CLOSEXLIB) && argc == 1 {
            let base = dg_basename(lv_cstr(r, args[0]));
            if cstr_eq_ci(base, b"pmatic.dll") || cstr_eq_ci(base, b"pmatic.xobj") {
                return true;
            }
        }
        if ln == LN_PRINTOMATIC {
            *out = 0;
            return true;
        }
        if ln == LN_ALERT && (argc == 1 || argc == 2) {
            let msg = cstr_bytes(lv_cstr(r, args[0]));
            let text: &[u8] = if msg.windows(7).any(|w| w == b"Drucker") {
                b"Drucken ist hier nicht verfuegbar."
            } else {
                msg
            };
            write_c_buf(&mut (*d).alert_text, text);
            (*d).alert_until = (*d).ticks.wrapping_add(240);
            if argc == 2 {
                *out = lv_num(0.0);
            }
            return true;
        }
        if ln == LN_WINDOW && argc == 1 {
            let wname = lv_cstr(r, args[0]);
            if !cstr_eq_ci(wname, b"dialog") {
                dg_error(d, c"unsupported movie window".as_ptr(), wname);
            }
            *out = lv_make(LV_WINDOW, 1);
            return true;
        }
        if ln == LN_OPEN && argc == 1 && lv_type(args[0]) == LV_WINDOW {
            if !(*d).suspended_stage.is_null() {
                dg_error(d, c"nested movie window".as_ptr(), c"dialog".as_ptr());
                return true;
            }
            (*d).window_open = true;
            write_c_buf(&mut (*d).next_movie, b"DIALOG.DXR");
            (*d).next_movie_frame = 1;
            return true;
        }
        if ln == LN_PAUSE {
            (*d).source_paused = true;
            return true;
        }
        if ln == LN_FORGET
            && argc == 1
            && (lv_type(args[0]) == LV_WINDOW || lv_type(args[0]) == LV_VOID)
        {
            return true;
        }
        if ln == LN_CONTINUE {
            if !(*d).suspended_stage.is_null() {
                let stage = (*d).suspended_stage as *mut dg_runtime_t;
                let ticks = (*d).ticks;
                let clock = (*d).clock;
                let roots = (*r).roots[(LV_ROOTS - 1) as usize];
                (*stage).channel_volume = (*d).channel_volume;
                (*stage).fade_volume = (*d).fade_volume;
                (*stage).fade_target = (*d).fade_target;
                (*stage).fade_restore = (*d).fade_restore;
                (*stage).fade_start = (*d).fade_start;
                (*stage).fade_duration = (*d).fade_duration;
                core::ptr::copy_nonoverlapping(stage, d, 1);
                c_free(stage as *mut u8);
                let dr = &mut *d;
                dr.suspended_stage = core::ptr::null_mut();
                dr.frame_deadline = dr.frame_deadline.wrapping_add(clock.wrapping_sub(dr.clock));
                dr.clock = clock;
                dr.ticks = ticks;
                for i in 0..LV_ROOTS as usize {
                    (*r).roots[i] = lv_at(r, roots, (i + 1) as u32);
                }
                (*r).current = (*dr.movie).code;
                (*r).shared_count = dr.loaded_count.saturating_sub(1);
                for i in 1..dr.loaded_count as usize {
                    (*r).shared[i - 1] = (*dr.loaded[i]).code;
                }
                core::ptr::write_bytes(
                    (*r).call_cache.as_mut_ptr(),
                    0,
                    (*r).call_cache.len(),
                );
                dr.window_cleanup = true;
                dr.native_dialog = false;
                dr.mouse_down_script[0] = 0;
                dr.mouse_up_script[0] = 0;
                dr.input_event = 0;
                dr.mouse_pressed = false;
                dr.mouse_released = false;
                dr.mouse_down = false;
                dr.await_release = true;
                for i in 1..DG_SPRITES {
                    dg_sprite_changed(d, i);
                }
            }
            (*d).source_paused = false;
            return true;
        }
        if ln == LN_PASS || ln == LN_DONTPASSEVENT {
            (*d).pass_event = ln == LN_PASS;
            return true;
        }
        if matches!(
            ln,
            LN_RTKREGISTERMAC
                | LN_RTKREGISTERX16
                | LN_RTKREGISTERX32
                | LN_PRELOADMOVIE
                | LN_PRELOAD
                | LN_TELL_STAGE
                | LN_TELL_END
        ) {
            return true;
        }
        if ln == LN_CHECKFORROLLOVERS || ln == LN_ENDANYROLLOVERS {
            let next = if ln == LN_ENDANYROLLOVERS {
                0
            } else {
                dg_mouse_hit(d, (*d).mouse_x, (*d).mouse_y)
            };
            let old = (*d).rollover_sprite;
            if next != old {
                (*d).rollover_sprite = next;
                d5_rollover_event(d, c"startrollover".as_ptr(), next);
                d5_rollover_event(d, c"endrollover".as_ptr(), old);
            }
            return true;
        }
        if ln == LN_SOUND_PLAYFILE && argc == 2 {
            let channel = lv_integer(r, args[0]);
            if channel < 1 || channel > DG_SOUND_CHANNELS as i32 {
                dg_error(d, c"sound channel".as_ptr(), name);
                return true;
            }
            let filename = dg_basename(lv_cstr(r, args[1]));
            let sound = d5_external_sound(d, filename);
            if sound.is_null() {
                if let Some(trace) = (*d).platform.trace {
                    let mut text = [0 as c_char; 96];
                    let fb = cstr_bytes(filename);
                    let trimmed = &fb[..fb.len().min(64)];
                    let mut buf = Vec::with_capacity(14 + trimmed.len());
                    buf.extend_from_slice(b"MISSING_SOUND ");
                    buf.extend_from_slice(trimmed);
                    write_c_buf(&mut text, &buf);
                    trace((*d).context, text.as_ptr());
                }
                return true;
            }
            let ch = (channel - 1) as usize;
            (*d).sounds[ch] = (*sound).id;
            (*d).sound_puppet[ch] = true;
            (*d).sound_serial[ch] = (*d).sound_serial[ch].wrapping_add(1);
            dg_play_member(d, ch as u32, sound);
            return true;
        }
        if ln == LN_PUPPETTRANSITION {
            return puppet_transition(d, argc, a);
        }
        if (ln == LN_LABEL || ln == LN_MARKER) && argc == 1 {
            let mv = &*(*d).movie;
            let mut frame: u32 = 0;
            if lv_type(args[0]) == LV_STRING || lv_type(args[0]) == LV_SYMBOL {
                let target = lv_cstr(r, args[0]);
                for i in 0..mv.label_count as usize {
                    let lbl = &*mv.labels.add(i);
                    if cstr_eq_ci_ptr(lbl.name, target) {
                        frame = u32::from(lbl.frame);
                    }
                }
            } else if mv.label_count != 0 {
                let arg_i = lv_integer(r, args[0]);
                let mut index = arg_i - 1;
                if ln == LN_MARKER {
                    let mut current: i32 = -1;
                    for i in 0..mv.label_count as usize {
                        if u32::from((*mv.labels.add(i)).frame) <= (*d).frame {
                            current = i as i32;
                        }
                    }
                    index = current + arg_i;
                    if current < 0 && arg_i == 0 {
                        *out = lv_num(0.0);
                        return true;
                    }
                }
                if index < 0 {
                    index = 0;
                }
                if (index as u32) >= u32::from(mv.label_count) {
                    index = i32::from(mv.label_count) - 1;
                }
                frame = u32::from((*mv.labels.add(index as usize)).frame);
            }
            *out = lv_num(f64::from(frame));
            return true;
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_input(d: *mut dg_runtime_t) -> bool {
    unsafe {
        if (*d).input_event == 0 {
            return false;
        }
        if !(*d).pass_event {
            (*d).input_event = 0;
            return false;
        }
        let event = if (*d).input_event == 1 {
            c"mousedown".as_ptr()
        } else {
            c"mouseup".as_ptr()
        };
        let input_ch = (*d).input_channel as usize;
        while (*d).input_stage < 5 {
            let stage = (*d).input_stage;
            (*d).input_stage += 1;
            if stage == 0 {
                let primary_ptr = if (*d).input_event == 1 {
                    (*d).mouse_down_script.as_ptr()
                } else {
                    (*d).mouse_up_script.as_ptr()
                };
                if *primary_ptr == 0 {
                    continue;
                }
                if cstr_eq_ci(primary_ptr, b"dontpassevent") {
                    (*d).input_event = 0;
                    return false;
                }
                let pbytes = cstr_bytes(primary_ptr);
                let mut parts = pbytes
                    .split(|&b| b.is_ascii_whitespace())
                    .filter(|p| !p.is_empty());
                let h_part = parts.next();
                let a_part = parts.next();
                if let Some(hb) = h_part {
                    let mut hbuf = [0 as c_char; 80];
                    write_c_buf(&mut hbuf, hb);
                    if let Some(ab) = a_part {
                        let mut abuf = [0 as c_char; 80];
                        write_c_buf(&mut abuf, ab);
                        if hb.eq_ignore_ascii_case(b"go") {
                            let sym = lv_text((*d).values, abuf.as_ptr(), true);
                            let frame = dg_frame_number(d, sym);
                            if frame != 0 {
                                (*d).next_frame = frame;
                            }
                            continue;
                        }
                        let global = lv_global_id((*d).values, abuf.as_ptr());
                        if global >= 0 {
                            let gval = (*(*d).values).globals[global as usize];
                            if lv_start_method(
                                (*d).values,
                                gval,
                                hbuf.as_ptr(),
                                0,
                                core::ptr::null(),
                            ) {
                                return true;
                            }
                        }
                    } else if dg_event(d, hbuf.as_ptr(), 0) {
                        return true;
                    }
                }
                dg_script_error(d, c"unresolved primary mouse handler".as_ptr(), primary_ptr);
                return false;
            }
            let s = &(*d).sprites[input_ch];
            let member = match stage {
                1 => s.value.script,
                2 => s.value.member,
                3 => (*d).score[0].script,
                _ => 0,
            };
            if stage < 4 && member == 0 {
                continue;
            }
            if dg_event(d, event, member) {
                (*d).pass_event = false;
                return true;
            }
        }
        (*d).input_event = 0;
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_score_sounds(d: *mut dg_runtime_t) {
    unsafe {
        for ch in 0..2usize {
            if (*d).sound_puppet[ch] {
                continue;
            }
            let mut id = (*d).score[if ch != 0 { 3 } else { 4 }].member;
            let limit = crate::c_helpers::dg_p_sprite_limit(&(*d).profile) as usize;
            let mut i = limit - 1;
            while i > 0 && id == 0 {
                let s = &(*d).sprites[i];
                if s.value.type_ != 0 && s.value.member != 0 {
                    let m = dg_member(d, s.value.member);
                    if !m.is_null()
                        && (*m).type_ == 2
                        && (*m).film_count != 0
                        && !(*m).film_sounds.is_null()
                    {
                        let pose = dg_film_pose(m, s) as usize;
                        id = *(*m).film_sounds.add(pose * 2 + ch);
                    }
                }
                i -= 1;
            }
            if id == (*d).sounds[ch] {
                continue;
            }
            let m = dg_member(d, id);
            if id != 0 && (m.is_null() || (*m).type_ != 6) {
                dg_error(d, c"score/film sound missing".as_ptr(), (*(*(*d).movie).code).name);
                return;
            }
            (*d).sounds[ch] = id;
            (*d).sound_serial[ch] = (*d).sound_serial[ch].wrapping_add(1);
            dg_play_member(d, ch as u32, m);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_media_tick(d: *mut dg_runtime_t) {
    unsafe {
        let limit = crate::c_helpers::dg_p_sprite_limit(&(*d).profile) as usize;
        for i in 1..limit {
            let s = &mut (*d).sprites[i] as *mut dg_sprite_t;
            if (*s).value.member == 0 && (*s).media_member == 0 {
                continue;
            }
            let m = dg_member(d, (*s).value.member);
            d5_media_init(d, s);
            if m.is_null() || (*s).value.type_ == 0 {
                continue;
            }
            if (*m).type_ == 10 && (*s).video_rate != 0.0 {
                (*s).video_time += 10.0 * (*s).video_rate;
                let stop = if (*s).video_stop != 0 && (*s).video_stop < (*m).samples {
                    (*s).video_stop
                } else {
                    (*m).samples
                };
                if (*s).video_time >= f64::from(stop) {
                    if ((*m).video_flags & 16) != 0 {
                        (*s).video_time = f64::from((*s).video_start);
                        (*s).video_serial = (*s).video_serial.wrapping_add(1);
                    } else {
                        (*s).video_time = f64::from(stop);
                        (*s).video_rate = 0.0;
                        if let Some(trace) = (*d).platform.trace {
                            let mut msg = [0 as c_char; 128];
                            let txt = format!(
                                "VIDEO_STOP member={} time={} duration={}",
                                (*m).id, stop, (*m).samples
                            );
                            write_c_buf(&mut msg, txt.as_bytes());
                            trace((*d).context, msg.as_ptr());
                        }
                    }
                }
                dg_sprite_changed(d, i as u32);
            }
        }
        d5_score_sounds(d);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d5_waiting(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let wait = u32::from((*d).score_wait);
        if wait == 0 || (*d).puppet_tempo != 0 {
            return false;
        }
        if wait == 128 {
            return true;
        }
        if wait == 134 || wait == 135 {
            return (*d)
                .platform
                .sound_busy
                .is_some_and(|f| f((*d).context, 135 - wait));
        }
        if wait >= 136 && wait < 135 + DG_SPRITES {
            let s = &mut (*d).sprites[(wait - 135) as usize] as *mut dg_sprite_t;
            d5_media_init(d, s);
            let m = dg_member(d, (*s).value.member);
            let stop = if !m.is_null() && (*s).video_stop != 0 && (*s).video_stop < (*m).samples {
                (*s).video_stop
            } else if !m.is_null() {
                (*m).samples
            } else {
                0
            };
            return !m.is_null() && (*m).type_ == 10 && (*s).video_time < f64::from(stop);
        }
        false
    }
}
