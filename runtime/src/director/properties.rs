//! Lingo property getter/setter and command dispatch bridge for Director.
//!
//! Replaces `runtime/director/properties.c`.

use core::ffi::{c_char, c_int, c_uint, c_void};

use crate::c_abi::{
    DG_ALL, DG_AUTO_FLIP_H, DG_AUTO_FLIP_V, DG_BACK, DG_BEHAVIOR_ROOT, DG_BLEND, DG_CHILD_SPRITE,
    DG_FORE, DG_HAS_BLEND, DG_HEIGHT, DG_INK, DG_MEMBER, DG_MOVEABLE, DG_POSITION, DG_ROTATION,
    DG_SCRATCH_ROOT, DG_SIZE, DG_SKEW, DG_THICKNESS, DG_TYPE, DG_WIDTH, DG_AMP_ROOT,
    DG_FIELD_COLOR_ROOT, DG_FIELD_TEXT_ROOT, LN_ABBRDATE, LN_ALERT, LN_ALERTHOOK, LN_ALIGNMENT,
    LN_AMPREGISTER, LN_AMPSETCURVE, LN_ANTIALIAS, LN_ANTIALIASTHRESHOLD, LN_APPLICATIONPATH,
    LN_BACKCOLOR, LN_BADISKINFO, LN_BASETDISPLAY, LN_BEEP, LN_BGALLKEYS, LN_BGCOLOR, LN_BLEND,
    LN_BLENDLEVEL,
    LN_BOTTOM, LN_BOTTOMSPACING, LN_BOXDROPSHADOW, LN_BOXTYPE, LN_BREAKLOOP, LN_CASTLIB,
    LN_CASTLIBNUM, LN_CASTNUM, LN_CENTERSTAGE, LN_CHARSPACING, LN_CLICKLOC, LN_CLICKMODE,
    LN_CLICKON, LN_CLOSED, LN_COLOR, LN_COLORDEPTH, LN_COLORQD, LN_COMMENTS, LN_CONSTRAINH,
    LN_CONSTRAINT, LN_CONSTRAINV, LN_CONTINUE, LN_CURRENTSPRITENUM, LN_CURRENTTIME, LN_CURSOR,
    LN_CURVATURE, LN_DATE, LN_DEBUGALERT, LN_DEFAULTRECT, LN_DELAY, LN_DESKTOPRECTLIST,
    LN_DIRECTTOSTAGE, LN_DITHER,
    LN_DOUBLECLICK, LN_DROPSHADOW, LN_DURATION, LN_ELAPSEDTIME, LN_ENDTIME, LN_ENVIRONMENT,
    LN_EVENTPASSMODE, LN_EXITLOCK, LN_FADEIN, LN_FADEOUT, LN_FADETO, LN_FILLCOLOR, LN_FILLMODE,
    LN_FIXEDLINESPACE, LN_FIXEDRATE, LN_FLASHRECT, LN_FLIPH, LN_FLIPV, LN_FLOATPRECISION, LN_FONT,
    LN_FONTSIZE, LN_FONTSTYLE, LN_FORECOLOR, LN_FRAME, LN_FRAMELABEL, LN_FRAMEPALETTE,
    LN_FRAMESCRIPT, LN_GETAMPERROR, LN_GETHOURS, LN_GETMINUTES, LN_GETNTHFILENAMEINFOLDER,
    LN_GETSECONDS, LN_GETYEAR, LN_GLUCALL, LN_GLUGETERRORSTRING, LN_GLUGETLASTERROR, LN_GLUNEW,
    LN_GLUREGISTER, LN_GO, LN_GOTOMOVIE, LN_HANDLERS, LN_HEIGHT, LN_HILITE, LN_HILITE_CHUNK,
    LN_HTML, LN_IDLEHANDLERPERIOD, LN_IDLELOADMODE, LN_IDLELOADTAG, LN_IDLEREADCHUNKSIZE, LN_INK,
    LN_INTERSECTS, LN_ISPASTCUEPOINT, LN_KERNING, LN_KEY, LN_KEYCODE, LN_KEYDOWNSCRIPT,
    LN_KEYPRESSED, LN_KEYUPSCRIPT, LN_LABEL, LN_LABELLIST, LN_LASTEVENT, LN_LEFT,
    LN_LINEDIRECTION, LN_LINEHEIGHT,
    LN_LINESIZE, LN_LOC, LN_LOCH, LN_LOCV, LN_LOCZ, LN_LONGDATE, LN_LONGTIME, LN_LOOP,
    LN_MACHINETYPE, LN_MARGIN, LN_MARKER, LN_MARKERLIST, LN_MEMBER, LN_MEMBERNUM, LN_MILLISECONDS,
    LN_MOUSECAST, LN_MOUSEDOWN, LN_MOUSEDOWNSCRIPT, LN_MOUSEH, LN_MOUSELINE, LN_MOUSELOC,
    LN_MOUSEMEMBER, LN_MOUSEUP, LN_MOUSEUPSCRIPT, LN_MOUSEV, LN_MOVEABLESPRITE, LN_MOVIE,
    LN_MOVIENAME, LN_MOVIEPATH, LN_MOVIERATE, LN_NAME, LN_NEW, LN_NOTHING, LN_NUMBER,
    LN_NUMBEROFXTRAS, LN_OBEYSCOREROTATION, LN_OPENXLIB, LN_ORIGINH, LN_ORIGINMODE, LN_ORIGINPOINT,
    LN_ORIGINV, LN_PALETTE, LN_PALETTEREF, LN_PAN, LN_PATHNAME, LN_PATTERN, LN_PAUSE,
    LN_PAUSEDATSTART, LN_PAUSESTATE, LN_PLATFORM, LN_PLAY_DONE, LN_PLAY_MOVIE, LN_PLAYBACKMODE,
    LN_PRELOAD, LN_PRELOADCAST, LN_PRELOADEVENTABORT, LN_PRELOADMEMBER, LN_PRELOADTIME, LN_PUPPET,
    LN_PUPPETPALETTE, LN_PUPPETSOUND, LN_PUPPETSPRITE, LN_PUPPETTEMPO, LN_PUPPETTRANSITION,
    LN_PURGEPRIORITY, LN_QUAD, LN_QUALITY, LN_QUICKTIMEPRESENT, LN_QUIT, LN_RECT, LN_REGPOINT,
    LN_RIGHT, LN_ROLLOVER, LN_ROTATION, LN_SCALEMODE, LN_SCRIPT, LN_SCRIPTINSTANCELIST,
    LN_SCRIPTSENABLED,
    LN_SCROLLBYLINE, LN_SCROLLTOP, LN_SEARCHCURRENTFOLDER, LN_SEARCHPATH, LN_SEARCHPATHS,
    LN_SENDALLSPRITES, LN_SENDSPRITE, LN_SHAPETYPE, LN_SHIFTDOWN, LN_SHORTDATE, LN_SHORTTIME, LN_SIZE, LN_SKEW, LN_SOUND,
    LN_SOUND_FADEIN, LN_SOUND_FADEOUT, LN_SOUND_PLAYFILE, LN_SOUND_STOP, LN_SOUNDBUSY,
    LN_SOUNDLEVEL, LN_SPRITEBOX, LN_SPRITENUM, LN_STAGE, LN_STAGEBOTTOM, LN_STAGECOLOR,
    LN_STAGELEFT, LN_STAGERIGHT, LN_STAGETOP, LN_STARTTIMER, LN_STATIC, LN_STATUS, LN_STILLDOWN,
    LN_STOP, LN_STRETCH, LN_STROKECOLOR, LN_STROKEWIDTH, LN_TEXT, LN_TEXTHEIGHT, LN_TICKS, LN_TIME,
    LN_TIMER, LN_TOP, LN_TRAILS, LN_TRIMWHITESPACE, LN_TWEENED, LN_TYPE, LN_UNLOAD,
    LN_UPDATESTAGE, LN_VISIBLE,
    LN_VOLUME, LN_WIDTH, LN_WITHIN, LN_XTRA, LN_ZOOMBOX, LV_CALL, LV_CASTLIB, LV_COLOR, LV_FIELD, LV_FILE,
    LV_IMAGE, LV_INSTANCE, LV_LIST, LV_LOCALS, LV_MEMBER, LV_NUMBER, LV_PROPLIST, LV_RETURN,
    LV_SCRIPT, LV_SOUND, LV_SPRITE, LV_STRING, LV_SYMBOL, LV_VOID, LV_WINDOW, LV_XTRA, begin_transition,
    d5_call, d5_get, d5_media_init, d5_set, d6_call, d6_get, d6_set, d10_call, d10_castlib,
    d10_flash_get, d10_flash_set, d10_get, d10_path_base, d10_set, d10_swap_member, dg_apply_spec,
    dg_behavior_property, dg_bounds, dg_button_hilite, dg_button_kind, dg_button_set_hilite,
    dg_call, dg_cancel_fade, dg_cursor_get, dg_cursor_set, dg_dispatch_begin_sprite, dg_error,
    dg_event_channel_changed, dg_field, dg_films_present, dg_hit, dg_imaging_call, dg_imaging_get,
    dg_imaging_set, dg_loaded, dg_member, dg_member_cast, dg_member_looping, dg_member_pattern,
    dg_member_t, dg_native_xtra_count, dg_native_xtra_index, dg_native_xtra_name,
    dg_palette_command, dg_play_member, dg_profile_t, dg_reference, dg_resolve_script,
    dg_runtime_t, dg_script_error, dg_set_member, dg_set_position, dg_shape_texture, dg_sound_host,
    dg_sprite, dg_sprite_changed, dg_sprite_quad, dg_sprite_rect, dg_start_fade, dg_text_dimensions,
    dg_text_formats, dg_update_stage, dg_user_files_call, film_child_get, film_child_set,
    format_apply, format_clear, format_hilite, format_member_get, format_member_set,
    format_name_id, format_units, lv_at, lv_byte_count, lv_bytes, lv_call, lv_call_method,
    lv_count, lv_cstr, lv_find, lv_flow_t, lv_format, lv_frame_t, lv_get, lv_handler_t,
    lv_has_reference, lv_index_get, lv_integer, lv_invoke, lv_list, lv_movie_t, lv_num, lv_number,
    lv_point, lv_rect, lv_runtime_t, lv_set, lv_set_at, lv_start, lv_start_cast_args,
    lv_start_method, lv_symbol, lv_t, lv_text, lv_text_utf8, lv_truth, puppet_transition, swa_call,
    swa_get, swa_set, text_box_property, text_box_set, text_mouse_line, window_access_target,
    window_tell,
};
use crate::c_helpers::{
    cstr_bytes, cstr_eq, cstr_eq_ci, cstr_eq_ci_ptr, dg_id_cast, dg_id_file, dg_p_cap_keyboard,
    dg_p_cap_text_box, dg_p_d5, dg_p_d6_plain, dg_p_d7, dg_p_d8, dg_p_d10, dg_p_d85, dg_p_extended,
    dg_p_modern, dg_p_sound_channels, dg_p_sprite_limit, lv_float, lv_id, lv_make, lv_name_id, lv_type,
    write_c_buf,
};

fn macroman_control_bytes(text: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(text).ok()?;
    if !text.bytes().any(|b| b < b' ' && !b.is_ascii_whitespace())
        || !text.contains('\u{f8ff}')
        || !text.chars().all(|c| c < ' ' || c == '\u{f8ff}')
    {
        return None;
    }
    // The converter keeps NUL-bearing fields as bytes. Older cast members can
    // also contain NUL-free control data, with MacRoman byte F0 decoded as the
    // Apple logo. Recover those bytes before byte-string operations see them.
    Some(
        text.chars()
            .map(|c| if c == '\u{f8ff}' { 0xf0 } else { c as u8 })
            .collect(),
    )
}

#[inline]
fn dg_p_d7_up(p: &dg_profile_t) -> bool {
    p.version >= 700
}

#[inline]
fn dg_p_d7_or_d10(p: &dg_profile_t) -> bool {
    p.version == 700 || p.version >= 850
}

#[inline]
fn dg_p_cap_constraints(p: &dg_profile_t) -> bool {
    p.extended_d6 || p.version >= 700
}

#[inline]
fn dg_p_max_tempo(p: &dg_profile_t) -> u32 {
    if dg_p_d5(p) || dg_p_d6_plain(p) {
        120
    } else {
        999
    }
}

#[inline]
unsafe fn dg_stage_palette(mut d: *const dg_runtime_t) -> *const u32 {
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

#[inline]
unsafe fn dg_is_video(m: *const dg_member_t) -> bool {
    unsafe {
        !m.is_null()
            && ((*m).type_ == 10
                || ((*m).type_ == 15 && ((*m).source_xtra == 3 || (*m).source_xtra == 4)))
    }
}

#[inline(never)]
unsafe fn marker_list(r: *mut lv_runtime_t, d: *mut dg_runtime_t) -> lv_t {
    unsafe {
        let count = usize::from((*(*d).movie).label_count);
        if count > 256 {
            dg_error(d, c"marker list capacity".as_ptr(), c"exceeded".as_ptr());
            return 0;
        }
        if dg_p_d7_up(&(*d).profile) {
            let pairs = vec![0 as lv_t; count * 2];
            let result = lv_list(r, (count * 2) as c_uint, pairs.as_ptr(), true);
            (*r).roots[DG_SCRATCH_ROOT as usize] = result;
            for i in 0..count {
                let lbl = &*(*(*d).movie).labels.add(i);
                lv_set_at(r, result, (2 * i + 1) as c_uint, lv_num(f64::from(lbl.frame as i32)));
                lv_set_at(r, result, (2 * i + 2) as c_uint, lv_text(r, lbl.name, false));
            }
            return result;
        }
        let labels = vec![0 as lv_t; count];
        let result = lv_list(r, count as c_uint, labels.as_ptr(), false);
        (*r).roots[DG_SCRATCH_ROOT as usize] = result;
        for i in 0..count {
            let lbl = &*(*(*d).movie).labels.add(i);
            lv_set_at(r, result, (i + 1) as c_uint, lv_text(r, lbl.name, false));
        }
        result
    }
}

#[inline(never)]
unsafe fn label_list(r: *mut lv_runtime_t, d: *mut dg_runtime_t) -> lv_t {
    unsafe {
        let mut buf: Vec<u8> = Vec::new();
        if !(*d).movie.is_null() {
            let mv = &*(*d).movie;
            for i in 0..mv.label_count as usize {
                let s = cstr_bytes((*mv.labels.add(i)).name);
                if buf.len() + s.len() + 2 >= 8192 {
                    break;
                }
                buf.extend_from_slice(s);
                buf.push(b'\r');
            }
        }
        buf.push(0);
        lv_text(r, buf.as_ptr() as *const c_char, false)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_get_value(
    r: *mut lv_runtime_t,
    name: *const c_char,
    owner: lv_t,
) -> lv_t {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        if d10 {
            let mut value: lv_t = 0;
            if swa_get(d, name, owner, &mut value) {
                return value;
            }
        }
        let otype = lv_type(owner);
        let mut ln = lv_name_id(r, name);
        if modern && (otype == LV_MEMBER || otype == LV_FIELD) {
            ln = format_name_id(r, name);
        }
        if modern && (otype == LV_MEMBER || otype == LV_FIELD) {
            let mut formatted: lv_t = 0;
            if format_member_get(d, lv_id(owner) as u32, ln, &mut formatted) {
                return formatted;
            }
        }
        if d10 && otype == LV_SPRITE && lv_id(owner) >= 0 && ((lv_id(owner) as u32) & DG_CHILD_SPRITE) != 0 {
            return film_child_get(d, ln, owner);
        }
        if extended {
            let mut d6_result: lv_t = 0;
            if d6_get(d, name, owner, &mut d6_result) {
                return d6_result;
            }
        }
        if dg_p_d5(&(*d).profile) {
            let mut result: lv_t = 0;
            if d5_get(d, name, owner, &mut result) {
                return result;
            }
        }
        if ln == LN_DURATION && otype == LV_MEMBER {
            let transition = dg_member(d, lv_id(owner) as u32);
            if !transition.is_null() && (*transition).type_ == 14 {
                if !(*transition).transition_present {
                    dg_error(
                        d,
                        c"missing converted transition cast metadata".as_ptr(),
                        c"duration".as_ptr(),
                    );
                }
                return lv_num(f64::from((*transition).transition_ms));
            }
        }
        if d10 {
            let mut d10_result: lv_t = 0;
            if d10_get(d, name, owner, &mut d10_result) {
                return d10_result;
            }
        } else if dg_p_d8(&(*d).profile) {
            let mut img_result: lv_t = 0;
            if dg_imaging_get(d, name, owner, &mut img_result) {
                return img_result;
            }
        }
        if otype == LV_VOID {
            if ln == LN_IDLEHANDLERPERIOD {
                return lv_num(f64::from((*d).idle_handler_period));
            }
            if dg_p_cap_text_box(&(*d).profile) && ln == LN_MOUSELINE {
                return lv_num(f64::from(text_mouse_line(d)));
            }
            if ln == LN_LONGDATE {
                if let Some(long_date) = (*d).platform.long_date {
                    let date = long_date((*d).context);
                    if !date.is_null() && *date != 0 {
                        return lv_text(r, date, false);
                    }
                }
                return super::calendar::text(r, ln);
            }
            if modern {
                if ln == LN_EXITLOCK {
                    return lv_num(if (*d).exit_lock { 1.0 } else { 0.0 });
                }
                if ln == LN_SEARCHCURRENTFOLDER {
                    return lv_num(if (*d).search_current_folder { 1.0 } else { 0.0 });
                }
                if ln == LN_SEARCHPATHS {
                    return (*r).roots[0];
                }
                if ln == LN_APPLICATIONPATH {
                    return lv_text(r, c"C:\\".as_ptr(), false);
                }
                if ln == LN_PLATFORM {
                    return lv_text(r, c"Windows,32".as_ptr(), false);
                }
                if ln == LN_STAGECOLOR {
                    return lv_make(LV_COLOR, (*d).stage_color as i32);
                }
                if ln == LN_STAGE {
                    let sw = if (*d).profile.stage_width != 0 {
                        u32::from((*d).profile.stage_width)
                    } else {
                        640
                    };
                    let sh = if (*d).profile.stage_height != 0 {
                        u32::from((*d).profile.stage_height)
                    } else {
                        480
                    };
                    let rect = lv_rect(r, 0.0, 0.0, f64::from(sw as i32), f64::from(sh as i32));
                    let items = [
                        lv_text(r, c"rect".as_ptr(), true),
                        rect,
                        lv_text(r, c"sourcerect".as_ptr(), true),
                        rect,
                        lv_text(r, c"drawrect".as_ptr(), true),
                        rect,
                        lv_text(r, c"bgcolor".as_ptr(), true),
                        lv_make(LV_COLOR, (*d).stage_color as i32),
                        lv_text(r, c"image".as_ptr(), true),
                        lv_make(LV_IMAGE, 0),
                        lv_text(r, c"picture".as_ptr(), true),
                        lv_make(LV_IMAGE, 0),
                    ];
                    return lv_list(r, 12, items.as_ptr(), true);
                }
                if ln == LN_MOUSEMEMBER || ln == LN_MOUSECAST {
                    let hit = dg_hit(d, (*d).mouse_x, (*d).mouse_y);
                    if ln == LN_MOUSECAST {
                        let id = if hit != 0 {
                            (*d).sprites[hit as usize].value.member
                        } else {
                            0
                        };
                        let cast = if id != 0 { dg_member_cast(d, id) } else { 0 };
                        return lv_num(if cast != 0 {
                            f64::from(super::core::member_number(&(*d).profile, cast, id) as i32)
                        } else {
                            0.0
                        });
                    }
                    return if hit != 0 && (*d).sprites[hit as usize].value.member != 0 {
                        lv_make(LV_MEMBER, (*d).sprites[hit as usize].value.member as i32)
                    } else {
                        0
                    };
                }
                if ln == LN_KEYCODE || ln == LN_SHIFTDOWN {
                    if dg_p_cap_keyboard(&(*d).profile) {
                        return lv_num(if ln == LN_KEYCODE {
                            f64::from((*d).key_code)
                        } else if ((*d).keys_down[56 >> 5] & (1u32 << (56 & 31))) != 0 {
                            1.0
                        } else {
                            0.0
                        });
                    }
                    return lv_num(0.0);
                }
                if ln == LN_NUMBEROFXTRAS {
                    return lv_num(f64::from(dg_native_xtra_count(&(*d).profile)));
                }
                if ln == LN_MILLISECONDS {
                    return lv_num(((*d).clock / 60000) as f64);
                }
                if ln == LN_MOUSELOC {
                    return lv_point(r, f64::from((*d).mouse_x), f64::from((*d).mouse_y));
                }
                if ln == LN_CURRENTSPRITENUM {
                    return lv_num(f64::from((*d).current_event_sprite));
                }
                if ln == LN_MOVIEPATH || (d10 && ln == LN_PATHNAME) {
                    if d10 {
                        let folder = super::d10::authored_movie_directory(d);
                        if !folder.is_null() {
                            return lv_text(r, folder, false);
                        }
                    }
                    if d85 && !(*d).profile.media_root.is_null() && *(*d).profile.media_root != 0 {
                        let mname = cstr_bytes((*(*(*d).movie).code).name);
                        if let Some(split) = mname.windows(2).position(|w| w == b"__") {
                            let root = cstr_bytes((*d).profile.media_root);
                            let mut buf = Vec::with_capacity(5 + root.len() + split);
                            buf.extend_from_slice(b"C:\\");
                            buf.extend_from_slice(root);
                            buf.push(b'\\');
                            buf.extend_from_slice(&mname[..split]);
                            buf.push(b'\\');
                            let mut path = [0 as c_char; 96];
                            write_c_buf(&mut path, &buf);
                            return lv_text(r, path.as_ptr(), false);
                        }
                    }
                    return lv_text(r, c"C:\\".as_ptr(), false);
                }
                if ln == LN_MOVIENAME || ln == LN_MOVIE {
                    if d10 && (*d).movie_alias[0] != 0 {
                        return lv_text(r, (*d).movie_alias.as_ptr(), false);
                    }
                    return lv_text(r, (*(*(*d).movie).code).name, false);
                }
                if ln == LN_STAGELEFT || ln == LN_STAGETOP {
                    return lv_num(0.0);
                }
                if ln == LN_STAGERIGHT {
                    let sw = if (*d).profile.stage_width != 0 {
                        u32::from((*d).profile.stage_width)
                    } else {
                        640
                    };
                    return lv_num(f64::from(sw as i32));
                }
                if ln == LN_STAGEBOTTOM {
                    let sh = if (*d).profile.stage_height != 0 {
                        u32::from((*d).profile.stage_height)
                    } else {
                        480
                    };
                    return lv_num(f64::from(sh as i32));
                }
                if ln == LN_DESKTOPRECTLIST {
                    let sw = if (*d).profile.stage_width != 0 {
                        u32::from((*d).profile.stage_width)
                    } else {
                        640
                    };
                    let sh = if (*d).profile.stage_height != 0 {
                        u32::from((*d).profile.stage_height)
                    } else {
                        480
                    };
                    let rect = lv_rect(r, 0.0, 0.0, f64::from(sw as i32), f64::from(sh as i32));
                    return lv_list(r, 1, &rect, false);
                }
                if ln == LN_MARKERLIST {
                    return marker_list(r, d);
                }
                if ln == LN_LABELLIST {
                    return label_list(r, d);
                }
                if ln == LN_FRAMESCRIPT {
                    let id = (*d).score[0].script;
                    let cast = if id != 0 { dg_member_cast(d, id) } else { 0 };
                    return lv_num(if id != 0 {
                        f64::from(super::core::member_number(&(*d).profile, cast, id))
                    } else {
                        0.0
                    });
                }
                if ln == LN_FRAMEPALETTE {
                    let id = (*d).score[5].member;
                    if (id as i32) < 0 {
                        return lv_num(f64::from(id as i32));
                    }
                    let cast = if id != 0 { dg_member_cast(d, id) } else { 0 };
                    return lv_num(if id != 0 {
                        f64::from(super::core::member_number(&(*d).profile, cast, id))
                    } else {
                        0.0
                    });
                }
                if ln == LN_PAUSESTATE {
                    return lv_num(if (*d).source_paused { 1.0 } else { 0.0 });
                }
                if ln == LN_ENVIRONMENT {
                    let items = [
                        lv_symbol(r, c"runmode".as_ptr()),
                        lv_text(r, c"Projector".as_ptr(), false),
                        lv_symbol(r, c"platform".as_ptr()),
                        lv_text(r, c"Windows,32".as_ptr(), false),
                        lv_symbol(r, c"colordepth".as_ptr()),
                        lv_num(f64::from((*d).color_depth)),
                        lv_symbol(r, c"osversion".as_ptr()),
                        lv_text(r, c"Windows XP".as_ptr(), false),
                        lv_symbol(r, c"productversion".as_ptr()),
                        lv_text(r, c"8.5.1".as_ptr(), false),
                    ];
                    return lv_list(r, 10, items.as_ptr(), true);
                }
                if ln == LN_COLORQD || ln == LN_CENTERSTAGE {
                    return lv_num(1.0);
                }
                if matches!(ln, LN_ABBRDATE | LN_DATE | LN_SHORTDATE | LN_LONGTIME | LN_SHORTTIME | LN_TIME) {
                    return super::calendar::text(r, ln);
                }
                if ln == LN_FRAMELABEL {
                    let mut label = c"".as_ptr();
                    let mv = &*(*d).movie;
                    for i in 0..mv.label_count as usize {
                        let lbl = &*mv.labels.add(i);
                        if u32::from(lbl.frame) == (*d).frame {
                            label = lbl.name;
                        }
                    }
                    return lv_text(r, label, false);
                }
                if ln == LN_LASTEVENT {
                    return lv_num(0.0);
                }
                if ln == LN_KEY || ln == LN_KEYPRESSED {
                    if dg_p_cap_keyboard(&(*d).profile) {
                        let mut text = [(*d).key_character as c_char, 0];
                        if ln == LN_KEYPRESSED
                            && ((*d).keys_down[0]
                                | (*d).keys_down[1]
                                | (*d).keys_down[2]
                                | (*d).keys_down[3])
                                == 0
                        {
                            text[0] = 0;
                        }
                        return lv_text(r, text.as_ptr(), false);
                    }
                    return lv_text(r, c"".as_ptr(), false);
                }
                if ln == LN_DOUBLECLICK {
                    return lv_num(0.0);
                }
            }
            if ln == LN_MOUSEH {
                return lv_num(f64::from((*d).mouse_x));
            }
            if ln == LN_MOUSEV {
                return lv_num(f64::from((*d).mouse_y));
            }
            if ln == LN_MOUSEDOWN || ln == LN_STILLDOWN {
                return lv_num(if (*d).mouse_down { 1.0 } else { 0.0 });
            }
            if ln == LN_MOUSEUP {
                return lv_num(if !(*d).mouse_down { 1.0 } else { 0.0 });
            }
            if ln == LN_CLICKON {
                return lv_num(f64::from((*d).click_on));
            }
            if ln == LN_CLICKLOC {
                return lv_point(r, f64::from((*d).click_x), f64::from((*d).click_y));
            }
            if ln == LN_TIMER {
                return lv_num(f64::from((*d).ticks.wrapping_sub((*d).timer)));
            }
            if ln == LN_TICKS {
                return lv_num(f64::from((*d).ticks));
            }
            if ln == LN_FRAME {
                return lv_num(f64::from((*d).frame));
            }
            if ln == LN_SEARCHPATH {
                return (*r).roots[0];
            }
            if ln == LN_PATHNAME {
                return lv_text(r, c"C:\\".as_ptr(), false);
            }
            if ln == LN_MACHINETYPE {
                return lv_num(256.0);
            }
            if d10 && ln == LN_QUICKTIMEPRESENT {
                return lv_num(1.0);
            }
            if extended {
                if ln == LN_MOUSEDOWNSCRIPT {
                    return lv_text(r, (*d).mouse_down_script.as_ptr(), false);
                }
                if ln == LN_KEYDOWNSCRIPT {
                    return lv_text(r, (*d).key_down_script.as_ptr(), false);
                }
                if ln == LN_KEYUPSCRIPT {
                    return lv_text(r, (*d).key_up_script.as_ptr(), false);
                }
            }
            if ln == LN_LABELLIST {
                return label_list(r, d);
            }
            if ln == LN_FRAMESCRIPT {
                let id = (*d).score[0].script;
                return lv_num(f64::from(id & 65535));
            }
            if ln == LN_FRAMEPALETTE {
                let id = (*d).score[5].member;
                return lv_num(f64::from(if (id as i32) < 0 {
                    id as i32
                } else {
                    (id & 65535) as i32
                }));
            }
            if ln == LN_PAUSESTATE {
                return lv_num(if (*d).source_paused { 1.0 } else { 0.0 });
            }
            if ln == LN_COLORQD || ln == LN_CENTERSTAGE {
                return lv_num(1.0);
            }
            if ln == LN_IDLEREADCHUNKSIZE {
                return lv_num(32768.0);
            }
            if ln == LN_MOUSEUPSCRIPT {
                return lv_text(r, (*d).mouse_up_script.as_ptr(), false);
            }
            if ln == LN_SOUNDLEVEL {
                return lv_num(f64::from((*d).sound_level));
            }
            if ln == LN_COLORDEPTH {
                return lv_num(f64::from((*d).color_depth));
            }
            if ln == LN_FLOATPRECISION {
                return lv_num(f64::from((*d).float_precision));
            }
            if ln == LN_CURSOR {
                return dg_cursor_get(d, (*d).cursor);
            }
            if ln == LN_MOVIERATE {
                return lv_num(1.0);
            }
            if ln == LN_MARKER {
                let mv = (*d).movie;
                let mut frame: u32 = 0;
                if !mv.is_null() {
                    for i in 0..usize::from((*mv).label_count) {
                        let lbl = &*(*mv).labels.add(i);
                        if u32::from(lbl.frame) <= (*d).frame {
                            frame = u32::from(lbl.frame);
                        }
                    }
                }
                return lv_num(f64::from(frame as i32));
            }
            if ln == LN_IDLELOADMODE || ln == LN_PRELOADEVENTABORT || ln == LN_IDLELOADTAG {
                return lv_num(0.0);
            }
        } else if otype == LV_SPRITE {
            let s = dg_sprite(d, owner);
            if s.is_null() {
                return if d10 && ln == LN_MEMBER {
                    lv_make(LV_MEMBER, 0)
                } else {
                    0
                };
            }
            let sr = &*s;
            if dg_p_d7_or_d10(&(*d).profile) && ln == LN_CASTNUM {
                return lv_num(if sr.value.member != 0 {
                    let cast = dg_member_cast(d, sr.value.member);
                    f64::from(super::core::member_number(&(*d).profile, cast, sr.value.member))
                } else {
                    0.0
                });
            }
            if modern && ln == LN_CASTLIBNUM {
                return lv_num(if sr.value.member != 0 {
                    f64::from(dg_member_cast(d, sr.value.member))
                } else {
                    0.0
                });
            }
            if ln == LN_CASTNUM || ln == LN_MEMBERNUM {
                return lv_num(f64::from(sr.value.member & 65535));
            }
            if ln == LN_LINESIZE {
                let t = u32::from(sr.value.thickness & 15);
                return lv_num(f64::from(if t != 0 { t - 1 } else { 0 }));
            }
            if modern {
                if ln == LN_TYPE {
                    return lv_num(f64::from(sr.value.type_));
                }
                if ln == LN_MEMBER {
                    return lv_make(LV_MEMBER, sr.value.member as i32);
                }
                if ln == LN_SPRITENUM {
                    return lv_num(f64::from(lv_id(owner)));
                }
                if dg_p_cap_constraints(&(*d).profile) && ln == LN_CONSTRAINT {
                    return lv_num(f64::from(sr.constraint));
                }
                if ln == LN_LOCZ {
                    return lv_num(f64::from(sr.value.loc_z));
                }
                if ln == LN_ROTATION {
                    return lv_num(f64::from(sr.value.rotation) / 100.0);
                }
                if ln == LN_SKEW {
                    return lv_num(f64::from(sr.value.skew) / 100.0);
                }
                if ln == LN_INK {
                    return lv_num(f64::from(sr.value.ink));
                }
                if ln == LN_FLIPH {
                    return lv_num(if sr.flip_h { 1.0 } else { 0.0 });
                }
                if ln == LN_FLIPV {
                    return lv_num(if sr.flip_v { 1.0 } else { 0.0 });
                }
                if ln == LN_QUAD {
                    let mut q = [0.0f32; 8];
                    dg_sprite_quad(d, s, q.as_mut_ptr());
                    let zeros = [0 as lv_t; 4];
                    let result = lv_list(r, 4, zeros.as_ptr(), false);
                    (*r).roots[DG_SCRATCH_ROOT as usize] = result;
                    for i in 0..4usize {
                        let point = lv_point(r, f64::from(q[i * 2]), f64::from(q[i * 2 + 1]));
                        lv_set_at(r, result, (i + 1) as c_uint, point);
                    }
                    return result;
                }
                if ln == LN_SCRIPTINSTANCELIST {
                    return (*r).roots[(DG_BEHAVIOR_ROOT as usize) + (lv_id(owner) as usize)];
                }
            }
            if ln == LN_ROLLOVER {
                let (mut l, mut t, mut right, mut bottom) = (0, 0, 0, 0);
                dg_bounds(d, lv_id(owner) as c_uint, &mut l, &mut t, &mut right, &mut bottom);
                let hit = (*d).mouse_x >= l
                    && (*d).mouse_x < right
                    && (*d).mouse_y >= t
                    && (*d).mouse_y < bottom;
                return lv_num(if hit { 1.0 } else { 0.0 });
            }
            if ln == LN_PUPPET {
                return lv_num(if sr.puppet { 1.0 } else { 0.0 });
            }
            if ln == LN_LOCH {
                return lv_num(f64::from(sr.value.x));
            }
            if ln == LN_LOCV {
                return lv_num(f64::from(sr.value.y));
            }
            if ln == LN_LOC {
                return lv_point(r, f64::from(sr.value.x), f64::from(sr.value.y));
            }
            if ln == LN_VISIBLE {
                return lv_num(if sr.visible { 1.0 } else { 0.0 });
            }
            if ln == LN_BLEND {
                return lv_num(f64::from(sr.value.blend));
            }
            if d10 && ln == LN_BLENDLEVEL {
                return lv_num(f64::from(((u32::from(sr.value.blend) * 255 + 50) / 100) as i32));
            }
            if ln == LN_STRETCH {
                return lv_num(if sr.stretch { 1.0 } else { 0.0 });
            }
            if ln == LN_TRAILS {
                return lv_num(if sr.trails { 1.0 } else { 0.0 });
            }
            if ln == LN_MOVEABLESPRITE {
                return lv_num(f64::from(sr.moveable));
            }
            if ln == LN_CURSOR {
                return super::core::cursor_value(d, sr.cursor, true);
            }
            let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
            if ln == LN_WIDTH || ln == LN_HEIGHT {
                dg_sprite_rect(d, s, &mut l, &mut t, &mut rr, &mut b);
                return lv_num(f64::from(if ln == LN_WIDTH { rr - l } else { b - t }));
            }
            if matches!(ln, LN_LEFT | LN_TOP | LN_RIGHT | LN_BOTTOM)
                || (modern && ln == LN_RECT)
            {
                dg_bounds(d, lv_id(owner) as c_uint, &mut l, &mut t, &mut rr, &mut b);
                if ln == LN_LEFT {
                    return lv_num(f64::from(l));
                }
                if ln == LN_TOP {
                    return lv_num(f64::from(t));
                }
                if ln == LN_RIGHT {
                    return lv_num(f64::from(rr));
                }
                if ln == LN_BOTTOM {
                    return lv_num(f64::from(b));
                }
                return lv_rect(r, f64::from(l), f64::from(t), f64::from(rr), f64::from(b));
            }
            if modern {
                if ln == LN_FORECOLOR || ln == LN_COLOR {
                    return if (sr.value.flags & 16) != 0 {
                        lv_make(LV_COLOR, sr.value.fore_rgb as i32)
                    } else {
                        lv_num(f64::from(sr.value.fore))
                    };
                }
                if ln == LN_BACKCOLOR || ln == LN_BGCOLOR {
                    return if (sr.value.flags & 32) != 0 {
                        lv_make(LV_COLOR, sr.value.back_rgb as i32)
                    } else {
                        lv_num(f64::from(sr.value.back))
                    };
                }
            } else if ln == LN_FORECOLOR {
                return lv_num(f64::from(sr.value.fore));
            }
            if ln == LN_MOVIERATE {
                d5_media_init(d, s);
                return lv_num((*s).video_rate);
            }
            if extended {
                let instance = dg_behavior_property(d, lv_id(owner) as c_uint, name);
                if lv_type(instance) == LV_INSTANCE {
                    return lv_get(r, core::ptr::null_mut(), name, instance);
                }
            }
        } else if modern && otype == LV_CASTLIB {
            let id = lv_id(owner);
            if d10 {
                let castlib = d10_castlib(d, id);
                if castlib.is_null() {
                    dg_error(d, c"cast library range".as_ptr(), name);
                    return 0;
                }
                if ln == LN_NAME {
                    return lv_text(r, (*castlib).name, false);
                }
            } else {
                if id < 1 || (id as u32) > u32::from((*(*d).movie).cast_count) {
                    dg_error(d, c"cast library range".as_ptr(), name);
                    return 0;
                }
                if ln == LN_NAME {
                    return lv_text(r, (*(*(*d).movie).casts.add((id - 1) as usize)).name, false);
                }
            }
            if ln == LN_NUMBER {
                return lv_num(f64::from(id));
            }
        } else if modern && otype == LV_SOUND {
            let id = lv_id(owner);
            if id < 1 || (id as u32) > dg_p_sound_channels(&(*d).profile) {
                dg_error(d, c"audio channel".as_ptr(), name);
                return 0;
            }
            let ch = (id - 1) as usize;
            if ln == LN_VOLUME {
                return lv_num(f64::from((*d).channel_volume[ch]));
            }
            if d10 && ln == LN_PAN {
                return lv_num(f64::from((*d).channel_pan[ch]));
            }
            if ln == LN_STATUS {
                let busy = (*d)
                    .platform
                    .sound_busy
                    .is_some_and(|f| f((*d).context, ch as c_uint));
                return lv_num(if busy { 1.0 } else { 0.0 });
            }
            if extended && d10 && (ln == LN_ELAPSEDTIME || ln == LN_CURRENTTIME) {
                let pos = if let (Some(sp), Some(sb)) =
                    ((*d).platform.sound_position, (*d).platform.sound_busy)
                {
                    if sb((*d).context, ch as c_uint) {
                        sp((*d).context, ch as c_uint)
                    } else {
                        0
                    }
                } else {
                    0
                };
                // D8.5 reports floating-point milliseconds even on idle
                // channels. The numeric type affects progress division.
                return if d85 { lv_float(f64::from(pos)) } else { lv_num(f64::from(pos)) };
            }
            if ln == LN_ENDTIME {
                let duration = (*d).platform.stream_duration
                    .map_or(0, |f| f((*d).context, ch as c_uint));
                let ms = if duration != 0 {
                    f64::from(duration)
                } else {
                    let m = dg_member(d, (*d).sounds[ch]);
                    if !m.is_null() && (*m).rate != 0 {
                        f64::from((*m).samples) * 1000.0 / f64::from((*m).rate)
                    } else {
                        0.0
                    }
                };
                return if d85 { lv_float(ms) } else { lv_num(ms) };
            }
            if ln == LN_MEMBER {
                let mid = (*d).sounds[ch];
                return if mid != 0 {
                    lv_make(LV_MEMBER, mid as i32)
                } else {
                    0
                };
            }
        } else if modern && otype == LV_XTRA {
            if ln == LN_NAME {
                return lv_text(r, dg_native_xtra_name(lv_id(owner) as c_uint), false);
            }
        } else if otype == LV_MEMBER || otype == LV_FIELD {
            let oid = lv_id(owner) as u32;
            let m = dg_member(d, oid);
            if modern && ln == LN_HILITE && !m.is_null() && (*m).type_ == 7 {
                return lv_num(if dg_button_hilite(d, (*m).id) { 1.0 } else { 0.0 });
            }
            if ln == LN_PATTERN {
                return lv_num(f64::from(dg_member_pattern(d, m)));
            }
            if ln == LN_SHAPETYPE {
                let sym = match crate::director::core::dg_member_shape_kind(d, m) {
                    2 => c"roundrect".as_ptr(),
                    3 => c"oval".as_ptr(),
                    4 => c"line".as_ptr(),
                    _ => c"rect".as_ptr(),
                };
                return lv_symbol(r, sym);
            }
            if ln == LN_LINEDIRECTION {
                let rev = crate::director::core::dg_member_line_direction(d, m) == 6;
                return lv_num(if rev { 1.0 } else { 0.0 });
            }
            if ln == LN_DIRECTTOSTAGE {
                return lv_num(if crate::director::core::dg_member_direct_to_stage(d, oid) {
                    1.0
                } else {
                    0.0
                });
            }
            if ln == LN_TRIMWHITESPACE {
                return lv_num(if crate::director::core::dg_member_trim_whitespace(d, oid) {
                    1.0
                } else {
                    0.0
                });
            }
            if ln == LN_SOUND {
                return lv_num(if crate::director::core::dg_member_sound_enabled(d, oid) {
                    1.0
                } else {
                    0.0
                });
            }
            if ln == LN_SCRIPTSENABLED {
                return lv_num(if crate::director::core::dg_member_scripts_enabled(d, oid, m) {
                    1.0
                } else {
                    0.0
                });
            }
            if modern && ln == LN_FILLMODE {
                let sym = if !m.is_null()
                    && !(*m).vector_shape.is_null()
                    && !(*(*m).vector_shape).filled
                {
                    c"none".as_ptr()
                } else {
                    c"solid".as_ptr()
                };
                return lv_symbol(r, sym);
            }
            if modern && ln == LN_DEFAULTRECT {
                return lv_rect(
                    r,
                    0.0,
                    0.0,
                    if !m.is_null() { f64::from((*m).width) } else { 0.0 },
                    if !m.is_null() { f64::from((*m).height) } else { 0.0 },
                );
            }
            if modern && (ln == LN_PALETTEREF || ln == LN_PALETTE) {
                return lv_symbol(r, c"systemwin".as_ptr());
            }
            if modern && ln == LN_DITHER {
                return lv_num(0.0);
            }
            if modern && ln == LN_COMMENTS {
                return lv_text(r, c"".as_ptr(), false);
            }
            if modern && ln == LN_MEMBER {
                return owner;
            }
            if modern && ln == LN_HTML {
                let txt = lv_get(r, core::ptr::null_mut(), c"text".as_ptr(), owner);
                let raw = lv_cstr(r, txt);
                let rb = cstr_bytes(raw);
                let mut buf = Vec::with_capacity(26 + rb.len());
                buf.extend_from_slice(b"<html><body>");
                buf.extend_from_slice(rb);
                buf.extend_from_slice(b"</body></html>");
                let mut html_buf = [0 as c_char; 4096];
                write_c_buf(&mut html_buf, &buf);
                return lv_text(r, html_buf.as_ptr(), false);
            }
            if dg_p_cap_text_box(&(*d).profile) {
                let mut box_value: lv_t = 0;
                if text_box_property(d, ln, oid, &mut box_value) {
                    return box_value;
                }
                if !m.is_null()
                    && ((*m).type_ == 3 || (*m).type_ == 7)
                    && dg_button_kind(m) == 0
                    && (ln == LN_RECT
                        || ln == LN_WIDTH
                        || ln == LN_HEIGHT
                        || ln == LN_BOXTYPE
                        || cstr_eq_ci(name, b"pageheight"))
                {
                    if ln == LN_BOXTYPE {
                        let mut kind = if (*m).text_box_present {
                            u32::from((*m).text_box_type)
                        } else {
                            1
                        };
                        for i in 0..(*d).field_count as usize {
                            if (*d).field_members[i] == (*m).id {
                                kind = u32::from((*d).field_box_types[i]);
                            }
                        }
                        let sym = match kind {
                            2 => c"fixed".as_ptr(),
                            3 => c"scroll".as_ptr(),
                            4 => c"limit".as_ptr(),
                            _ => c"adjust".as_ptr(),
                        };
                        return lv_symbol(r, sym);
                    }
                    let mut width: c_uint = 0;
                    let mut height: c_uint = 0;
                    let is_pageheight = cstr_eq_ci(name, b"pageheight");
                    dg_text_dimensions(d, (*m).id, !is_pageheight, &mut width, &mut height);
                    if ln == LN_RECT {
                        return lv_rect(
                            r,
                            0.0,
                            0.0,
                            f64::from(width as i32),
                            f64::from(height as i32),
                        );
                    }
                    if ln == LN_WIDTH {
                        return lv_num(f64::from(width as i32));
                    }
                    if ln == LN_HEIGHT || is_pageheight {
                        return lv_num(f64::from(height as i32));
                    }
                    return 0;
                }
            }
            if modern {
                if ln == LN_FONT {
                    let i = dg_field(d, oid);
                    return if i >= 0 {
                        lv_text(r, (*d).field_fonts[i as usize].as_ptr(), false)
                    } else {
                        0
                    };
                }
                if ln == LN_FONTSTYLE {
                    let i = dg_field(d, oid);
                    let mut face = if !m.is_null() && (*m).text_format_count != 0 {
                        u32::from((*(*m).text_formats).face)
                    } else {
                        0
                    };
                    if i >= 0 && (*d).field_face_changed[i as usize] {
                        face = u32::from((*d).field_faces[i as usize]);
                    } else if i >= 0
                        && (*d).field_text_changed[i as usize]
                        && !m.is_null()
                        && (*m).text_format_count != 0
                    {
                        face = u32::from(
                            (*(*m).text_formats.add(((*m).text_format_count - 1) as usize)).face,
                        );
                    }
                    let mut styles = [0 as lv_t; 4];
                    let mut count: usize = 0;
                    let names = [
                        c"bold".as_ptr(),
                        c"italic".as_ptr(),
                        c"underline".as_ptr(),
                        c"strikeout".as_ptr(),
                    ];
                    for (bit, &sname) in names.iter().enumerate() {
                        if (face & (1u32 << bit)) != 0 {
                            styles[count] = lv_symbol(r, sname);
                            count += 1;
                        }
                    }
                    if count == 0 {
                        styles[0] = lv_symbol(r, c"plain".as_ptr());
                        count = 1;
                    }
                    return lv_list(r, count as c_uint, styles.as_ptr(), false);
                }
                if ln == LN_FONTSIZE || ln == LN_ALIGNMENT {
                    let i = dg_field(d, oid);
                    let size = if i >= 0 && (*d).field_size_changed[i as usize] {
                        u32::from((*d).field_sizes[i as usize])
                    } else if !m.is_null() && !(*m).text_style.is_null() {
                        u32::from((*(*m).text_style).size)
                    } else {
                        12
                    };
                    let align = if i >= 0 && (*d).field_align[i as usize] != 0 {
                        u32::from((*d).field_align[i as usize]) - 1
                    } else if !m.is_null() && !(*m).text_style.is_null() {
                        u32::from((*(*m).text_style).align)
                    } else {
                        0
                    };
                    return if ln == LN_FONTSIZE {
                        lv_num(f64::from(size))
                    } else {
                        let sym = match align {
                            1 => c"center".as_ptr(),
                            2 => c"right".as_ptr(),
                            3 => c"full".as_ptr(),
                            _ => c"left".as_ptr(),
                        };
                        lv_text(r, sym, true)
                    };
                }
                if ln == LN_SCROLLTOP {
                    let i = dg_field(d, oid);
                    return lv_num(f64::from(if i >= 0 { (*d).field_scroll[i as usize] } else { 0 }));
                }
                if ln == LN_LINEHEIGHT {
                    let mut count: c_uint = 0;
                    let formats = dg_text_formats(d, oid, &mut count);
                    let i = dg_field(d, oid);
                    let mut height: c_int = if i >= 0 && (*d).field_line_space[i as usize] > 0 {
                        c_int::from((*d).field_line_space[i as usize])
                    } else if count != 0 && (*formats).line_height > 0 {
                        c_int::from((*formats).line_height)
                    } else if !m.is_null() && !(*m).text_style.is_null() {
                        c_int::from((*(*m).text_style).line_height)
                    } else {
                        12
                    };
                    if dg_p_cap_text_box(&(*d).profile) && height <= 0 {
                        if let Some(th) = (*d).platform.text_height {
                            height = th((*d).context, oid, 0);
                        }
                    }
                    if height <= 0 {
                        dg_error(
                            d,
                            c"text line measurement unavailable".as_ptr(),
                            if !m.is_null() { (*m).name } else { core::ptr::null() },
                        );
                        height = 0;
                    }
                    return lv_num(f64::from(height));
                }
                if ln == LN_TEXTHEIGHT {
                    return lv_num(f64::from(if !m.is_null() && !(*m).text_style.is_null() {
                        c_int::from((*(*m).text_style).line_height)
                    } else {
                        12
                    }));
                }
            }
            if ln == LN_TEXT {
                if extended {
                    for i in 0..(*d).field_count as usize {
                        if (*d).field_members[i] == oid {
                            return (*r).roots[DG_FIELD_TEXT_ROOT as usize + i];
                        }
                    }
                    if m.is_null() || (*m).text.is_null() {
                        return lv_text(r, c"".as_ptr(), false);
                    }
                    if (*m).text_bytes != 0 {
                        return lv_bytes(r, (*m).text as *const c_void, (*m).text_bytes);
                    }
                    if (*d).profile.version == 600 && !(*m).editable {
                        if let Some(bytes) = macroman_control_bytes(cstr_bytes((*m).text)) {
                            return lv_bytes(r, bytes.as_ptr().cast(), bytes.len() as u32);
                        }
                    }
                    return lv_text(r, (*m).text, false);
                }
                let i = dg_field(d, oid);
                return if i >= 0 {
                    (*r).roots[DG_FIELD_TEXT_ROOT as usize + i as usize]
                } else {
                    0
                };
            }
            if m.is_null() {
                if modern {
                    if ln == LN_NUMBER {
                        let num = oid & 65535;
                        if num == 0 {
                            return lv_num(-1.0);
                        }
                        let cast = dg_member_cast(d, oid);
                        return lv_num(f64::from(super::core::member_number(&(*d).profile, cast, num)));
                    }
                    if (d10 || dg_p_d8(&(*d).profile)) && ln == LN_MEMBERNUM {
                        return lv_num(-1.0);
                    }
                    if ln == LN_TYPE {
                        return lv_text(r, c"empty".as_ptr(), true);
                    }
                    if ln == LN_NAME {
                        return lv_text(r, c"".as_ptr(), false);
                    }
                    if ln == LN_WIDTH || ln == LN_HEIGHT {
                        return lv_num(0.0);
                    }
                    if ln == LN_CASTLIBNUM {
                        return lv_num(f64::from(dg_member_cast(d, oid)));
                    }
                    if ln == LN_RECT {
                        return 0;
                    }
                }
                dg_script_error(d, c"missing member".as_ptr(), c"property".as_ptr());
                return 0;
            }
            let mr = &*m;
            if modern {
                if extended && ln == LN_SIZE {
                    return lv_num(f64::from(mr.source_bytes));
                }
                if ln == LN_NAME {
                    return lv_text(r, mr.name, false);
                }
                if ln == LN_CASTLIBNUM {
                    return lv_num(f64::from(dg_member_cast(d, oid)));
                }
                if ln == LN_TYPE {
                    if dg_button_kind(m) != 0 {
                        return lv_text(r, c"button".as_ptr(), true);
                    }
                    if mr.type_ == 3 && mr.text_box_present {
                        return lv_text(r, c"field".as_ptr(), true);
                    }
                    const TYPES: [&core::ffi::CStr; 16] = [
                        c"empty",
                        c"bitmap",
                        c"filmloop",
                        c"text",
                        c"palette",
                        c"picture",
                        c"sound",
                        c"field",
                        c"shape",
                        c"movie",
                        c"video",
                        c"script",
                        c"rtf",
                        c"ole",
                        c"transition",
                        c"xtra",
                    ];
                    if d10 {
                        if mr.source_xtra == 1 {
                            return lv_text(r, c"flash".as_ptr(), true);
                        }
                        if mr.source_xtra == 2 {
                            return lv_text(r, c"vectorShape".as_ptr(), true);
                        }
                        if mr.source_xtra == 4 {
                            return lv_text(r, c"quickTimeMedia".as_ptr(), true);
                        }
                        if mr.source_xtra == 5 {
                            return lv_text(r, c"cursor".as_ptr(), true);
                        }
                    }
                    let tname = TYPES
                        .get(usize::from(mr.type_))
                        .copied()
                        .unwrap_or(c"unknown");
                    return lv_text(r, tname.as_ptr(), true);
                }
                if ln == LN_RECT {
                    let w = if dg_button_kind(m) != 0 {
                        f64::from(mr.width as i16)
                    } else {
                        f64::from(mr.width)
                    };
                    return lv_rect(r, 0.0, 0.0, w, f64::from(mr.height));
                }
                if ln == LN_LOOP {
                    return lv_num(if dg_member_looping(d, m) { 1.0 } else { 0.0 });
                }
                if ln == LN_SCRIPT {
                    return lv_make(LV_SCRIPT, oid as i32);
                }
            }
            if ln == LN_WIDTH {
                let w = if modern && dg_button_kind(m) != 0 {
                    f64::from(mr.width as i16)
                } else {
                    f64::from(mr.width)
                };
                return lv_num(w);
            }
            if ln == LN_HEIGHT {
                return lv_num(f64::from(mr.height));
            }
            if ln == LN_REGPOINT {
                return lv_point(r, f64::from(mr.reg_x), f64::from(mr.reg_y));
            }
            if ln == LN_NUMBER {
                let cast = dg_member_cast(d, oid);
                return lv_num(f64::from(
                    super::core::member_number(&(*d).profile, cast, u32::from(mr.number)),
                ));
            }
            if ln == LN_MEMBERNUM {
                return lv_num(f64::from(mr.number));
            }
        }
        if d10 {
            let mut flash: lv_t = 0;
            if d10_flash_get(d, name, owner, &mut flash) {
                return flash;
            }
        }
        if d85 && otype == LV_VOID {
            if let Some(trace) = (*d).platform.trace {
                let nb = cstr_bytes(name);
                let trimmed = &nb[..nb.len().min(64)];
                let mut buf = Vec::with_capacity(19 + trimmed.len());
                buf.extend_from_slice(b"VOID_PROPERTY_READ ");
                buf.extend_from_slice(trimmed);
                let mut text = [0 as c_char; 96];
                write_c_buf(&mut text, &buf);
                trace((*d).context, text.as_ptr());
            }
            return 0;
        }
        dg_error(d, c"unimplemented property getter".as_ptr(), name);
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_set_value(
    r: *mut lv_runtime_t,
    name: *const c_char,
    owner: lv_t,
    mut value: lv_t,
) {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let otype = lv_type(owner);
        let mut ln = lv_name_id(r, name);
        if modern {
            if otype == LV_MEMBER || otype == LV_FIELD {
                ln = format_name_id(r, name);
            }
            if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_LINEHEIGHT {
                ln = LN_FIXEDLINESPACE;
            }
            if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_HILITE {
                let m = dg_member(d, lv_id(owner) as u32);
                if !m.is_null() && (*m).type_ == 7 {
                    dg_button_set_hilite(d, (*m).id, lv_truth(r, value));
                    return;
                }
            }
            if (otype == LV_MEMBER || otype == LV_FIELD)
                && format_member_set(d, lv_id(owner) as u32, ln, value)
            {
                return;
            }
        }
        if otype == LV_MEMBER || otype == LV_FIELD {
            let m = dg_member(d, lv_id(owner) as u32);
            if !m.is_null()
                && (*m).type_ == 12
                && matches!(
                    ln,
                    LN_TEXT
                        | LN_FONT
                        | LN_FONTSIZE
                        | LN_FONTSTYLE
                        | LN_FORECOLOR
                        | LN_COLOR
                        | LN_BGCOLOR
                        | LN_BACKCOLOR
                )
            {
                dg_error(
                    d,
                    c"rich text editing requires recovered layout styles".as_ptr(),
                    name,
                );
                return;
            }
        }
        if modern
            && ln == LN_TEXT
            && (otype == LV_MEMBER || otype == LV_FIELD)
            && lv_type(value) == otype
            && lv_id(value) == lv_id(owner)
        {
            return;
        }
        if d10 && otype == LV_SPRITE && lv_id(owner) >= 0 && ((lv_id(owner) as u32) & DG_CHILD_SPRITE) != 0 {
            film_child_set(d, ln, owner, value);
            return;
        }
        if extended && d6_set(d, name, owner, value) {
            return;
        }
        if dg_p_d5(&(*d).profile) && d5_set(d, name, owner, value) {
            return;
        }
        // D6 exposes the stage as window zero. Its bgColor and the
        // stageColor property share palette lookup and the rendered color.
        if (modern && otype == LV_VOID && ln == LN_STAGECOLOR)
            || (d10 && (*d).profile.version == 600 && otype == LV_WINDOW
                && lv_id(owner) == 0 && ln == LN_BGCOLOR)
        {
            let color = lv_integer(r, value) as u32;
            let pal = dg_stage_palette(d);
            let rgb = if lv_type(value) == LV_COLOR || color > 255 || pal.is_null() {
                color & 0xffffff
            } else {
                *pal.add(color as usize)
            };
            if (*d).stage_color != rgb {
                (*d).stage_color = rgb;
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            }
            return;
        }
        if d10 && (swa_set(d, name, owner, value) || d10_set(d, name, owner, value)) {
            return;
        }
        if !d10
            && (dg_p_d8(&(*d).profile) || (otype == LV_MEMBER && ln == LN_REGPOINT))
            && dg_imaging_set(d, name, owner, value)
        {
            return;
        }
        if otype == LV_VOID {
            if ln == LN_IDLEHANDLERPERIOD {
                (*d).idle_handler_period = lv_integer(r, value);
                return;
            }
            if modern {
                if ln == LN_EXITLOCK {
                    (*d).exit_lock = lv_truth(r, value);
                    return;
                }
                if ln == LN_SEARCHCURRENTFOLDER {
                    (*d).search_current_folder = lv_truth(r, value);
                    return;
                }
                if ln == LN_SEARCHPATHS {
                    (*r).roots[0] = value;
                    return;
                }
            }
            if ln == LN_TIMER {
                (*d).timer = (*d).ticks.wrapping_sub(lv_integer(r, value) as u32);
                return;
            }
            if ln == LN_SEARCHPATH {
                (*r).roots[0] = value;
                return;
            }
            if extended
                && (ln == LN_MOUSEDOWNSCRIPT || ln == LN_KEYDOWNSCRIPT || ln == LN_KEYUPSCRIPT)
            {
                let src = cstr_bytes(lv_cstr(r, value));
                if src.len() >= 64 {
                    dg_error(d, c"input handler name".as_ptr(), c"capacity".as_ptr());
                } else if ln == LN_MOUSEDOWNSCRIPT {
                    write_c_buf(&mut (*d).mouse_down_script, src);
                } else if ln == LN_KEYDOWNSCRIPT {
                    write_c_buf(&mut (*d).key_down_script, src);
                } else {
                    write_c_buf(&mut (*d).key_up_script, src);
                }
                return;
            }
            if ln == LN_MOUSEUPSCRIPT {
                write_c_buf(&mut (*d).mouse_up_script, cstr_bytes(lv_cstr(r, value)));
                return;
            }
            if ln == LN_SOUNDLEVEL {
                (*d).sound_level = lv_integer(r, value);
                return;
            }
            if ln == LN_COLORDEPTH {
                (*d).color_depth = lv_integer(r, value);
                return;
            }
            if ln == LN_FLOATPRECISION {
                (*d).float_precision = lv_integer(r, value);
                return;
            }
            if ln == LN_CURSOR {
                dg_cursor_set(d, &mut (*d).cursor, value);
                return;
            }
            if ln == LN_MOVIERATE {
                if lv_number(r, value) != 1.0 {
                    dg_error(d, c"unsupported movie rate".as_ptr(), c"value".as_ptr());
                }
                return;
            }
            if matches!(
                ln,
                LN_IDLELOADMODE
                    | LN_PRELOADEVENTABORT
                    | LN_IDLELOADTAG
                    | LN_IDLEREADCHUNKSIZE
                    | LN_CENTERSTAGE
            ) {
                return;
            }
            if modern && ln == LN_ALERTHOOK {
                return;
            }
        } else if otype == LV_SPRITE {
            if dg_p_d7(&(*d).profile) && ln == LN_COLOR && lv_type(value) != LV_COLOR {
                dg_script_error(d, c"Color expected".as_ptr(), name);
                return;
            }
            let s = dg_sprite(d, owner);
            if s.is_null() {
                return;
            }
            dg_sprite_changed(d, lv_id(owner) as c_uint);
            let sr = &mut *s;
            if ln == LN_PUPPET {
                sr.puppet = lv_truth(r, value);
                if !sr.puppet {
                    sr.auto_mask = 0;
                    sr.moveable = 0;
                }
                return;
            }
            if ln == LN_CURSOR {
                dg_cursor_set(d, &mut sr.cursor, value);
                return;
            }
            if dg_p_cap_constraints(&(*d).profile) && ln == LN_CONSTRAINT {
                if lv_type(value) == LV_MEMBER {
                    let limit = dg_p_sprite_limit(&(*d).profile) as usize;
                    let target = lv_id(value) as u32;
                    for i in 1..limit {
                        if (*d).sprites[i].value.member == target {
                            sr.constraint = i as i32;
                            break;
                        }
                    }
                } else {
                    sr.constraint = lv_integer(r, value);
                }
                return;
            }
            if ln == LN_CASTNUM || ln == LN_MEMBERNUM || ln == LN_MEMBER {
                let (value, library) = if ((*d).profile.version == 600
                    || dg_p_d7_or_d10(&(*d).profile))
                    && ln == LN_MEMBERNUM
                    && lv_type(value) == LV_NUMBER
                {
                    super::core::member_num_args(d, sr.value.member, value)
                } else {
                    (value, 0)
                };
                let ref_val = dg_reference(r, c"member".as_ptr(), value, library);
                dg_set_member(s, lv_id(ref_val) as u32);
                if dg_p_d5(&(*d).profile) {
                    d5_media_init(d, s);
                }
                if modern {
                    dg_event_channel_changed(d, lv_id(owner) as c_uint);
                }
                (*s).auto_mask |= DG_MEMBER;
                (*s).value.type_ = 16;
                let m = dg_member(d, (*s).value.member);
                if m.is_null() || matches!((*m).type_, 4 | 6 | 11 | 14) {
                    (*s).value.type_ = 0;
                }
                if extended && !m.is_null() && (*m).type_ == 1 && ((*m).width == 0 || (*m).height == 0) {
                    (*s).value.type_ = 0;
                }
                if !m.is_null() && !(*s).stretch && (*m).width != 0 && (!modern || dg_button_kind(m) == 0) {
                    (*s).value.width = (*m).width as i16;
                    (*s).value.height = (*m).height as i16;
                }
                return;
            }
            if modern {
                if ln == LN_TYPE {
                    sr.value.type_ = lv_integer(r, value) as u8;
                    sr.auto_mask |= DG_TYPE;
                    return;
                }
                if ln == LN_LOCZ {
                    sr.value.loc_z = lv_integer(r, value) as i16;
                    return;
                }
                if ln == LN_ROTATION {
                    sr.value.rotation = (lv_number(r, value) * 100.0) as i32;
                    sr.auto_mask |= DG_ROTATION;
                    return;
                }
                if ln == LN_SKEW {
                    sr.value.skew = (lv_number(r, value) * 100.0) as i32;
                    sr.auto_mask |= DG_SKEW;
                    return;
                }
                if ln == LN_INK {
                    sr.value.ink = lv_integer(r, value) as u8;
                    sr.auto_mask |= DG_INK;
                    return;
                }
                if ln == LN_FLIPH {
                    sr.flip_h = lv_truth(r, value);
                    sr.auto_mask |= DG_AUTO_FLIP_H;
                    return;
                }
                if ln == LN_FLIPV {
                    sr.flip_v = lv_truth(r, value);
                    sr.auto_mask |= DG_AUTO_FLIP_V;
                    return;
                }
                if ln == LN_SCRIPTINSTANCELIST {
                    (*r).roots[(DG_BEHAVIOR_ROOT as usize) + (lv_id(owner) as usize)] = value;
                    if (*d).profile.version == 1000 && lv_type(value) == LV_LIST {
                        for i in 1..=lv_count(r, value) {
                            let behavior = lv_at(r, value, i);
                            if lv_type(behavior) == LV_INSTANCE {
                                crate::c_abi::lv_set(
                                    r,
                                    core::ptr::null_mut(),
                                    c"spritenum".as_ptr(),
                                    behavior,
                                    lv_num(f64::from(lv_id(owner))),
                                );
                            }
                        }
                    }
                    dg_event_channel_changed(d, lv_id(owner) as c_uint);
                    return;
                }
                if ln == LN_QUAD {
                    if lv_type(value) != LV_LIST || lv_count(r, value) != 4 {
                        dg_error(d, c"sprite quad".as_ptr(), c"requires four points".as_ptr());
                        return;
                    }
                    for i in 0..4usize {
                        let point = lv_at(r, value, (i + 1) as c_uint);
                        if lv_type(point) != LV_LIST || lv_count(r, point) != 2 {
                            dg_error(
                                d,
                                c"sprite quad".as_ptr(),
                                c"requires point coordinates".as_ptr(),
                            );
                            return;
                        }
                        sr.quad[2 * i] = (lv_number(r, lv_at(r, point, 1)) - f64::from(sr.value.x)) as f32;
                        sr.quad[2 * i + 1] =
                            (lv_number(r, lv_at(r, point, 2)) - f64::from(sr.value.y)) as f32;
                    }
                    sr.custom_quad = true;
                    sr.stretch = true;
                    sr.auto_mask |= DG_SIZE | DG_POSITION | DG_ROTATION | DG_SKEW;
                    return;
                }
                if ln == LN_RECT {
                    if (lv_type(value) != LV_LIST && lv_type(value) != LV_PROPLIST)
                        || lv_count(r, value) < 4
                    {
                        return;
                    }
                    sr.custom_quad = false;
                    let l = lv_integer(r, lv_at(r, value, 1));
                    let t = lv_integer(r, lv_at(r, value, 2));
                    let w = (lv_integer(r, lv_at(r, value, 3)) - l) as i16;
                    let h = (lv_integer(r, lv_at(r, value, 4)) - t) as i16;
                    sr.value.width = w;
                    sr.value.height = h;
                    sr.stretch = true;
                    let m = dg_member(d, sr.value.member);
                    sr.value.x = (l
                        + if !m.is_null() && (*m).width != 0 {
                            i32::from((*m).reg_x) * i32::from(w) / i32::from((*m).width)
                        } else {
                            i32::from(w) / 2
                        }) as i16;
                    sr.value.y = (t
                        + if !m.is_null() && (*m).height != 0 {
                            i32::from((*m).reg_y) * i32::from(h) / i32::from((*m).height)
                        } else {
                            i32::from(h) / 2
                        }) as i16;
                    sr.auto_mask |= DG_SIZE | DG_POSITION;
                    return;
                }
            }
            if ln == LN_VISIBLE {
                sr.visible = lv_truth(r, value);
                return;
            }
            if ln == LN_STRETCH {
                sr.stretch = lv_truth(r, value);
                return;
            }
            if ln == LN_TRAILS {
                sr.trails = lv_truth(r, value);
                return;
            }
            if ln == LN_MOVEABLESPRITE {
                sr.moveable = u8::from(lv_truth(r, value));
                sr.auto_mask |= DG_MOVEABLE;
                return;
            }
            if matches!(ln, LN_LOC | LN_LOCH | LN_LOCV) {
                // Director 8.5 keeps the existing location for a VOID value.
                if ln == LN_LOC && d85 && lv_type(value) == LV_VOID {
                    return;
                }
                // Projectors round fractional axes and point components. A scalar
                // assigned to loc has its own coercion, as do dimensions and edges.
                let round = dg_p_d7(&(*d).profile) || dg_p_d8(&(*d).profile) || d85;
                let coordinate = |v| crate::lingo::checked_integer(
                    r, v, round && crate::c_helpers::lv_is_float(v),
                );
                let (x, y) = match ln {
                    LN_LOCH => (coordinate(value), i32::from(sr.value.y)),
                    LN_LOCV => (i32::from(sr.value.x), coordinate(value)),
                    _ if lv_type(value) == LV_NUMBER => {
                        let v = lv_integer(r, value);
                        (v, v)
                    }
                    _ => (coordinate(lv_at(r, value, 1)), coordinate(lv_at(r, value, 2))),
                };
                if !(*r).failed {
                    dg_set_position(d, s, x, y);
                    (*s).auto_mask |= DG_POSITION;
                }
                return;
            }
            if modern
                && matches!(
                    ln,
                    LN_ORIGINMODE | LN_ORIGINH | LN_ORIGINV | LN_SCALEMODE | LN_TWEENED
                )
            {
                return;
            }
            if ln == LN_MOVIERATE {
                d5_media_init(d, s);
                (*s).video_rate = lv_number(r, value);
                return;
            }
            if (d10 && ln == LN_BLENDLEVEL)
                || ln == LN_BLEND
                || ln == LN_WIDTH
                || ln == LN_HEIGHT
                || ln == LN_LINESIZE
                || ln == LN_FORECOLOR
                || (modern && (ln == LN_COLOR || ln == LN_BACKCOLOR || ln == LN_BGCOLOR))
                || ln == LN_LEFT
                || ln == LN_RIGHT
                || ln == LN_TOP
                || ln == LN_BOTTOM
            {
                let mut v = lv_integer(r, value);
                if d10 && ln == LN_BLENDLEVEL {
                    ln = LN_BLEND;
                    v = v.clamp(0, 255);
                    v = (v * 100 + 127) / 255;
                }
                if ln == LN_BLEND {
                    v = v.clamp(0, 100);
                    (*s).value.blend = v as u8;
                    (*s).auto_mask |= DG_BLEND;
                    (*s).value.thickness |= DG_HAS_BLEND as u8;
                    return;
                }
                if ln == LN_WIDTH {
                    (*s).value.width = v as i16;
                    (*s).stretch = true;
                    (*s).auto_mask |= DG_WIDTH;
                    return;
                }
                if ln == LN_HEIGHT {
                    (*s).value.height = v as i16;
                    (*s).stretch = true;
                    (*s).auto_mask |= DG_HEIGHT;
                    return;
                }
                if ln == LN_LINESIZE {
                    v = v.clamp(0, 14);
                    (*s).value.thickness = ((*s).value.thickness & !15u8) | ((v + 1) as u8);
                    (*s).auto_mask |= DG_THICKNESS;
                    return;
                }
                if ln == LN_FORECOLOR || (modern && ln == LN_COLOR) {
                    (*s).value.fore = v as u8;
                    if modern {
                        (*s).value.fore_rgb = (v as u32) & 0xffffff;
                        if lv_type(value) == LV_COLOR || v > 255 {
                            (*s).value.flags |= 16;
                        } else {
                            (*s).value.flags &= !16;
                        }
                    }
                    (*s).auto_mask |= DG_FORE;
                    return;
                }
                if modern && (ln == LN_BACKCOLOR || ln == LN_BGCOLOR) {
                    (*s).value.back = v as u8;
                    (*s).value.back_rgb = (v as u32) & 0xffffff;
                    if lv_type(value) == LV_COLOR || v > 255 {
                        (*s).value.flags |= 32;
                    } else {
                        (*s).value.flags &= !32;
                    }
                    (*s).auto_mask |= DG_BACK;
                    return;
                }
                let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
                dg_bounds(d, lv_id(owner) as c_uint, &mut l, &mut t, &mut rr, &mut b);
                let cx = i32::from((*s).value.x);
                let cy = i32::from((*s).value.y);
                if ln == LN_LEFT {
                    dg_set_position(d, s, cx + v - l, cy);
                    (*s).auto_mask |= DG_POSITION;
                    return;
                }
                if ln == LN_RIGHT {
                    dg_set_position(d, s, cx + v - rr, cy);
                    (*s).auto_mask |= DG_POSITION;
                    return;
                }
                if ln == LN_TOP {
                    dg_set_position(d, s, cx, cy + v - t);
                    (*s).auto_mask |= DG_POSITION;
                    return;
                }
                if ln == LN_BOTTOM {
                    dg_set_position(d, s, cx, cy + v - b);
                    (*s).auto_mask |= DG_POSITION;
                    return;
                }
            }
            if extended {
                let instance = dg_behavior_property(d, lv_id(owner) as c_uint, name);
                if lv_type(instance) == LV_INSTANCE {
                    lv_set(r, core::ptr::null_mut(), name, instance, value);
                    return;
                }
            }
        } else if modern && otype == LV_SOUND {
            let sound_max = dg_p_sound_channels(&(*d).profile);
            let oid = lv_id(owner);
            if ln == LN_VOLUME && oid >= 1 && (oid as u32) <= sound_max {
                let volume = crate::lingo::checked_integer(
                    r, value, d85 && crate::c_helpers::lv_is_float(value),
                );
                if (*r).failed {
                    return;
                }
                let ch = (oid - 1) as usize;
                dg_cancel_fade(d, ch as c_uint);
                (*d).channel_volume[ch] = volume.clamp(0, 255) as u16;
                return;
            }
            if d10 && ln == LN_PAN && oid >= 1 && (oid as u32) <= sound_max {
                let pan = crate::lingo::checked_integer(
                    r, value, d85 && crate::c_helpers::lv_is_float(value),
                );
                if (*r).failed {
                    return;
                }
                (*d).channel_pan[(oid - 1) as usize] = pan.clamp(-100, 100) as i8;
                return;
            }
        } else if otype == LV_MEMBER || otype == LV_FIELD {
            let oid = lv_id(owner) as u32;
            (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
            if dg_p_cap_text_box(&(*d).profile) && text_box_set(d, ln, oid, value) {
                return;
            }
            if ln == LN_PATTERN {
                let m = dg_member(d, oid);
                let pattern = lv_integer(r, value);
                if m.is_null() || (*m).type_ != 8 || !(1..=64).contains(&pattern) {
                    dg_error(d, c"invalid shape pattern".as_ptr(), name);
                    return;
                }
                if pattern > 56 && dg_shape_texture(d, m, pattern as c_uint).is_null() {
                    dg_error(d, c"missing shape texture pattern asset".as_ptr(), name);
                    return;
                }
                let i = dg_field(d, (*m).id);
                if i >= 0 {
                    (*d).field_patterns[i as usize] = pattern as u8;
                }
                return;
            }
            if ln == LN_SHAPETYPE {
                let m = dg_member(d, oid);
                if m.is_null() || (*m).type_ != 8 {
                    return;
                }
                let raw = lv_cstr(r, value);
                let kind: u16 = if cstr_eq_ci(raw, b"rect") {
                    1
                } else if cstr_eq_ci(raw, b"roundrect") {
                    2
                } else if cstr_eq_ci(raw, b"oval") {
                    3
                } else if cstr_eq_ci(raw, b"line") {
                    4
                } else {
                    match lv_integer(r, value) {
                        1 => 1,
                        2 => 2,
                        3 => 3,
                        4 => 4,
                        _ => {
                            dg_error(d, c"invalid shapeType".as_ptr(), raw);
                            return;
                        }
                    }
                };
                crate::director::core::dg_member_set_shape_kind(d, (*m).id, kind);
                return;
            }
            if ln == LN_LINEDIRECTION {
                let m = dg_member(d, oid);
                if m.is_null() || (*m).type_ != 8 {
                    return;
                }
                let dir: u8 = if lv_integer(r, value) != 0 { 6 } else { 5 };
                crate::director::core::dg_member_set_line_direction(d, (*m).id, dir);
                return;
            }
            if ln == LN_DIRECTTOSTAGE {
                crate::director::core::dg_member_set_direct_to_stage(d, oid, lv_truth(r, value));
                return;
            }
            if ln == LN_TRIMWHITESPACE {
                crate::director::core::dg_member_set_trim_whitespace(d, oid, lv_truth(r, value));
                return;
            }
            if ln == LN_SOUND {
                crate::director::core::dg_member_set_sound_enabled(d, oid, lv_truth(r, value));
                return;
            }
            if ln == LN_SCRIPTSENABLED {
                crate::director::core::dg_member_set_scripts_enabled(d, oid, lv_truth(r, value));
                return;
            }
            if modern {
                if ln == LN_SCROLLTOP {
                    let i = dg_field(d, oid);
                    let scroll = lv_integer(r, value);
                    if i >= 0 {
                        (*d).field_scroll[i as usize] = scroll.max(0);
                    }
                    return;
                }
                if ln == LN_FONT {
                    let i = dg_field(d, oid);
                    let font = cstr_bytes(lv_cstr(r, value));
                    if font.len() >= 64 {
                        dg_error(d, c"font name capacity".as_ptr(), c"exceeded".as_ptr());
                        return;
                    }
                    if i >= 0 {
                        write_c_buf(&mut (*d).field_fonts[i as usize], font);
                        (*d).field_font_changed[i as usize] = true;
                    }
                    return;
                }
                if ln == LN_FONTSIZE
                    || ln == LN_ALIGNMENT
                    || ln == LN_FONTSTYLE
                    || ln == LN_BOXTYPE
                {
                    let i = dg_field(d, oid);
                    if i < 0 {
                        return;
                    }
                    let idx = i as usize;
                    if ln == LN_FONTSIZE {
                        let size = lv_integer(r, value);
                        if !(1..=255).contains(&size) {
                            dg_error(d, c"font size range".as_ptr(), name);
                            return;
                        }
                        (*d).field_sizes[idx] = size as u8;
                        (*d).field_size_changed[idx] = true;
                    } else if ln == LN_ALIGNMENT {
                        let align = lv_cstr(r, value);
                        (*d).field_align[idx] = if cstr_eq_ci(align, b"center") {
                            2
                        } else if cstr_eq_ci(align, b"right") {
                            3
                        } else if cstr_eq_ci(align, b"full") {
                            4
                        } else {
                            1
                        };
                    } else if ln == LN_FONTSTYLE {
                        if lv_type(value) != LV_LIST {
                            dg_error(d, c"fontStyle requires a style list".as_ptr(), name);
                            return;
                        }
                        let mut face: u8 = 0;
                        let count = lv_count(r, value);
                        for n in 1..=count {
                            let style = lv_cstr(r, lv_at(r, value, n));
                            if cstr_eq_ci(style, b"plain") {
                                continue;
                            }
                            if cstr_eq_ci(style, b"bold") {
                                face |= 1;
                            } else if cstr_eq_ci(style, b"italic") {
                                face |= 2;
                            } else if cstr_eq_ci(style, b"underline") {
                                face |= 4;
                            } else if cstr_eq_ci(style, b"strikeout") {
                                face |= 8;
                            } else {
                                dg_error(d, c"unsupported text fontStyle".as_ptr(), style);
                                return;
                            }
                        }
                        (*d).field_faces[idx] = face;
                        (*d).field_face_changed[idx] = true;
                    } else if let Some(trace) = (*d).platform.trace {
                        trace((*d).context, c"TEXT_BOX_NATIVE_LAYOUT".as_ptr());
                    }
                    return;
                }
                if ln == LN_LOOP {
                    let m = dg_member(d, oid);
                    if m.is_null()
                        || ((*m).type_ != 6
                            && (!d10 || (!dg_is_video(m) && (*m).source_xtra != 1)))
                    {
                        dg_error(
                            d,
                            c"loop property requires sound or video member".as_ptr(),
                            name,
                        );
                        return;
                    }
                    let mut i = 0usize;
                    while i < (*d).loop_count as usize && (*d).loop_members[i] != (*m).id {
                        i += 1;
                    }
                    if i == (*d).loop_count as usize {
                        if i >= 64 {
                            dg_error(
                                d,
                                c"sound member override capacity".as_ptr(),
                                c"exceeded".as_ptr(),
                            );
                            return;
                        }
                        (*d).loop_members[i] = (*m).id;
                        (*d).loop_count += 1;
                    }
                    (*d).loop_values[i] = lv_truth(r, value);
                    return;
                }
            }
            if ln == LN_PURGEPRIORITY || ln == LN_PRELOADTIME {
                return;
            }
            if d10 {
                if matches!(
                    ln,
                    LN_STATIC
                        | LN_PLAYBACKMODE
                        | LN_PAUSEDATSTART
                        | LN_CLICKMODE
                        | LN_EVENTPASSMODE
                        | LN_OBEYSCOREROTATION
                        | LN_FIXEDRATE
                        | LN_QUALITY
                        | LN_SCALEMODE
                        | LN_CHARSPACING
                        | LN_FIXEDLINESPACE
                        | LN_KERNING
                        | LN_ANTIALIAS
                        | LN_ANTIALIASTHRESHOLD
                        | LN_MARGIN
                        | LN_BOXDROPSHADOW
                        | LN_DROPSHADOW
                        | LN_BOTTOMSPACING
                        | LN_CLOSED
                        | LN_CURVATURE
                        | LN_FLASHRECT
                        | LN_ORIGINPOINT
                        | LN_FILLMODE
                        | LN_DEFAULTRECT
                        | LN_PALETTEREF
                        | LN_PALETTE
                        | LN_DITHER
                ) {
                    return;
                }
                if matches!(
                    ln,
                    LN_COLOR
                        | LN_STROKECOLOR
                        | LN_FILLCOLOR
                        | LN_BGCOLOR
                        | LN_BACKCOLOR
                        | LN_STROKEWIDTH
                ) {
                    let text_member = dg_member(d, oid);
                    if ln != LN_COLOR
                        || text_member.is_null()
                        || ((*text_member).type_ != 3 && (*text_member).type_ != 7)
                    {
                        return;
                    }
                }
            }
            if ln == LN_FORECOLOR || ln == LN_COLOR {
                let i = dg_field(d, oid);
                if i >= 0 {
                    (*r).roots[DG_FIELD_COLOR_ROOT as usize + i as usize] = value;
                }
                return;
            }
            if ln == LN_TEXT {
                let i = dg_field(d, oid);
                if modern {
                    let mut tracking: lv_t = 0;
                    if i >= 0 && format_member_get(d, oid, LN_CHARSPACING, &mut tracking) {
                        let spacing = lv_integer(r, tracking);
                        if spacing != 0 || (*d).field_spacing_changed[i as usize] {
                            (*d).field_char_spacing[i as usize] = spacing as i16;
                            (*d).field_spacing_changed[i as usize] = true;
                        }
                    }
                    format_clear(d, oid);
                }
                if i >= 0 {
                    let idx = i as usize;
                    if lv_type(value) == LV_VOID {
                        value = lv_text(r, c"".as_ptr(), false);
                    } else if lv_type(value) != LV_STRING {
                        if !lv_format(
                            r,
                            value,
                            (*r).text_scratch.as_mut_ptr(),
                            (*r).text_scratch.len(),
                        ) {
                            dg_error(d, c"field text conversion exceeds capacity".as_ptr(), name);
                            return;
                        }
                        value = lv_text(r, (*r).text_scratch.as_ptr(), false);
                    }
                    value = lv_text_utf8(r, value);
                    (*r).roots[DG_FIELD_TEXT_ROOT as usize + idx] = value;
                    if modern {
                        (*d).field_text_changed[idx] = true;
                        if (*d).field_spacing_changed[idx] || (*d).field_line_space[idx] > 0 {
                            let m = dg_member(d, oid);
                            let text = lv_cstr(r, value);
                            if !m.is_null() {
                                let units = format_units(text, cstr_bytes(text).len());
                                let _ = format_apply(
                                    d,
                                    m,
                                    0,
                                    units,
                                    LN_CHARSPACING,
                                    lv_num(f64::from((*d).field_char_spacing[idx])),
                                );
                            }
                        }
                    }
                }
                return;
            }
        }
        if d10
            && (otype == LV_STRING || otype == LV_SYMBOL)
            && matches!(
                ln,
                LN_COLOR
                    | LN_FORECOLOR
                    | LN_CHARSPACING
                    | LN_FONT
                    | LN_FONTSIZE
                    | LN_FONTSTYLE
                    | LN_BGCOLOR
            )
        {
            return;
        }
        if d10 && d10_flash_set(d, name, owner, value) {
            return;
        }
        if d85 && otype == LV_VOID {
            if let Some(trace) = (*d).platform.trace {
                let nb = cstr_bytes(name);
                let trimmed = &nb[..nb.len().min(64)];
                let mut buf = Vec::with_capacity(20 + trimmed.len());
                buf.extend_from_slice(b"VOID_PROPERTY_WRITE ");
                buf.extend_from_slice(trimmed);
                let mut text = [0 as c_char; 96];
                write_c_buf(&mut text, &buf);
                trace((*d).context, text.as_ptr());
            }
            return;
        }
        dg_error(d, c"unimplemented property setter".as_ptr(), name);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_basename(mut path: *const c_char) -> *const c_char {
    unsafe {
        let mut base = path;
        while *path != 0 {
            let b = *path as u8;
            if b == b'/' || b == b'\\' || b == b':' {
                base = path.add(1);
            }
            path = path.add(1);
        }
        base
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_frame_number(d: *mut dg_runtime_t, value: lv_t) -> c_uint {
    unsafe {
        if lv_type(value) == LV_NUMBER {
            return lv_integer((*d).values, value) as c_uint;
        }
        let name = lv_cstr((*d).values, value);
        let mv = &*(*d).movie;
        if lv_type(value) == LV_SYMBOL
            && (cstr_eq_ci(name, b"next")
                || cstr_eq_ci(name, b"previous")
                || cstr_eq_ci(name, b"loop"))
        {
            let mut current: u32 = 1;
            let mut last: u32 = 1;
            let mut next: u32 = 0;
            let mut previous: u32 = 1;
            for i in 0..mv.label_count as usize {
                let f = u32::from((*mv.labels.add(i)).frame);
                if f > last {
                    last = f;
                }
                if f <= (*d).frame && f > current {
                    current = f;
                }
                if f > (*d).frame && (next == 0 || f < next) {
                    next = f;
                }
            }
            for i in 0..mv.label_count as usize {
                let f = u32::from((*mv.labels.add(i)).frame);
                if f < current && f > previous {
                    previous = f;
                }
            }
            return if cstr_eq_ci(name, b"next") {
                if next != 0 { next } else { last }
            } else if cstr_eq_ci(name, b"loop") {
                current
            } else {
                previous
            };
        }
        if cstr_eq_ci(name, b"loop") {
            for i in 0..mv.label_count as usize {
                let lbl = &*mv.labels.add(i);
                if cstr_eq_ci_ptr(lbl.name, name) {
                    return u32::from(lbl.frame);
                }
            }
        }
        for i in 0..mv.label_count as usize {
            let lbl = &*mv.labels.add(i);
            if cstr_eq_ci_ptr(lbl.name, name) {
                return u32::from(lbl.frame);
            }
        }
        if dg_p_d85(&(*d).profile) {
            if let Some(trace) = (*d).platform.trace {
                let nb = cstr_bytes(name);
                let trimmed = &nb[..nb.len().min(40)];
                let mut buf = Vec::with_capacity(14 + trimmed.len());
                buf.extend_from_slice(b"LABEL_UNKNOWN ");
                buf.extend_from_slice(trimmed);
                let mut report = [0 as c_char; 64];
                write_c_buf(&mut report, &buf);
                trace((*d).context, report.as_ptr());
            }
            return 0;
        }
        dg_script_error(d, c"unknown frame label".as_ptr(), name);
        0
    }
}

unsafe fn file_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if argc == 1 && (cstr_eq_ci(name, b"directoryexists") || cstr_eq_ci(name, b"createdirectory"))
        {
            let ok = (*d).platform.directory.is_some_and(|dir| {
                dir(
                    (*d).context,
                    lv_cstr(r, args[0]),
                    cstr_eq_ci(name, b"createdirectory"),
                )
            });
            *out = lv_num(if ok { 0.0 } else { -1.0 });
            return true;
        }
        if argc == 1 && cstr_eq_ci(name, b"directorytolist") {
            *out = 0;
            if let Some(dir) = (*d).platform.directory {
                if !dir((*d).context, lv_cstr(r, args[0]), false) {
                    return true;
                }
            }
            *out = lv_list(r, 0, core::ptr::null(), false);
            (*r).roots[DG_SCRATCH_ROOT as usize] = *out;
            if let Some(nth) = (*d).platform.nth_file {
                let mut i: c_int = 1;
                loop {
                    let entry = nth((*d).context, lv_cstr(r, args[0]), i);
                    if entry.is_null() || *entry == 0 {
                        break;
                    }
                    let txt = lv_text(r, entry, false);
                    lv_set_at(r, *out, i as c_uint, txt);
                    i += 1;
                }
            }
            return true;
        }
        if argc == 1 && cstr_eq_ci(name, b"fileexists") {
            if let Some(exists) = (*d).platform.file_exists {
                *out = lv_num(if exists((*d).context, lv_cstr(r, args[0])) {
                    0.0
                } else {
                    -1.0
                });
                return true;
            }
            let mut length: c_uint = 0;
            let mut data = vec![0 as c_char; 32768];
            let ok = (*d).platform.read_file.is_some_and(|rf| {
                rf(
                    (*d).context,
                    lv_cstr(r, args[0]),
                    data.as_mut_ptr(),
                    data.len() as c_uint,
                    &mut length,
                )
            });
            *out = lv_num(if ok { 0.0 } else { -1.0 });
            return true;
        }
        if cstr_eq(name, b"fileio") {
            if argc != 3 || !cstr_eq_ci(lv_cstr(r, args[0]), b"mnew") {
                dg_error(d, c"invalid FileIO".as_ptr(), c"constructor".as_ptr());
                return true;
            }
            let mode = lv_cstr(r, args[1]);
            let mut file = lv_cstr(r, args[2]);
            if !(*d).platform.file_paths {
                file = dg_basename(file);
            }
            if cstr_bytes(file).len() >= (*d).file_names[0].len() {
                dg_error(d, c"invalid save filename".as_ptr(), file);
                return true;
            }
            for i in 0..4usize {
                if !(*d).files[i].used {
                    let f = &mut (*d).files[i];
                    core::ptr::write_bytes(f, 0, 1);
                    write_c_buf(&mut (*d).file_names[i], cstr_bytes(file));
                    f.write = cstr_eq_ci(mode, b"write") || cstr_eq_ci(mode, b"append");
                    f.append = cstr_eq_ci(mode, b"append");
                    if !f.write {
                        let ok = (*d).platform.read_file.is_some_and(|rf| {
                            rf(
                                (*d).context,
                                file,
                                f.data.as_mut_ptr(),
                                f.data.len() as c_uint,
                                &mut f.length,
                            )
                        });
                        if !ok {
                            return true;
                        }
                    }
                    if f.append {
                        if let Some(rf) = (*d).platform.read_file {
                            rf(
                                (*d).context,
                                file,
                                f.data.as_mut_ptr(),
                                f.data.len() as c_uint,
                                &mut f.length,
                            );
                        }
                    }
                    f.used = true;
                    f.position = if f.append { f.length } else { 0 };
                    *out = lv_make(LV_FILE, i as i32);
                    return true;
                }
            }
            dg_error(d, c"save handle capacity".as_ptr(), c"exceeded".as_ptr());
            return true;
        }
        if !cstr_eq(name, b"file_method") {
            return false;
        }
        let fid = if argc >= 1 { lv_id(args[0]) } else { -1 };
        if argc < 2 || !(0..4).contains(&fid) || !(*d).files[fid as usize].used {
            dg_error(d, c"invalid FileIO".as_ptr(), c"handle".as_ptr());
            return true;
        }
        let fidx = fid as usize;
        let f = &mut (*d).files[fidx];
        let method = lv_cstr(r, args[1]);
        if cstr_eq_ci(method, b"mdispose") {
            if f.write {
                let ok = (*d).platform.write_file.is_some_and(|wf| {
                    wf(
                        (*d).context,
                        (*d).file_names[fidx].as_ptr(),
                        f.data.as_ptr(),
                        f.length,
                    )
                });
                if !ok {
                    *out = lv_text(r, c"FAIL".as_ptr(), true);
                    dg_error(
                        d,
                        c"save write failed".as_ptr(),
                        (*d).file_names[fidx].as_ptr(),
                    );
                }
            }
            f.used = false;
            return true;
        }
        if cstr_eq_ci(method, b"mreadline") || cstr_eq_ci(method, b"mreadfile") {
            let start = f.position;
            if cstr_eq_ci(method, b"mreadfile") {
                f.position = f.length;
            } else {
                while f.position < f.length
                    && f.data[f.position as usize] as u8 != b'\r'
                    && f.data[f.position as usize] as u8 != b'\n'
                {
                    f.position += 1;
                }
            }
            let end = f.position;
            let saved = if (end as usize) < f.data.len() {
                let s = f.data[end as usize];
                f.data[end as usize] = 0;
                Some(s)
            } else {
                None
            };
            *out = lv_bytes(
                r,
                f.data.as_ptr().add(start as usize) as *const c_void,
                end - start,
            );
            if let Some(s) = saved {
                f.data[end as usize] = s;
            }
            if f.position < f.length && f.data[f.position as usize] as u8 == b'\r' {
                f.position += 1;
            }
            if f.position < f.length && f.data[f.position as usize] as u8 == b'\n' {
                f.position += 1;
            }
            return true;
        }
        if cstr_eq_ci(method, b"mwritestring") && argc == 3 && f.write {
            let text = lv_cstr(r, args[2]);
            let n = lv_byte_count(r, args[2]) as usize;
            if n >= f.data.len().saturating_sub(f.position as usize) {
                dg_error(d, c"save file capacity".as_ptr(), c"exceeded".as_ptr());
                return true;
            }
            core::ptr::copy_nonoverlapping(text, f.data.as_mut_ptr().add(f.position as usize), n + 1);
            f.position += n as c_uint;
            f.length = f.position;
            return true;
        }
        dg_error(d, c"unsupported FileIO method".as_ptr(), method);
        true
    }
}

unsafe fn d8_file_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let r = (*d).values;
        if argc == 0 || a.is_null() {
            return false;
        }
        let args = core::slice::from_raw_parts(a, argc as usize);
        if lv_type(args[0]) != LV_FILE {
            return false;
        }
        let fid = lv_id(args[0]);
        if !(0..4).contains(&fid) || !(*d).files[fid as usize].used {
            dg_error(d, c"invalid FileIO".as_ptr(), c"handle".as_ptr());
            return true;
        }
        let fidx = fid as usize;
        let f = &mut (*d).files[fidx];
        let filename_buf = &mut (*d).file_names[fidx];
        if cstr_eq_ci(name, b"status") {
            *out = lv_num(f64::from(f.status));
            return true;
        }
        if cstr_eq_ci(name, b"error") {
            *out = lv_text(
                r,
                if f.status != 0 {
                    c"File unavailable".as_ptr()
                } else {
                    c"".as_ptr()
                },
                false,
            );
            return true;
        }
        if cstr_eq_ci(name, b"filename") {
            *out = lv_text(r, filename_buf.as_ptr(), false);
            return true;
        }
        if cstr_eq_ci(name, b"getfinderinfo") {
            *out = lv_text(r, c"".as_ptr(), false);
            return true;
        }
        if cstr_eq_ci(name, b"setfinderinfo") {
            *out = lv_num(0.0);
            return true;
        }
        let is_open = cstr_eq_ci(name, b"openfile");
        let is_create = cstr_eq_ci(name, b"createfile");
        if is_open || is_create {
            if argc < 2 {
                dg_error(d, c"FileIO filename".as_ptr(), name);
                return true;
            }
            let mut base = lv_cstr(r, args[1]);
            if !(*d).platform.file_paths {
                base = dg_basename(base);
            }
            let bb = cstr_bytes(base);
            if bb.is_empty() || bb.len() >= filename_buf.len() {
                f.status = -37;
                return true;
            }
            write_c_buf(filename_buf, bb);
            f.position = 0;
            f.length = 0;
            f.dirty = false;
            if is_create {
                let ok = (*d)
                    .platform
                    .write_file
                    .is_some_and(|wf| wf((*d).context, filename_buf.as_ptr(), c"".as_ptr(), 0));
                f.status = if ok { 0 } else { -37 };
                f.opened = false;
            } else {
                f.opened = (*d).platform.read_file.is_some_and(|rf| {
                    rf(
                        (*d).context,
                        filename_buf.as_ptr(),
                        f.data.as_mut_ptr(),
                        (f.data.len() - 1) as c_uint,
                        &mut f.length,
                    )
                });
                if dg_p_d10(&(*d).profile) {
                    let folder = (*d)
                        .platform
                        .data_folder
                        .map(|df| df((*d).context))
                        .unwrap_or(core::ptr::null());
                    if !f.opened && !folder.is_null() {
                        if let Some(rd) = (*d).platform.read_data {
                            let fb = cstr_bytes(folder);
                            let base_fn = cstr_bytes(dg_basename(filename_buf.as_ptr()));
                            let mut shipped_vec = Vec::with_capacity(fb.len() + 1 + base_fn.len());
                            shipped_vec.extend_from_slice(fb);
                            shipped_vec.push(b'/');
                            for &b in base_fn {
                                shipped_vec.push(b.to_ascii_uppercase());
                            }
                            let mut shipped = [0 as c_char; 96];
                            write_c_buf(&mut shipped, &shipped_vec);
                            f.opened = rd(
                                (*d).context,
                                shipped.as_ptr(),
                                f.data.as_mut_ptr(),
                                (f.data.len() - 1) as c_uint,
                                &mut f.length,
                            );
                            if !f.opened {
                                let sb = cstr_bytes(shipped.as_ptr()).to_vec();
                                let stem_start = fb.len() + 1;
                                if let Some(dot_pos) = sb.iter().rposition(|&b| b == b'.') {
                                    if dot_pos > stem_start + 8 {
                                        let mut short_vec = Vec::with_capacity(sb.len());
                                        short_vec.extend_from_slice(&sb[..stem_start + 8]);
                                        short_vec.extend_from_slice(&sb[dot_pos..]);
                                        write_c_buf(&mut shipped, &short_vec);
                                        f.opened = rd(
                                            (*d).context,
                                            shipped.as_ptr(),
                                            f.data.as_mut_ptr(),
                                            (f.data.len() - 1) as c_uint,
                                            &mut f.length,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                f.status = if f.opened { 0 } else { -37 };
                f.write = argc < 3 || lv_integer(r, args[2]) != 1;
                f.data[f.length as usize] = 0;
            }
            *out = lv_num(f64::from(f.status));
            return true;
        }
        let is_close = cstr_eq_ci(name, b"closefile");
        let is_dispose = cstr_eq_ci(name, b"dispose");
        if is_close || is_dispose {
            if f.dirty {
                let ok = (*d).platform.write_file.is_some_and(|wf| {
                    wf(
                        (*d).context,
                        filename_buf.as_ptr(),
                        f.data.as_ptr(),
                        f.length,
                    )
                });
                if !ok {
                    f.status = -37;
                }
            }
            f.dirty = false;
            f.opened = false;
            if is_dispose {
                f.used = false;
            }
            *out = lv_num(f64::from(f.status));
            return true;
        }
        if cstr_eq_ci(name, b"delete") {
            let ok = (*d)
                .platform
                .write_file
                .is_some_and(|wf| wf((*d).context, filename_buf.as_ptr(), c"".as_ptr(), 0));
            f.status = if ok { 0 } else { -37 };
            f.opened = false;
            f.dirty = false;
            f.length = 0;
            f.position = 0;
            *out = lv_num(f64::from(f.status));
            return true;
        }
        if cstr_eq_ci(name, b"getlength") {
            *out = lv_num(f64::from(if f.opened { f.length } else { 0 }));
            return true;
        }
        if cstr_eq_ci(name, b"getposition") {
            *out = lv_num(f64::from(f.position));
            return true;
        }
        if cstr_eq_ci(name, b"setposition") {
            let position = if argc > 1 { lv_integer(r, args[1]) } else { -1 };
            if position < 0 || (position as u32) > f.length {
                f.status = -37;
            } else {
                f.position = position as c_uint;
            }
            *out = lv_num(f64::from(f.status));
            return true;
        }
        if cstr_eq_ci(name, b"readtoken") {
            if !f.opened || f.position >= f.length {
                *out = lv_text(r, c"".as_ptr(), false);
                return true;
            }
            let skip_b = if argc > 1 {
                cstr_bytes(lv_cstr(r, args[1]))
            } else {
                b""
            };
            let break_b = if argc > 2 {
                cstr_bytes(lv_cstr(r, args[2]))
            } else {
                b""
            };
            while f.position < f.length && !skip_b.is_empty() {
                let c = f.data[f.position as usize] as u8;
                if c == 0 || skip_b.contains(&c) {
                    f.position += 1;
                } else {
                    break;
                }
            }
            let begin = f.position;
            while f.position < f.length {
                if !break_b.is_empty() {
                    let c = f.data[f.position as usize] as u8;
                    if c == 0 || break_b.contains(&c) {
                        break;
                    }
                }
                f.position += 1;
            }
            if f.position < f.length && skip_b.is_empty() {
                f.position += 1;
            }
            *out = lv_bytes(
                r,
                f.data.as_ptr().add(begin as usize) as *const c_void,
                f.position - begin,
            );
            return true;
        }
        let is_readfile = cstr_eq_ci(name, b"readfile");
        let is_readline = cstr_eq_ci(name, b"readline");
        let is_readword = cstr_eq_ci(name, b"readword");
        let is_readchar = cstr_eq_ci(name, b"readchar");
        if is_readfile || is_readline || is_readword || is_readchar {
            if !f.opened {
                *out = lv_text(r, c"".as_ptr(), false);
                return true;
            }
            let begin = f.position;
            while f.position < f.length {
                let ch = f.data[f.position as usize] as u8;
                if is_readchar {
                    f.position += 1;
                    break;
                }
                if !is_readfile && (ch == b'\r' || ch == b'\n' || (is_readword && ch == b' ')) {
                    break;
                }
                f.position += 1;
            }
            let end = f.position;
            let saved = f.data[end as usize];
            f.data[end as usize] = 0;
            *out = lv_bytes(
                r,
                f.data.as_ptr().add(begin as usize) as *const c_void,
                end - begin,
            );
            f.data[end as usize] = saved;
            if !is_readchar && f.position < f.length && f.data[f.position as usize] as u8 == b'\r' {
                f.position += 1;
            }
            if !is_readchar
                && f.position < f.length
                && (f.data[f.position as usize] as u8 == b'\n'
                    || (is_readword && f.data[f.position as usize] as u8 == b' '))
            {
                f.position += 1;
            }
            return true;
        }
        if cstr_eq_ci(name, b"writestring") {
            if argc < 2 || !f.write {
                f.status = -37;
                return true;
            }
            let text = lv_cstr(r, args[1]);
            let length = lv_byte_count(r, args[1]) as usize;
            if length >= f.data.len().saturating_sub(f.position as usize) {
                dg_error(d, c"save file capacity".as_ptr(), c"exceeded".as_ptr());
                return true;
            }
            core::ptr::copy_nonoverlapping(text, f.data.as_mut_ptr().add(f.position as usize), length);
            f.position += length as c_uint;
            if f.length < f.position {
                f.length = f.position;
            }
            f.data[f.length as usize] = 0;
            f.dirty = true;
            f.opened = true;
            f.status = 0;
            *out = lv_num(0.0);
            return true;
        }
        false
    }
}

unsafe extern "C" fn send_sprite_step(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let locals = (*f).locals;
        let l0 = *locals;
        let count = if lv_type(l0) == LV_LIST {
            lv_count(r, l0)
        } else {
            0
        };
        let event = lv_cstr(r, *locals.add(1));
        while (*f).pc < count {
            (*f).pc += 1;
            let instance = lv_at(r, *locals, (*f).pc);
            (*d).current_event_sprite = lv_integer(r, *locals.add(2)) as u16;
            if lv_start_method(
                r,
                instance,
                event,
                lv_integer(r, *locals.add(4)) as c_uint,
                locals.add(6),
            ) {
                *locals.add(5) = lv_num(2.0);
                return LV_CALL;
            }
        }
        (*d).current_event_sprite = lv_integer(r, *locals.add(3)) as u16;
        if !lv_truth(r, *locals.add(5)) {
            *locals.add(5) = lv_num(1.0);
            for i in 0..(*d).loaded_count as usize {
                if lv_start(
                    r,
                    (*(*d).loaded[i]).code,
                    event,
                    0,
                    lv_integer(r, *locals.add(4)) as c_uint,
                    locals.add(6),
                ) {
                    *locals.add(5) = lv_num(2.0);
                    return LV_CALL;
                }
            }
        }
        if lv_integer(r, *locals.add(5)) != 2 {
            (*r).result = 0;
        }
        LV_RETURN
    }
}

unsafe extern "C" fn send_all_step(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let locals = (*f).locals;
        if (*f).pc != 0 && lv_type((*r).result) != LV_VOID {
            *locals.add((LV_LOCALS - 1) as usize) = (*r).result;
        }
        let limit = dg_p_sprite_limit(&(*d).profile);
        loop {
            (*f).pc += 1;
            let channel = (*f).pc as usize;
            if (*f).pc >= limit {
                (*r).result = *locals.add((LV_LOCALS - 1) as usize);
                return LV_RETURN;
            }
            // In D7 a drag handler may broadcast before its first mouseDown
            // poll. Do not spend the held input tick resuming empty channels.
            // Keep normal broadcast pacing elsewhere, including D8.5 where
            // sendSprite can itself deliver a pending beginSprite.
            if !dg_p_d7(&(*d).profile) || !(*d).mouse_down {
                break;
            }
            let receivers = (*r).roots[DG_BEHAVIOR_ROOT as usize + channel];
            if lv_type(receivers) == LV_LIST && lv_count(r, receivers) != 0 {
                break;
            }
        }
        let mut args = [0 as lv_t; LV_LOCALS as usize];
        args[0] = lv_num(f64::from((*f).pc));
        args[1] = *locals;
        let count = lv_integer(r, *locals.add(1)) as c_uint;
        if count != 0 {
            core::ptr::copy_nonoverlapping(locals.add(2), args.as_mut_ptr().add(2), count as usize);
        }
        lv_invoke(r, f, c"sendsprite".as_ptr(), count + 2, args.as_ptr())
    }
}

struct SyncHandler(lv_handler_t);
unsafe impl Sync for SyncHandler {}
struct SyncMovie(lv_movie_t);
unsafe impl Sync for SyncMovie {}

static SEND_ALL_HANDLER: SyncHandler = SyncHandler(lv_handler_t {
    name: c"dispatch".as_ptr(),
    member: 0,
    cast: core::ptr::null(),
    kind: c"MovieScript".as_ptr(),
    arguments: LV_LOCALS,
    locals: LV_LOCALS,
    entry: 0,
    step: Some(send_all_step),
    local_names: core::ptr::null(),
    property_count: 0,
    property_names: core::ptr::null(),
    code: core::ptr::null(),
    code_size: 0,
});

static SEND_ALL_MOVIE: SyncMovie = SyncMovie(lv_movie_t {
    name: c"<sendAllSprites>".as_ptr(),
    count: 1,
    handlers: &SEND_ALL_HANDLER.0,
    names: core::ptr::null(),
    doubles: core::ptr::null(),
    handler_order: core::ptr::null(),
    handler_buckets: core::ptr::null(),
    bucket_count: 0,
});

static SEND_SPRITE_HANDLER: SyncHandler = SyncHandler(lv_handler_t {
    name: c"dispatch".as_ptr(),
    member: 0,
    cast: core::ptr::null(),
    kind: c"MovieScript".as_ptr(),
    arguments: LV_LOCALS,
    locals: LV_LOCALS,
    entry: 0,
    step: Some(send_sprite_step),
    local_names: core::ptr::null(),
    property_count: 0,
    property_names: core::ptr::null(),
    code: core::ptr::null(),
    code_size: 0,
});

static SEND_SPRITE_MOVIE: SyncMovie = SyncMovie(lv_movie_t {
    name: c"<sendSprite>".as_ptr(),
    count: 1,
    handlers: &SEND_SPRITE_HANDLER.0,
    names: core::ptr::null(),
    doubles: core::ptr::null(),
    handler_order: core::ptr::null(),
    handler_buckets: core::ptr::null(),
    bucket_count: 0,
});

// Keep class identity separate from the position bytes in each Xtra slot.
const ENGINE_XTRA: i32 = 13;
const ENGINE_INSTANCE_START: i32 = 14;
const SUMO_XTRA: i32 = 18;
const ACKER_XTRA: i32 = 19;
const THRON_XTRA: i32 = 20;
const ENGINE_CLASS_BYTE: usize = 126;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_call_value(
    r: *mut lv_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
    yield_: *mut bool,
) -> bool {
    unsafe {
        let ln = lv_name_id(r, name);
        let mut d = (*r).context as *mut dg_runtime_t;
        let modern = dg_p_modern(&(*d).profile);
        let extended = dg_p_extended(&(*d).profile);
        let d10 = dg_p_d10(&(*d).profile);
        let d85 = dg_p_d85(&(*d).profile);
        let sound_max = dg_p_sound_channels(&(*d).profile);
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if d85 && argc > 0 && lv_type(args[0]) == LV_XTRA {
            let xid = lv_id(args[0]);
            if matches!(xid, ENGINE_XTRA | SUMO_XTRA | ACKER_XTRA | THRON_XTRA)
                && ln == LN_NEW
                && argc == 1
            {
                for i in 0..(*d).engine.len() {
                    let instance = ENGINE_INSTANCE_START + i as i32;
                    if !lv_has_reference(r, LV_XTRA, instance) {
                        (*d).engine[i].fill(0);
                        (*d).engine[i][ENGINE_CLASS_BYTE] = xid as u8;
                        *out = lv_make(LV_XTRA, instance);
                        return true;
                    }
                }
                dg_error(d, c"Engine instance capacity".as_ptr(), c"exceeded".as_ptr());
                return true;
            }
            if (ENGINE_INSTANCE_START..SUMO_XTRA).contains(&xid) && argc <= 2 {
                let number;
                let arg = if argc == 2 && lv_type(args[1]) == LV_NUMBER {
                    number = lv_integer(r, args[1]).to_string();
                    Some(number.as_bytes())
                } else {
                    args.get(1).map(|&a| cstr_bytes(lv_cstr(r, a)))
                };
                let state = &mut (*d).engine[(xid - ENGINE_INSTANCE_START) as usize];
                let class = state[ENGINE_CLASS_BYTE];
                let selector = cstr_bytes(name);
                let result = match i32::from(class) {
                    SUMO_XTRA => super::variant_engine::sumo(state, selector, arg),
                    ACKER_XTRA => super::variant_engine::acker(state, selector, arg),
                    THRON_XTRA => super::variant_engine::thron(state, selector, arg),
                    ENGINE_XTRA => super::engine::call(state, selector, arg),
                    _ => None,
                };
                state[ENGINE_CLASS_BYTE] = class;
                if let Some(text) = result {
                    let mut buf = [0; 512];
                    write_c_buf(&mut buf, text.as_bytes());
                    *out = lv_text(r, buf.as_ptr(), false);
                } else {
                    dg_error(d, c"unsupported Engine operation or position".as_ptr(), name);
                }
                return true;
            }
        }
        if d10 {
            if window_tell(d, ln, argc, a) {
                return true;
            }
            d = window_access_target(d, if argc != 0 { args[0] } else { 0 });
            if !(*d).window_parent.is_null()
                && matches!(
                    ln,
                    LN_SOUND_PLAYFILE
                        | LN_SOUNDBUSY
                        | LN_PUPPETSOUND
                        | LN_SOUND_STOP
                        | LN_SOUND_FADEIN
                        | LN_SOUND_FADEOUT
                )
            {
                d = dg_sound_host(d);
            }
        }
        if modern && (ln == LN_HILITE_CHUNK || ln == LN_HILITE) {
            if argc != 1 {
                dg_error(
                    d,
                    c"hilite argument count".as_ptr(),
                    c"expected one member or text range".as_ptr(),
                );
                return true;
            }
            return format_hilite(d, args[0]);
        }
        if dg_user_files_call(d, name, argc, a, out, yield_) {
            return true;
        }
        if d10 && (swa_call(d, name, argc, a, out) || d10_call(d, name, argc, a, out)) {
            return true;
        }
        if !d10 && dg_p_d8(&(*d).profile) && dg_imaging_call(d, name, argc, a, out) {
            return true;
        }
        if argc == 0 && (ln == LN_TICKS || ln == LN_MILLISECONDS || ln == LN_KEY) {
            if ln == LN_KEY {
                let text = [
                    if dg_p_cap_keyboard(&(*d).profile) {
                        (*d).key_character as c_char
                    } else {
                        0
                    },
                    0,
                ];
                *out = lv_text(r, text.as_ptr(), false);
            } else {
                *out = lv_num(if ln == LN_TICKS {
                    f64::from((*d).ticks)
                } else {
                    ((*d).clock / 60000) as f64
                });
            }
            return true;
        }
        if extended && d6_call(d, name, argc, a, out) {
            return true;
        }
        if dg_p_d5(&(*d).profile) && d5_call(d, name, argc, a, out) {
            return true;
        }

        macro_rules! arity {
            ($n:expr) => {
                if argc != ($n) {
                    dg_error(d, c"argument count".as_ptr(), name);
                    return true;
                }
            };
        }

        if modern {
            if d8_file_call(d, name, argc, a, out) {
                return true;
            }
            if ln == LN_SCROLLBYLINE {
                arity!(2);
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
                let oid = lv_id(args[0]) as u32;
                let m = dg_member(d, oid);
                let i = dg_field(d, oid);
                let line = if !m.is_null() && !(*m).text_style.is_null() {
                    i64::from((*(*m).text_style).line_height)
                } else {
                    12
                };
                if i >= 0 {
                    let scroll = i64::from((*d).field_scroll[i as usize])
                        + i64::from(lv_integer(r, args[1])) * line;
                    (*d).field_scroll[i as usize] = scroll.clamp(0, 65535) as c_int;
                }
                return true;
            }
            if dg_p_cap_keyboard(&(*d).profile) && ln == LN_KEYPRESSED {
                arity!(1);
                let mut down = false;
                if lv_type(args[0]) == LV_NUMBER {
                    let code = lv_integer(r, args[0]);
                    if (0..128).contains(&code) {
                        let u = code as usize;
                        down = ((*d).keys_down[u >> 5] & (1u32 << (u & 31))) != 0;
                    }
                } else if lv_type(args[0]) == LV_STRING {
                    let key = cstr_bytes(lv_cstr(r, args[0]));
                    if key.len() == 1 {
                        let target = key[0].to_ascii_lowercase();
                        for code in 0..128usize {
                            if ((*d).keys_down[code >> 5] & (1u32 << (code & 31))) != 0
                                && (*d).key_chars[code].to_ascii_lowercase() == target
                            {
                                down = true;
                            }
                        }
                    }
                } else {
                    dg_error(
                        d,
                        c"keyPressed argument".as_ptr(),
                        c"requires a character or key code".as_ptr(),
                    );
                }
                *out = lv_num(if down { 1.0 } else { 0.0 });
                return true;
            }
            if dg_p_cap_keyboard(&(*d).profile) && ln == LN_BGALLKEYS {
                arity!(0);
                let mut codes = [0 as lv_t; 128];
                let mut n = 0usize;
                for code in 0..128usize {
                    if ((*d).keys_down[code >> 5] & (1u32 << (code & 31))) == 0 {
                        continue;
                    }
                    // KeyPoll returns Windows VK codes when machineType = 256.
                    let vk: i32 = match code {
                        123 => 37, // Left
                        124 => 39, // Right
                        126 => 38, // Up
                        125 => 40, // Down
                        49 => 32,  // Space
                        36 => 13,  // Return
                        53 => 27,  // Escape
                        51 => 8,   // Backspace
                        48 => 9,   // Tab
                        _ => {
                            let ch = (*d).key_chars[code];
                            if ch.is_ascii_alphanumeric() {
                                i32::from(ch.to_ascii_uppercase())
                            } else {
                                code as i32
                            }
                        }
                    };
                    codes[n] = lv_num(f64::from(vk));
                    n += 1;
                }
                *out = lv_list(r, n as c_uint, codes.as_ptr(), false);
                return true;
            }
            if ln == LN_ZOOMBOX {
                return true;
            }
            if ln == LN_CASTLIB {
                arity!(1);
                *out = dg_reference(r, c"castlib".as_ptr(), args[0], 0);
                return true;
            }
            if extended && ln == LN_SENDALLSPRITES {
                if argc == 0 || argc > LV_LOCALS - 5 {
                    dg_error(d, c"sendAllSprites arguments".as_ptr(), c"capacity".as_ptr());
                    return true;
                }
                let mut call_args = [0 as lv_t; LV_LOCALS as usize];
                call_args[0] = args[0];
                call_args[1] = lv_num(f64::from(argc - 1));
                for i in 1..argc as usize {
                    call_args[i + 1] = args[i];
                }
                lv_start(
                    r,
                    &SEND_ALL_MOVIE.0,
                    c"dispatch".as_ptr(),
                    0,
                    argc + 1,
                    call_args.as_ptr(),
                );
                return true;
            }
            if ln == LN_SENDSPRITE {
                if argc < 2 || argc > LV_LOCALS {
                    dg_error(d, c"sendSprite arguments".as_ptr(), name);
                    return true;
                }
                let send_channel: i64 = if d10 && lv_type(args[0]) == LV_SPRITE {
                    i64::from(lv_id(args[0]))
                } else {
                    i64::from(lv_integer(r, args[0]))
                };
                if send_channel < 0
                    || (send_channel as u64) >= u64::from(dg_p_sprite_limit(&(*d).profile))
                {
                    *out = 0;
                    return true;
                }
                let source = cstr_bytes(lv_cstr(r, args[1]));
                if source.len() >= 80 {
                    dg_error(d, c"sendSprite event capacity".as_ptr(), name);
                    return true;
                }
                let mut event = [0 as c_char; 80];
                for (i, &b) in source.iter().enumerate() {
                    event[i] = b.to_ascii_lowercase() as c_char;
                }
                event[source.len()] = 0;
                let channel = send_channel as u32;
                let previous = u32::from((*d).current_event_sprite);
                let mut list = (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
                if d10
                    && channel == 0
                    && (lv_type(list) != LV_LIST || lv_count(r, list) == 0)
                    && (*d).score[0].script != 0
                {
                    let frame_member = (*d).score[0].script;
                    let frame_movie = dg_loaded(d, dg_id_file(frame_member));
                    let frame_cast = dg_id_cast(frame_member);
                    if !frame_movie.is_null()
                        && frame_cast != 0
                        && frame_cast <= u32::from((*frame_movie).cast_count)
                    {
                        (*d).current_event_sprite = 0;
                        let extra_ptr = if argc > 2 { a.add(2) } else { core::ptr::null() };
                        if lv_start_cast_args(
                            r,
                            (*frame_movie).code,
                            event.as_ptr(),
                            frame_member & 65535,
                            (*(*frame_movie).casts.add((frame_cast - 1) as usize)).name,
                            argc - 2,
                            extra_ptr,
                        ) {
                            *out = 0;
                            return true;
                        }
                        (*d).current_event_sprite = previous as u16;
                    }
                }
                if extended {
                    if d85
                        && channel > 0
                        && (*d).begin_pending[channel as usize]
                        && !cstr_eq_ci(event.as_ptr(), b"beginsprite")
                    {
                        dg_dispatch_begin_sprite(d, channel);
                        if (*r).failed {
                            return true;
                        }
                        list = (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
                    }
                    if argc > LV_LOCALS - 4 {
                        dg_error(
                            d,
                            c"sendSprite arguments".as_ptr(),
                            c"continuation capacity".as_ptr(),
                        );
                        return true;
                    }
                    let mut call_args = [0 as lv_t; LV_LOCALS as usize];
                    call_args[0] = list;
                    call_args[1] = args[1];
                    call_args[2] = lv_num(f64::from(channel));
                    call_args[3] = lv_num(f64::from(previous));
                    call_args[4] = lv_num(f64::from(argc - 2));
                    let from_send_all = (*r).depth != 0
                        && (*r).frames[((*r).depth - 1) as usize].movie == &SEND_ALL_MOVIE.0;
                    call_args[5] = lv_num(if from_send_all { 1.0 } else { 0.0 });
                    for i in 2..argc as usize {
                        call_args[i + 4] = args[i];
                    }
                    lv_start(
                        r,
                        &SEND_SPRITE_MOVIE.0,
                        c"dispatch".as_ptr(),
                        0,
                        argc + 4,
                        call_args.as_ptr(),
                    );
                    return true;
                }
                let mut handled = false;
                let count = if lv_type(list) == LV_LIST {
                    lv_count(r, list)
                } else {
                    0
                };
                for i in 1..=count {
                    if (*r).failed {
                        break;
                    }
                    let instance = lv_at(r, list, i);
                    let script = if lv_type(instance) == LV_INSTANCE {
                        lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), instance)
                    } else {
                        instance
                    };
                    let mut owner_mv: *const lv_movie_t = core::ptr::null();
                    if dg_resolve_script(r, script, event.as_ptr(), &mut owner_mv).is_null() {
                        continue;
                    }
                    (*d).current_event_sprite = channel as u16;
                    let caller = if (*r).depth != 0 {
                        &mut (*r).frames[((*r).depth - 1) as usize] as *mut lv_frame_t
                    } else {
                        core::ptr::null_mut()
                    };
                    let extra_ptr = if argc > 2 { a.add(2) } else { core::ptr::null() };
                    *out = lv_call_method(r, caller, event.as_ptr(), instance, argc - 2, extra_ptr);
                    handled = true;
                }
                (*d).current_event_sprite = previous as u16;
                if !handled {
                    let mut owner_mv = (*(*d).movie).code;
                    let mut h = lv_find(r, owner_mv, event.as_ptr(), 0);
                    for i in 1..(*d).loaded_count as usize {
                        if !h.is_null() {
                            break;
                        }
                        owner_mv = (*(*d).loaded[i]).code;
                        h = lv_find(r, owner_mv, event.as_ptr(), 0);
                    }
                    if !h.is_null() {
                        let mut caller: lv_frame_t = core::mem::zeroed();
                        caller.movie = owner_mv;
                        let extra_ptr = if argc > 2 { a.add(2) } else { core::ptr::null() };
                        *out = lv_call(r, &mut caller, event.as_ptr(), argc - 2, extra_ptr);
                    }
                }
                return true;
            }
            if ln == LN_PRELOAD && argc != 0 && lv_type(args[0]) == LV_MEMBER {
                *out = lv_num(0.0);
                return true;
            }
            if ln == LN_BREAKLOOP && argc == 1 && lv_type(args[0]) == LV_SOUND {
                let channel = lv_id(args[0]);
                if channel < 1 || (channel as u32) > sound_max {
                    dg_error(d, c"audio channel".as_ptr(), name);
                } else if let Some(brk) = (*d).platform.sound_break_loop {
                    brk((*d).context, (channel - 1) as c_uint);
                } else {
                    dg_error(d, c"sound loop release service unavailable".as_ptr(), name);
                }
                return true;
            }
            if (ln == LN_FADEIN || ln == LN_FADEOUT || ln == LN_FADETO)
                && argc != 0
                && lv_type(args[0]) == LV_SOUND
            {
                let minimum = if ln == LN_FADETO { 2 } else { 1 };
                let channel = lv_id(args[0]);
                if argc < minimum
                    || argc > minimum + 1
                    || channel < 1
                    || (channel as u32) > sound_max
                {
                    dg_error(d, c"audio fade arguments".as_ptr(), name);
                    return true;
                }
                let ms = if argc > minimum {
                    lv_integer(r, args[minimum as usize])
                } else {
                    1000
                };
                if ms < 0 {
                    dg_error(d, c"audio fade range".as_ptr(), name);
                    return true;
                }
                let ch = (channel - 1) as u32;
                let current = u32::from((*d).channel_volume[ch as usize]);
                let target = if ln == LN_FADETO {
                    lv_integer(r, args[1])
                } else if ln == LN_FADEIN {
                    current as i32
                } else {
                    0
                }
                .clamp(0, 255) as u32;
                let ticks = ((ms as u64) * 60 + 999) / 1000;
                dg_start_fade(
                    d,
                    ch,
                    if ln == LN_FADEIN { 0 } else { current },
                    target,
                    ticks as u32,
                    false,
                );
                return true;
            }
            if ln == LN_SOUND_FADEOUT || ln == LN_SOUND_FADEIN {
                if !(1..=2).contains(&argc) {
                    dg_error(d, c"audio fade arguments".as_ptr(), name);
                    return true;
                }
                let channel = lv_integer(r, args[0]);
                let duration = if argc > 1 {
                    lv_integer(r, args[1])
                } else {
                    (900 / if (*d).tempo != 0 { (*d).tempo } else { 30 }) as i32
                };
                if channel < 1 || (channel as u32) > sound_max || duration < 0 {
                    dg_error(d, c"audio fade range".as_ptr(), name);
                    return true;
                }
                let ch = (channel - 1) as u32;
                dg_cancel_fade(d, ch);
                let volume = u32::from((*d).channel_volume[ch as usize]);
                dg_start_fade(
                    d,
                    ch,
                    if ln == LN_SOUND_FADEIN { 0 } else { volume },
                    if ln == LN_SOUND_FADEIN { volume } else { 0 },
                    duration as u32,
                    ln == LN_SOUND_FADEOUT,
                );
                return true;
            }
            if ln == LN_SOUND {
                arity!(1);
                let channel = lv_integer(r, args[0]);
                if channel < 1 || (channel as u32) > sound_max {
                    dg_error(d, c"audio channel".as_ptr(), name);
                }
                *out = lv_make(LV_SOUND, channel);
                return true;
            }
            if ln == LN_STOP && argc == 1 && lv_type(args[0]) == LV_SOUND {
                let ch = (lv_id(args[0]) as u32).wrapping_sub(1);
                if ch >= sound_max {
                    dg_error(d, c"audio channel".as_ptr(), name);
                    return true;
                }
                dg_cancel_fade(d, ch);
                let ci = ch as usize;
                (*d).sounds[ci] = 0;
                (*d).sound_puppet[ci] = false;
                (*d).sound_serial[ci] = (*d).sound_serial[ci].wrapping_add(1);
                if d85 {
                    (*d).sound_chain[ci] = false;
                }
                dg_play_member(d, ch, core::ptr::null());
                return true;
            }
            if ln == LN_ISPASTCUEPOINT && argc == 2 {
                let ch_num = if lv_type(args[0]) == LV_SOUND {
                    lv_id(args[0])
                } else {
                    lv_integer(r, args[0])
                };
                let smax = dg_p_sound_channels(&(*d).profile);
                if ch_num < 1 || (ch_num as u32) > smax {
                    *out = lv_num(0.0);
                    return true;
                }
                let ch = (ch_num - 1) as usize;
                let m = dg_member(d, (*d).sounds[ch]);
                if m.is_null() || (*m).cue_count == 0 {
                    *out = lv_num(0.0);
                    return true;
                }
                let pos = (*d)
                    .platform
                    .sound_position
                    .map(|sp| sp((*d).context, ch as c_uint))
                    .unwrap_or(0);
                let mut passed = false;
                if lv_type(args[1]) == LV_NUMBER {
                    let idx = lv_integer(r, args[1]);
                    if idx >= 1 && (idx as u32) <= u32::from((*m).cue_count) {
                        let cue = &*(*m).cues.add((idx - 1) as usize);
                        passed = pos >= cue.milliseconds
                            || ((*d).cue_state[ch].serial == (*d).sound_serial[ch]
                                && u32::from((*d).cue_state[ch].next) >= idx as u32);
                    }
                } else {
                    let cue_name = lv_cstr(r, args[1]);
                    for i in 0..(*m).cue_count as usize {
                        let cue = &*(*m).cues.add(i);
                        if !cue.name.is_null() && cstr_eq_ci_ptr(cue.name, cue_name) {
                            passed = pos >= cue.milliseconds
                                || ((*d).cue_state[ch].serial == (*d).sound_serial[ch]
                                    && usize::from((*d).cue_state[ch].next) > i);
                            break;
                        }
                    }
                }
                *out = lv_num(if passed { 1.0 } else { 0.0 });
                return true;
            }
            if ln == LN_XTRA {
                arity!(1);
                let xtra = if lv_type(args[0]) == LV_NUMBER {
                    c"".as_ptr()
                } else {
                    lv_cstr(r, args[0])
                };
                let id: i32 = if lv_type(args[0]) == LV_NUMBER {
                    dg_native_xtra_index(&(*d).profile, lv_integer(r, args[0]) as c_uint) as i32
                } else if cstr_eq_ci(xtra, b"fileio") {
                    1
                } else if cstr_eq_ci(xtra, b"glu32") {
                    2
                } else if d85 && cstr_eq_ci(xtra, b"engine") {
                    ENGINE_XTRA
                } else if d85 && cstr_eq_ci(xtra, b"sumo") {
                    SUMO_XTRA
                } else if d85 && cstr_eq_ci(xtra, b"acker") {
                    ACKER_XTRA
                } else if d85 && cstr_eq_ci(xtra, b"thron") {
                    THRON_XTRA
                } else if d85 && cstr_eq_ci(xtra, b"xmlparser") {
                    3
                } else if d85 && cstr_eq_ci(xtra, b"vlist") {
                    4
                } else if d85 && cstr_eq_ci(xtra, b"amplitude") {
                    5
                } else if d10 && cstr_eq_ci(xtra, b"mui") {
                    7
                } else if d10 && cstr_eq_ci(xtra, b"sharpexport") {
                    8
                } else if d10 && cstr_eq_ci(xtra, b"directimage") {
                    9
                } else if d10 && cstr_eq_ci(xtra, b"paintx") {
                    10
                } else if d10 && cstr_eq_ci(xtra, b"keypoll") {
                    11
                } else if d10 && cstr_eq_ci(xtra, b"filextra4") {
                    12
                } else {
                    0
                };
                if id == 0 {
                    if d10 {
                        if let Some(trace) = (*d).platform.trace {
                            let xb = cstr_bytes(xtra);
                            let trimmed = &xb[..xb.len().min(64)];
                            let mut buf = Vec::with_capacity(17 + trimmed.len());
                            buf.extend_from_slice(b"XTRA_UNAVAILABLE ");
                            buf.extend_from_slice(trimmed);
                            let mut text = [0 as c_char; 96];
                            write_c_buf(&mut text, &buf);
                            trace((*d).context, text.as_ptr());
                        }
                        *out = 0;
                        return true;
                    }
                    dg_error(d, c"unsupported Xtra".as_ptr(), xtra);
                }
                *out = lv_make(LV_XTRA, id);
                return true;
            }
            if d85 && ln == LN_NEW && argc == 2 && lv_type(args[0]) == LV_XTRA && lv_id(args[0]) == 4
            {
                let pairs = [
                    lv_symbol(r, c"vlistfile".as_ptr()),
                    lv_text(r, d10_path_base(lv_cstr(r, args[1])), false),
                ];
                *out = lv_list(r, 2, pairs.as_ptr(), true);
                return true;
            }
            if d10
                && ln == LN_NEW
                && argc == 2
                && lv_type(args[0]) == LV_XTRA
                && lv_id(args[0]) == 9
            {
                *out = args[0];
                return true;
            }
            if ln == LN_NEW && argc == 1 && lv_type(args[0]) == LV_XTRA {
                let xid = lv_id(args[0]);
                if d10 && matches!(xid, 7 | 8 | 9 | 10 | 11 | 12) {
                    *out = args[0];
                    return true;
                }
                if d85 && xid == 3 {
                    let pairs = [
                        lv_symbol(r, c"child".as_ptr()),
                        lv_list(r, 0, core::ptr::null(), false),
                        lv_symbol(r, c"xmlerror".as_ptr()),
                        0,
                    ];
                    *out = lv_list(r, 4, pairs.as_ptr(), true);
                    return true;
                }
                if xid == 2 {
                    *out = args[0];
                    return true;
                }
                if d85 && xid == 5 {
                    (*d).amp_resolution = 15;
                    *out = args[0];
                    return true;
                }
                if xid == 1 {
                    for i in 0..4usize {
                        if (*d).files[i].used
                            && !(*d).files[i].opened
                            && !(*d).files[i].dirty
                            && !lv_has_reference(r, LV_FILE, i as i32)
                        {
                            (*d).files[i].used = false;
                        }
                    }
                    for i in 0..4usize {
                        if !(*d).files[i].used {
                            core::ptr::write_bytes(&mut (*d).files[i], 0, 1);
                            (*d).files[i].used = true;
                            *out = lv_make(LV_FILE, i as i32);
                            return true;
                        }
                    }
                    dg_error(d, c"save handle capacity".as_ptr(), c"exceeded".as_ptr());
                    return true;
                }
            }
            if ln == LN_GLUREGISTER {
                arity!(1);
                *out = lv_num(0.0);
                return true;
            }
            if d85 {
                if ln == LN_AMPREGISTER || ln == LN_GETAMPERROR {
                    *out = if ln == LN_AMPREGISTER {
                        lv_num(0.0)
                    } else {
                        lv_text(r, c"".as_ptr(), false)
                    };
                    return true;
                }
                if ln == LN_AMPSETCURVE
                    && argc >= 3
                    && lv_type(args[0]) == LV_XTRA
                    && lv_id(args[0]) == 5
                {
                    (*r).roots[DG_AMP_ROOT as usize] = args[1];
                    let channel = lv_integer(r, args[2]);
                    (*d).amp_channel = if channel >= 1 && (channel as u32) <= sound_max {
                        channel as u16
                    } else {
                        0
                    };
                    *out = lv_num(0.0);
                    return true;
                }
            }
            if ln == LN_GLUNEW {
                arity!(7);
                if lv_type(args[0]) != LV_XTRA
                    || lv_id(args[0]) != 2
                    || !cstr_eq_ci(lv_cstr(r, args[2]), b"initdisplay")
                {
                    dg_error(d, c"unsupported GLU entry".as_ptr(), name);
                }
                *out = lv_num(0.0);
                return true;
            }
            if ln == LN_GLUCALL || ln == LN_GLUGETLASTERROR {
                arity!(1);
                *out = lv_num(0.0);
                return true;
            }
            if ln == LN_GLUGETERRORSTRING {
                arity!(2);
                *out = lv_text(r, c"".as_ptr(), false);
                return true;
            }
            if ln == LN_BADISKINFO {
                arity!(2);
                if !cstr_eq_ci(lv_cstr(r, args[1]), b"type") {
                    dg_error(d, c"unsupported disk information".as_ptr(), name);
                }
                *out = lv_text(
                    r,
                    if cstr_eq_ci(lv_cstr(r, args[0]), b"d") {
                        c"CD-ROM".as_ptr()
                    } else {
                        c"Unknown".as_ptr()
                    },
                    false,
                );
                return true;
            }
            if ln == LN_BASETDISPLAY {
                *out = lv_num(1.0);
                return true;
            }
            if ln == LN_ALERT {
                if !(1..=2).contains(&argc) {
                    dg_error(d, c"argument count".as_ptr(), name);
                    return true;
                }
                if let Some(trace) = (*d).platform.trace {
                    let mut msg = args[0];
                    if lv_type(msg) != LV_STRING && argc == 2 && lv_type(args[1]) == LV_PROPLIST {
                        let m = lv_index_get(r, args[1], lv_text(r, c"message".as_ptr(), true));
                        if lv_type(m) == LV_STRING {
                            msg = m;
                        }
                    }
                    trace((*d).context, lv_cstr(r, msg));
                }
                if argc == 2 {
                    *out = lv_num(0.0);
                }
                return true;
            }
            if d10 && ln == LN_DEBUGALERT && argc == 1 {
                if let Some(trace) = (*d).platform.trace {
                    let mb = cstr_bytes(lv_cstr(r, args[0]));
                    let mut buf = Vec::with_capacity(12 + mb.len());
                    buf.extend_from_slice(b"DEBUG_ALERT ");
                    buf.extend_from_slice(mb);
                    let mut text = [0 as c_char; 192];
                    write_c_buf(&mut text, &buf);
                    trace((*d).context, text.as_ptr());
                }
                return true;
            }
        }
        if file_call(d, name, argc, a, out) {
            return true;
        }
        if ln == LN_STARTTIMER {
            arity!(0);
            (*d).timer = (*d).ticks;
            return true;
        }
        if (ln == LN_CONSTRAINH || ln == LN_CONSTRAINV) && argc == 2 {
            let channel = lv_integer(r, args[0]);
            let value = lv_integer(r, args[1]);
            *out = lv_num(0.0);
            if channel > 0 && (channel as u32) < dg_p_sprite_limit(&(*d).profile) {
                let (mut left, mut top, mut right, mut bottom) = (0, 0, 0, 0);
                dg_bounds(d, channel as c_uint, &mut left, &mut top, &mut right, &mut bottom);
                let low = if ln == LN_CONSTRAINH { left } else { top };
                let high = if ln == LN_CONSTRAINH { right } else { bottom };
                *out = lv_num(f64::from(if value < low {
                    low
                } else if value > high {
                    high
                } else {
                    value
                }));
            }
            return true;
        }
        if ln == LN_UPDATESTAGE {
            arity!(0);
            if d10 {
                dg_films_present(d, true);
            }
            dg_update_stage(d);
            if begin_transition(d) {
                *yield_ = true;
            }
            return true;
        }
        if ln == LN_DELAY {
            arity!(1);
            let delay = lv_integer(r, args[0]);
            if delay < 0 {
                dg_error(d, c"negative delay".as_ptr(), name);
                return true;
            }
            (*d).resume_tick = (*d).ticks.wrapping_add(delay as u32);
            *yield_ = true;
            return true;
        }
        if extended {
            if ln == LN_LABEL
                && argc == 1
                && (lv_type(args[0]) == LV_STRING || lv_type(args[0]) == LV_SYMBOL)
            {
                let mut frame: u32 = 0;
                let target = lv_cstr(r, args[0]);
                let mv = &*(*d).movie;
                for i in 0..mv.label_count as usize {
                    let lbl = &*mv.labels.add(i);
                    if cstr_eq_ci_ptr(lbl.name, target) {
                        frame = u32::from(lbl.frame);
                    }
                }
                *out = lv_num(f64::from(frame as i32));
                return true;
            }
            if ln == LN_MARKER || (ln == LN_LABEL && argc == 1 && lv_type(args[0]) == LV_NUMBER) {
                arity!(1);
                if lv_type(args[0]) == LV_STRING || lv_type(args[0]) == LV_SYMBOL {
                    if d10 {
                        let label = lv_cstr(r, args[0]);
                        let mv = &*(*d).movie;
                        for i in 0..mv.label_count as usize {
                            let lbl = &*mv.labels.add(i);
                            if cstr_eq_ci_ptr(lbl.name, label) {
                                *out = lv_num(f64::from(lbl.frame));
                                return true;
                            }
                        }
                        *out = lv_num(0.0);
                        return true;
                    }
                    *out = lv_num(f64::from(dg_frame_number(d, args[0])));
                    return true;
                }
                let mv = &*(*d).movie;
                let count = i32::from(mv.label_count);
                let delta = lv_integer(r, args[0]);
                let mut index: i32 = -1;
                for i in 0..count {
                    if u32::from((*mv.labels.add(i as usize)).frame) <= (*d).frame {
                        index = i;
                    }
                }
                if count == 0 || (index < 0 && delta == 0) {
                    *out = lv_num(0.0);
                    return true;
                }
                let target = (i64::from(index) + i64::from(delta)).clamp(0, i64::from(count - 1)) as usize;
                *out = lv_num(f64::from((*mv.labels.add(target)).frame));
                return true;
            }
        }
        if d10 && ln == LN_GOTOMOVIE && argc == 1 {
            let full = lv_cstr(r, args[0]);
            write_c_buf(&mut (*d).next_movie, cstr_bytes(dg_basename(full)));
            write_c_buf(&mut (*d).next_movie_path, cstr_bytes(full));
            let cur = cstr_bytes((*d).next_movie.as_ptr()).to_vec();
            if let Some(dot) = cur.iter().rposition(|&b| b == b'.') {
                if cur[dot..].eq_ignore_ascii_case(b".dir") {
                    for (j, &ch) in b".DXR\0".iter().enumerate() {
                        (*d).next_movie[dot + j] = ch as c_char;
                    }
                }
            } else if cur.len() + 4 < (*d).next_movie.len() {
                for (j, &ch) in b".DXR\0".iter().enumerate() {
                    (*d).next_movie[cur.len() + j] = ch as c_char;
                }
            }
            (*d).next_movie_label[0] = 0;
            (*d).next_movie_frame = 1;
            *yield_ = true;
            return true;
        }
        if ln == LN_GO {
            if !(1..=2).contains(&argc) {
                dg_error(d, c"go arguments".as_ptr(), name);
                return true;
            }
            if argc == 2 {
                let full = lv_cstr(r, args[1]);
                write_c_buf(&mut (*d).next_movie, cstr_bytes(dg_basename(full)));
                if d10 {
                    write_c_buf(&mut (*d).next_movie_path, cstr_bytes(full));
                }
                let cur = cstr_bytes((*d).next_movie.as_ptr()).to_vec();
                if let Some(dot) = cur.iter().rposition(|&b| b == b'.') {
                    if cur[dot..].eq_ignore_ascii_case(b".dir") {
                        for (j, &ch) in b".DXR\0".iter().enumerate() {
                            (*d).next_movie[dot + j] = ch as c_char;
                        }
                    }
                }
                if modern {
                    (*d).next_movie_label[0] = 0;
                    if lv_type(args[0]) == LV_STRING || lv_type(args[0]) == LV_SYMBOL {
                        write_c_buf(&mut (*d).next_movie_label, cstr_bytes(lv_cstr(r, args[0])));
                        (*d).next_movie_frame = 1;
                    } else {
                        (*d).next_movie_frame = lv_integer(r, args[0]) as c_uint;
                    }
                } else {
                    (*d).next_movie_frame = lv_integer(r, args[0]) as c_uint;
                }
            } else {
                (*d).next_frame = dg_frame_number(d, args[0]);
            }
            *yield_ = if d85 { (*r).atomic_depth == 0 } else { true };
            return true;
        }
        // A same-score play uses an empty movie name on the return stack.
        // Returning through next_frame preserves the score's live instances.
        let play_frame = cstr_eq_ci(name, b"play_frame") && argc == 1
            && matches!(lv_type(args[0]), LV_STRING | LV_NUMBER | LV_SYMBOL);
        if (play_frame || (d85 && ln == LN_PLAY_MOVIE && argc == 1)) && !(*d).movie.is_null() {
            let target = if play_frame { dg_frame_number(d, args[0]) } else { 0 };
            if play_frame && target == 0 {
                return true;
            }
            if (*d).play_depth == 4 {
                for i in 0..3usize {
                    (*d).play_return[i] = (*d).play_return[i + 1];
                    (*d).play_return_frame[i] = (*d).play_return_frame[i + 1];
                }
                (*d).play_depth -= 1;
            }
            let depth = (*d).play_depth as usize;
            (*d).play_depth += 1;
            if play_frame {
                (*d).play_return[depth][0] = 0;
                // Channel zero is a score script. Resume on the following
                // frame so its play command does not immediately run again.
                (*d).play_return_frame[depth] =
                    (*d).frame + u32::from((*d).current_event_sprite == 0);
                (*d).next_frame = target;
                *yield_ = true;
                return true;
            }
            write_c_buf(
                &mut (*d).play_return[depth],
                cstr_bytes((*(*(*d).movie).code).name),
            );
            (*d).play_return_frame[depth] = (*d).frame;
            return dg_call(r, c"gotomovie".as_ptr(), 1, a, out, yield_);
        }
        if ln == LN_PLAY_DONE && argc == 0 && (*d).play_depth != 0 {
            (*d).play_depth -= 1;
            let depth = (*d).play_depth as usize;
            let frame = (*d).play_return_frame[depth];
            if (*d).play_return[depth][0] == 0 {
                (*d).next_frame = frame;
            } else {
                let ret_name = cstr_bytes((*d).play_return[depth].as_ptr()).to_vec();
                write_c_buf(&mut (*d).next_movie, &ret_name);
                (*d).next_movie_path[0] = 0;
                (*d).next_movie_label[0] = 0;
                (*d).next_movie_frame = frame;
            }
            *yield_ = true;
            return true;
        }
        if ln == LN_PLAY_MOVIE {
            arity!(1);
            dg_error(
                d,
                c"nested movie needs continuation stack".as_ptr(),
                lv_cstr(r, args[0]),
            );
            return true;
        }
        if ln == LN_PLAY_DONE {
            arity!(0);
            return true;
        }
        if ln == LN_QUIT {
            (*d).quit = true;
            return true;
        }
        if ln == LN_CURSOR {
            arity!(1);
            dg_cursor_set(d, &mut (*d).cursor, args[0]);
            return true;
        }
        if ln == LN_PUPPETTEMPO {
            arity!(1);
            let tempo = lv_integer(r, args[0]);
            if tempo < 0 || (tempo as u32) > dg_p_max_tempo(&(*d).profile) {
                dg_error(d, c"unsupported puppet tempo".as_ptr(), name);
                return true;
            }
            (*d).puppet_tempo = tempo as c_uint;
            return true;
        }
        if ln == LN_PUPPETSPRITE {
            arity!(2);
            if d10
                && lv_type(args[0]) == LV_SPRITE
                && lv_id(args[0]) >= 0
                && ((lv_id(args[0]) as u32) & DG_CHILD_SPRITE) != 0
            {
                film_child_set(d, LN_PUPPET, args[0], args[1]);
                return true;
            }
            let index = lv_integer(r, args[0]);
            let s = dg_sprite(d, lv_make(LV_SPRITE, index));
            if !s.is_null() {
                dg_sprite_changed(d, index as c_uint);
                let old = (*s).puppet;
                (*s).puppet = lv_truth(r, args[1]);
                if !(*s).puppet {
                    (*s).auto_mask = 0;
                    if old && index > 0 {
                        let spec = &(*d).score[(index + 5) as usize];
                        // On an empty channel, position is restored at the
                        // next frame boundary, after this frame's exitFrame.
                        let mask = if (*d).profile.version == 850 && spec.type_ == 0
                            && spec.member == 0 && (*s).value.member == 0
                        {
                            (*s).auto_mask |= super::core::RELEASE_POSITION;
                            (*d).pending_puppet_release = true;
                            DG_ALL & !DG_POSITION
                        } else {
                            DG_ALL
                        };
                        dg_apply_spec(d, s, spec, mask);
                        if d10 {
                            let swapped = d10_swap_member(d, (*s).value.member);
                            dg_set_member(s, swapped);
                        }
                    }
                }
                if modern {
                    dg_event_channel_changed(d, index as c_uint);
                }
            }
            return true;
        }
        if ln == LN_ROLLOVER {
            if argc > 1 {
                dg_error(d, c"argument count".as_ptr(), name);
                return true;
            }
            let index = if argc != 0 { lv_integer(r, args[0]) } else { 0 };
            if index == 0 {
                *out = lv_num(f64::from(dg_hit(d, (*d).mouse_x, (*d).mouse_y)));
                return true;
            }
            let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
            dg_bounds(d, index as c_uint, &mut l, &mut t, &mut rr, &mut b);
            let hit = (*d).mouse_x >= l
                && (*d).mouse_x < rr
                && (*d).mouse_y >= t
                && (*d).mouse_y < b;
            *out = lv_num(if hit { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_SOUNDBUSY {
            arity!(1);
            let ch = lv_integer(r, args[0]);
            if ch < 1 || (ch as u32) > sound_max {
                dg_error(d, c"audio channel".as_ptr(), name);
                return true;
            }
            let busy = (*d)
                .platform
                .sound_busy
                .is_some_and(|f| f((*d).context, (ch - 1) as c_uint));
            *out = lv_num(if busy { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_PUPPETSOUND || ln == LN_SOUND_STOP {
            if !(1..=2).contains(&argc) {
                dg_error(d, c"audio arguments".as_ptr(), name);
                return true;
            }
            let ch = if argc == 2 || ln == LN_SOUND_STOP {
                lv_integer(r, args[0])
            } else {
                1
            };
            if ch < 1 || (ch as u32) > sound_max {
                dg_error(d, c"audio channel".as_ptr(), name);
                return true;
            }
            let mut id: u32 = 0;
            if ln != LN_SOUND_STOP {
                let ref_val = dg_reference(r, c"member".as_ptr(), args[(argc - 1) as usize], 0);
                id = lv_id(ref_val) as u32;
            }
            let m = dg_member(d, id);
            if id != 0 && (m.is_null() || (*m).type_ != 6) {
                if let Some(trace) = (*d).platform.trace {
                    let msg = format!("EMPTY_SOUND_REFERENCE member={id}");
                    let mut text = [0 as c_char; 80];
                    write_c_buf(&mut text, msg.as_bytes());
                    trace((*d).context, text.as_ptr());
                }
                return true;
            }
            let ci = (ch - 1) as usize;
            if modern {
                dg_cancel_fade(d, ci as c_uint);
            }
            (*d).sounds[ci] = id;
            (*d).sound_serial[ci] = (*d).sound_serial[ci].wrapping_add(1);
            (*d).sound_puppet[ci] = id != 0;
            dg_play_member(d, ci as c_uint, m);
            return true;
        }
        if ln == LN_SPRITEBOX {
            arity!(5);
            let index = lv_integer(r, args[0]);
            let s = dg_sprite(d, lv_make(LV_SPRITE, index));
            if !s.is_null() {
                dg_sprite_changed(d, index as c_uint);
                let l = lv_integer(r, args[1]);
                let t = lv_integer(r, args[2]);
                let rr = lv_integer(r, args[3]);
                let b = lv_integer(r, args[4]);
                let w = (rr - l) as i16;
                let h = (b - t) as i16;
                (*s).value.width = w;
                (*s).value.height = h;
                (*s).stretch = true;
                (*s).auto_mask |= DG_SIZE | DG_POSITION;
                let m = dg_member(d, (*s).value.member);
                (*s).value.x = (l
                    + if !m.is_null() && (*m).width != 0 {
                        i32::from((*m).reg_x) * i32::from(w) / i32::from((*m).width)
                    } else {
                        i32::from(w) / 2
                    }) as i16;
                (*s).value.y = (t
                    + if !m.is_null() && (*m).height != 0 {
                        i32::from((*m).reg_y) * i32::from(h) / i32::from((*m).height)
                    } else {
                        i32::from(h) / 2
                    }) as i16;
            }
            return true;
        }
        if ln == LN_WITHIN || ln == LN_INTERSECTS {
            arity!(2);
            let (mut al, mut at, mut ar, mut ab) = (0, 0, 0, 0);
            let (mut bl, mut bt, mut br, mut bb) = (0, 0, 0, 0);
            if lv_type(args[0]) == LV_LIST {
                al = lv_integer(r, lv_at(r, args[0], 1));
                ar = al;
                at = lv_integer(r, lv_at(r, args[0], 2));
                ab = at;
            } else {
                dg_bounds(
                    d,
                    lv_integer(r, args[0]) as c_uint,
                    &mut al,
                    &mut at,
                    &mut ar,
                    &mut ab,
                );
            }
            if lv_type(args[1]) == LV_LIST {
                bl = lv_integer(r, lv_at(r, args[1], 1));
                bt = lv_integer(r, lv_at(r, args[1], 2));
                br = lv_integer(r, lv_at(r, args[1], 3));
                bb = lv_integer(r, lv_at(r, args[1], 4));
            } else {
                dg_bounds(
                    d,
                    lv_integer(r, args[1]) as c_uint,
                    &mut bl,
                    &mut bt,
                    &mut br,
                    &mut bb,
                );
            }
            let res = if ln == LN_WITHIN {
                al >= bl && at >= bt && ar <= br && ab <= bb
            } else {
                al < br && ar > bl && at < bb && ab > bt
            };
            *out = lv_num(if res { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_GETNTHFILENAMEINFOLDER {
            arity!(2);
            let fname = (*d)
                .platform
                .nth_file
                .map(|f| f((*d).context, lv_cstr(r, args[0]), lv_integer(r, args[1])))
                .unwrap_or(c"".as_ptr());
            *out = lv_text(
                r,
                if !fname.is_null() { fname } else { c"".as_ptr() },
                false,
            );
            return true;
        }
        if ln == LN_OPENXLIB || cstr_eq_ci(name, b"closexlib") {
            arity!(1);
            let raw = lv_cstr(r, args[0]);
            let lib = dg_basename(raw);
            if !cstr_eq_ci(lib, b"fileio")
                && !(dg_p_d10(&(*d).profile) && cstr_eq_ci(lib, b"smxtra"))
                && !cstr_eq_ci(lib, b"fileio.x32")
                && !cstr_eq_ci(lib, b"fileio.dll")
                && !cstr_eq_ci(lib, b"filextra")
                && !cstr_eq_ci(lib, b"filextra.x32")
                && !cstr_eq_ci(lib, b"filextra.dll")
            {
                dg_error(d, c"unsupported external library".as_ptr(), raw);
            }
            return true;
        }
        if ln == LN_UNLOAD {
            if argc > 2 {
                dg_error(d, c"unload arguments".as_ptr(), c"range".as_ptr());
            }
            return true;
        }
        if ln == LN_PRELOADCAST || ln == LN_PRELOADMEMBER {
            return true;
        }
        if ln == LN_NOTHING {
            arity!(0);
            return true;
        }
        if ln == LN_BEEP {
            if let Some(trace) = (*d).platform.trace {
                trace((*d).context, c"BEEP".as_ptr());
            }
            return true;
        }
        if ln == LN_PUPPETPALETTE {
            if !(1..=3).contains(&argc) {
                dg_error(
                    d,
                    c"puppetPalette arguments".as_ptr(),
                    c"expected palette[,speed[,frames]]".as_ptr(),
                );
                return true;
            }
            if lv_type(args[0]) == LV_NUMBER && lv_integer(r, args[0]) == 0 {
                (*d).palette_puppet = false;
                let _ = dg_palette_command(d, (*d).score[5].member, true);
                return true;
            }
            let id: u32 = if lv_type(args[0]) == LV_MEMBER {
                lv_id(args[0]) as u32
            } else {
                let palette = lv_cstr(r, args[0]);
                let builtin = if cstr_eq_ci(palette, b"System - Win") {
                    0xff9a
                } else if cstr_eq_ci(palette, b"System - Mac") {
                    0xffff
                } else if cstr_eq_ci(palette, b"Grayscale") {
                    0xfffd
                } else {
                    0
                };
                if builtin != 0 {
                    builtin
                } else {
                    let member = dg_reference(r, c"member".as_ptr(), args[0], 0);
                    lv_id(member) as u32
                }
            };
            if id != 0 && dg_palette_command(d, id, false) {
                (*d).palette_puppet = true;
            }
            return true;
        }
        if ln == LN_PUPPETTRANSITION {
            return puppet_transition(d, argc, a);
        }
        if (ln == LN_PAUSE || ln == LN_CONTINUE) && argc == 0 {
            (*d).source_paused = ln == LN_PAUSE;
            return true;
        }
        if modern
            && ln == LN_HANDLERS
            && argc == 1
            && (lv_type(args[0]) == LV_INSTANCE || lv_type(args[0]) == LV_SCRIPT)
        {
            let script = if lv_type(args[0]) == LV_SCRIPT {
                args[0]
            } else {
                lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), args[0])
            };
            let mut names = [0 as lv_t; 128];
            let mut count: usize = 0;
            let sid = lv_id(script) as u32;
            let movie = if lv_type(script) == LV_SCRIPT {
                dg_loaded(d, dg_id_file(sid))
            } else {
                core::ptr::null()
            };
            let cast = dg_id_cast(sid);
            if !movie.is_null() && cast != 0 && cast <= u32::from((*movie).cast_count) {
                let cast_name = (*(*movie).casts.add((cast - 1) as usize)).name;
                let member = (sid & 65535) as u16;
                let code = &*(*movie).code;
                for i in 0..code.count as usize {
                    if count >= 128 {
                        break;
                    }
                    let h = &*code.handlers.add(i);
                    if h.member == member && !h.cast.is_null() && cstr_eq_ci_ptr(h.cast, cast_name)
                    {
                        names[count] = lv_symbol(r, h.name);
                        count += 1;
                    }
                }
            }
            *out = lv_list(r, count as c_uint, names.as_ptr(), false);
            return true;
        }
        if ln == LN_GETHOURS || ln == LN_GETMINUTES || ln == LN_GETSECONDS || ln == LN_GETYEAR {
            arity!(0);
            let time = super::calendar::now();
            *out = lv_num(f64::from(if ln == LN_GETHOURS {
                time.hour
            } else if ln == LN_GETMINUTES {
                time.minute
            } else if ln == LN_GETYEAR {
                time.year
            } else {
                time.second
            }));
            return true;
        }
        if d10 && argc >= 1 && lv_type(args[0]) == LV_SPRITE && argc + 1 <= LV_LOCALS - 4 {
            let mut forwarded = [0 as lv_t; LV_LOCALS as usize];
            forwarded[0] = args[0];
            forwarded[1] = lv_text(r, name, false);
            for i in 1..argc as usize {
                forwarded[i + 1] = args[i];
            }
            return dg_call(
                r,
                c"sendsprite".as_ptr(),
                argc + 1,
                forwarded.as_ptr(),
                out,
                yield_,
            );
        }
        false
    }
}
