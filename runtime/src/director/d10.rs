//! Director 8.5 / 10 extensions: Flash bags, XML Parser Xtra, QuickTime,
//! timeouts, sound queues, cast swaps, and modern Lingo APIs.
//!
//! Replaces `runtime/director/d10.c` (including `stream_path.h`).

use core::ffi::{c_char, c_int, c_uint, c_void};

use crate::c_abi::{
    DG_AMP_ROOT, DG_BEHAVIOR_ROOT, DG_FIELD_TEXT_ROOT, DG_FILES, DG_FLASH_OBJECTS, DG_FLASH_ROOT,
    DG_SOUND_CHANNELS, DG_SOUND_QUEUE, DG_SPRITES, DG_TIMEOUT_ROOT, DG_TIMEOUTS, LN__LEVEL0,
    LN__ROOT, LN_ABBRDATE, LN_ACTIVEXCONTROLQUERY, LN_ACTORLIST, LN_ALERTHOOK, LN_ALIGNMENT,
    LN_AMPVALUE, LN_APPLICATIONNAME, LN_BAACTIVEWINDOW, LN_BAADMINISTRATOR, LN_BGCOLOR, LN_BACOPYFILE,
    LN_BACOPYFILEPROGRESS, LN_BACPUINFO, LN_BACREATEFOLDER, LN_BADELETEFILE, LN_BADELETEFOLDER,
    LN_BADISABLEMOUSE, LN_BADISKINFO, LN_BAFILEAGE, LN_BAFILEATTRIBUTES, LN_BAFILEEXISTS,
    LN_BAFILELIST, LN_BAFILEPERMISSIONS, LN_BAFINDDRIVE, LN_BAFINDWINDOW, LN_BAFLUSHINI,
    LN_BAFOLDEREXIST, LN_BAFOLDEREXISTS, LN_BAFOLDERLIST, LN_BAFREECURSOR, LN_BAGETFILENAME,
    LN_BAGETVOLUME, LN_BAMSGBOX, LN_BAMULTIDISPLAYINFO, LN_BAOPENFILE, LN_BAPLACECURSOR,
    LN_BAPRINTFILE, LN_BAPROMPT, LN_BAREADBINFILE, LN_BAREADFILE, LN_BAREADINI, LN_BAREADREGSTRING,
    LN_BAREGISTER, LN_BARENAMEFILE, LN_BARESTRICTCURSOR, LN_BASCREENINFO, LN_BASETDISPLAY,
    LN_BASETDISPLAYEX, LN_BASETFILEATTRIBUTES, LN_BASETFILEPERMISSIONS, LN_BASETMULTIDISPLAY,
    LN_BASETWALLPAPER, LN_BASHELL, LN_BASTAGEHANDLE, LN_BASYSFOLDER, LN_BASYSTEMTIME, LN_BAVERSION,
    LN_BAWINDOWINFO, LN_BAWINHANDLE, LN_BAWRITEFILE, LN_BAWRITEINI, LN_BAWRITEREGSTRING,
    LN_BAXCOPY, LN_BAXDELETE, LN_BLUE, LN_CHUNKFORECOLOR, LN_CLOSE, LN_COLORTYPE, LN_COPYFILE,
    LN_CUEPOINTNAMES,
    LN_CUEPOINTTIMES, LN_CURRENTTIME, LN_DATE, LN_DEBUGPLAYBACKENABLED, LN_DESKTOPRECTLIST,
    LN_DISTANCETO, LN_DOSGETDISPLAY, LN_DOSGETDISPLAYMODE, LN_DOSREGISTER, LN_DOSSETDISPLAY,
    LN_DRAWRECT, LN_DURATION, LN_EDITABLE, LN_ENDFRAME, LN_FILENAME, LN_FINDLABEL,
    LN_FLUSHINPUTEVENTS, LN_FORGET, LN_FRAME, LN_FRAMECOUNT, LN_FRAMESOUND1, LN_FRAMESOUND2,
    LN_FRAMETEMPO, LN_FREEBLOCK, LN_FREEBYTES, LN_FX_ERRORNUMBER, LN_FX_ERRORSTRING,
    LN_FX_FILEDELETE, LN_FX_FILEEXISTS, LN_FX_FILEGETWRITESTATE, LN_FX_FILEOPENDIALOG,
    LN_FX_FILESAVEASDIALOG, LN_FX_FILESETWRITESTATE, LN_FX_FOLDERCREATE, LN_FX_FOLDEREXISTS,
    LN_FX_FOLDERGETSPECIALPATH, LN_FX_VOLUMEGETFREEBYTES, LN_FX_VOLUMEISCDROM,
    LN_FX_VOLUMEISREMOVABLE, LN_FX_VOLUMESTOLIST, LN_GETERROR, LN_GETFLASHPROPERTY, LN_GETNETTEXT,
    LN_GETOSDIRECTORY, LN_GETPLAYLIST, LN_GETPREFERENCES, LN_GETSECTION, LN_GETTEXTFORMAT,
    LN_GETVARIABLE, LN_GLOBALS, LN_GOTOANDPLAY, LN_GOTOANDSTOP, LN_GOTOFRAME, LN_GOTONETPAGE,
    LN_GREEN, LN_HALT, LN_HANDLERS, LN_HILITE, LN_HYPERLINKS, LN_IDLEHANDLERPERIOD, LN_IMAGE,
    LN_INFLATE,
    LN_INSTALLMENU, LN_ISBUSY, LN_JS_CLEARGARBAGE, LN_JS_INT2HEX, LN_LABEL, LN_LASTCHANNEL,
    LN_LASTFRAME, LN_LINEHEIGHT, LN_LINEPOSTOLOCV, LN_LOADPROPSFROMDISK, LN_LOCTOCHARPOS,
    LN_LOCVTOLINEPOS, LN_LONGTIME, LN_MAPSTAGETOMEMBER, LN_MEDIABUSY, LN_MEMORYSIZE, LN_MENU,
    LN_MILLISECONDS, LN_MODAL, LN_MOUSEOVERBUTTON, LN_MOVE, LN_MOVETOFRONT, LN_MOVIERATE,
    LN_MOVIETIME, LN_MT_CHANGERES, LN_MT_GETDISPLAYSETTINGS, LN_NAME, LN_NETDONE, LN_NETERROR, LN_NETTEXTRESULT, LN_NEW, LN_NUMBEROFCASTLIBS,
    LN_NUMBEROFMEMBERS, LN_OPEN, LN_PALETTEINDEX, LN_PARAM, LN_PARAMCOUNT, LN_PARSESTRING,
    LN_PAUSE, LN_PERIOD, LN_PERSISTENT, LN_PICTURE, LN_PLATFORM, LN_PLAY, LN_PLAYING, LN_PLAYNEXT,
    LN_POINTTOCHAR, LN_POINTTOLINE, LN_POINTTOWORD, LN_POSTNETTEXT, LN_PRELOAD, LN_PRELOADCAST,
    LN_PRELOADMEMBER, LN_PRELOADNETTHING, LN_PRINTFROM, LN_QUEUE, LN_QUICKTIMEVERSION,
    LN_RANDOMSEED, LN_READ, LN_RECT, LN_RED, LN_REGISTER, LN_RESOLUTION, LN_REWIND, LN_ROLLOVER,
    LN_RTF, LN_SAVE, LN_SAVEPROPSTODISK, LN_SCORESELECTION, LN_SCRIPT, LN_SCRIPTINGXTRALIST,
    LN_SCRIPTTYPE, LN_SELECTION, LN_SETFLASHPROPERTY, LN_SETMOUSE, LN_SETPLAYLIST, LN_SETSECTION,
    LN_SETTEXT, LN_SETTEXTFORMAT, LN_SETVARIABLE, LN_SHORTDATE, LN_SHORTTIME, LN_SLEEP,
    LN_SOUND_PLAYFILE, LN_SOUNDDEVICE, LN_SOUNDDEVICELIST, LN_SOUNDKEEPDEVICE, LN_SOURCERECT,
    LN_SPRITE_FRAME, LN_SPRITE_GETAPROP, LN_SPRITE_GO, LN_SPRITE_LASTFRAME, LN_SPRITE_SETAPROP,
    LN_STAGE, LN_STAGEBOTTOM, LN_STAGERIGHT, LN_STARTFRAME, LN_STARTTIME, LN_STOP, LN_STOPEVENT,
    LN_STOPTIME, LN_SYSTEMDATE, LN_TARGET, LN_TELL_CHILD, LN_TICKS, LN_TIME, LN_TIMEOUT,
    LN_TIMEOUTLAPSED, LN_TIMEOUTLENGTH, LN_TIMEOUTLIST, LN_TIMEOUTSCRIPT, LN_TITLE,
    LN_TITLEVISIBLE, LN_UNDECOMPILED_BYTECODE, LN_USEFASTQUADS, LN_VECTOR, LN_VIDEOHEIGHT,
    LN_VIDEOPAUSE, LN_VIDEOPLAY, LN_VIDEOSEEK, LN_VIDEOSTOP, LN_VIDEOWIDTH, LN_VISIBLE,
    LN_VLIST_REGISTER, LN_VOLUME, LN_WINDOW, LN_WINDOWLIST, LN_WINDOWPRESENT, LN_WINDOWTYPE,
    LN_WRITE, LN_XTRALIST, LV_CASTLIB, LV_COLOR, LV_FIELD, LV_GLOBALS_VIEW, LV_IMAGE, LV_INSTANCE, LV_LIST,
    LV_MEMBER, LV_NUMBER, LV_PROPLIST, LV_SCRIPT, LV_SHARED, LV_SOUND, LV_SPRITE, LV_STRING,
    LV_SYMBOL, LV_TIMEOUT, LV_VOID, LV_WINDOW, LV_XTRA, d6_erase_field, d6_restore_cast_file,
    d6_save_cast, d6_text, dg_behavior_property, dg_cast_images_erase, dg_cast_t, dg_d10_avm_call,
    dg_d10_avm_property, dg_d10_avm_property_get, dg_d10_avm_property_set, dg_d10_avm_receiver,
    dg_d10_avm_to_lingo, dg_error, dg_film_frame, dg_film_go, dg_film_last_channel,
    dg_film_layer_t, dg_film_pose, dg_film_stop_action, dg_film_storage_pose, dg_film_tell,
    dg_flash_field_find, dg_flash_field_t, dg_flash_field_wrap, dg_flash_play,
    dg_flash_playback_property, dg_flash_rate, dg_flash_seek_sprite, dg_flash_step_sprite,
    dg_flash_tick, dg_imaging_call, dg_imaging_get, dg_imaging_set, dg_loaded, dg_member,
    dg_member_cast, dg_member_image, dg_member_looping, dg_member_t, dg_mouse_hit, dg_movie_t,
    dg_play_member, dg_quad_uv, dg_runtime_t, dg_script_error, dg_set_member, dg_set_value,
    dg_sound_host, dg_sprite, dg_sprite_bounds, dg_sprite_changed, dg_sprite_quad, dg_sprite_t,
    dg_text_extra, linked_call, linked_get, linked_reset_member, lv_at, lv_byte_list, lv_bytes,
    lv_chunk_range, lv_count, lv_cstr, lv_format, lv_get, lv_integer, lv_list, lv_literal, lv_num,
    lv_number, lv_param, lv_param_count, lv_point, lv_rect, lv_runtime_t, lv_set, lv_start,
    lv_start_method, lv_symbol, lv_t, lv_text, window_dispose, window_load,
};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, cstr_eq_ci_ptr, dg_id, dg_id_cast, dg_id_file, dg_p_d10, dg_p_d85,
    dg_p_sprite_limit, lv_color_index, lv_id, lv_make, lv_name_id, lv_numeric, lv_type, write_c_buf,
};

use super::linked_windows::{WindowProperties, window_is_modal, window_properties, window_set_modal};

fn named_windows(profile: &crate::c_abi::dg_profile_t) -> bool {
    matches!(profile.version, 600 | 700) || dg_p_d85(profile)
}

#[inline]
fn is_c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

#[inline]
unsafe fn dg_is_video(m: *const dg_member_t) -> bool {
    unsafe {
        !m.is_null()
            && ((*m).type_ == 10
                || ((*m).type_ == 15 && ((*m).source_xtra == 3 || (*m).source_xtra == 4)))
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

fn write_c_parts(dst: &mut [c_char], parts: &[&[u8]]) {
    if dst.is_empty() {
        return;
    }
    let cap = dst.len() - 1;
    let mut pos = 0usize;
    for part in parts {
        let take = part.len().min(cap - pos);
        for &b in &part[..take] {
            dst[pos] = b as c_char;
            pos += 1;
        }
        if pos == cap {
            break;
        }
    }
    dst[pos] = 0;
}

/// A virtual disc path, never a host filesystem path. Classic Mac's doubled
/// colon walks to the parent; Windows and slash paths use ordinary components.
fn dg_stream_path(root: &[u8], folder: &[u8], path: &[u8], out: &mut [c_char]) -> bool {
    let cap = out.len();
    let has_colon = path.contains(&b':');
    let has_backslash = path.contains(&b'\\');
    let has_slash = path.contains(&b'/');
    let first = path.first().copied().unwrap_or(0);
    let relative = first == b'@' || (!has_colon && first != b'/' && first != b'\\');
    let mac = has_colon && !has_backslash && !has_slash;

    let mut source = if first == b'@' { &path[1..] } else { path };
    if first == b'@'
        && matches!(source.first().copied(), Some(b':' | b'\\' | b'/'))
    {
        source = &source[1..];
    }

    let need_sep = relative
        && !folder.is_empty()
        && !matches!(folder.last().copied(), Some(b'/' | b'\\' | b':'));
    let folder_part = if relative { folder } else { b"" };
    let sep_part: &[u8] = if need_sep { b"/" } else { b"" };
    if folder_part.len() + sep_part.len() + source.len() >= 512 {
        return false;
    }
    let mut input = Vec::with_capacity(folder_part.len() + sep_part.len() + source.len());
    input.extend_from_slice(folder_part);
    input.extend_from_slice(sep_part);
    input.extend_from_slice(source);

    let mut normalized = Vec::with_capacity(512);
    for (idx, &ch) in input.iter().enumerate() {
        if ch == b':' && mac && idx > 0 && matches!(input[idx - 1], b':' | b'/' | b'\\') {
            if normalized.len() + 3 >= 512 {
                return false;
            }
            normalized.extend_from_slice(b"../");
        } else {
            if normalized.len() + 1 >= 512 {
                return false;
            }
            normalized.push(if ch == b':' || ch == b'\\' {
                b'/'
            } else {
                ch.to_ascii_lowercase()
            });
        }
    }

    if root.is_empty() || root.len() >= 64 {
        return false;
    }
    let folded_root: Vec<u8> = root.iter().map(|b| b.to_ascii_lowercase()).collect();

    let mut parts: Vec<(usize, usize)> = Vec::with_capacity(64);
    let mut rooted = false;
    let mut p = 0usize;
    while p < normalized.len() {
        while p < normalized.len() && normalized[p] == b'/' {
            p += 1;
        }
        if p >= normalized.len() {
            break;
        }
        let start = p;
        while p < normalized.len() && normalized[p] != b'/' {
            p += 1;
        }
        let seg = &normalized[start..p];
        if !rooted {
            if seg == folded_root.as_slice() {
                rooted = true;
            }
            continue;
        }
        if seg == b"." {
            continue;
        }
        if seg == b".." {
            if parts.is_empty() {
                return false;
            }
            parts.pop();
            continue;
        }
        if parts.len() == 64 {
            return false;
        }
        parts.push((start, p));
    }

    if !rooted || parts.is_empty() {
        return false;
    }
    if let Some(last) = parts.last_mut() {
        let seg = &normalized[last.0..last.1];
        if let Some(dot) = seg.iter().rposition(|&b| b == b'.') {
            last.1 = last.0 + dot;
        }
    }

    let mut used = 0usize;
    for (i, &(start, end)) in parts.iter().enumerate() {
        let length = end - start;
        if length == 0 || used + length + usize::from(i != 0) >= cap {
            return false;
        }
        if i != 0 {
            out[used] = b'/' as c_char;
            used += 1;
        }
        for &b in &normalized[start..end] {
            out[used] = b as c_char;
            used += 1;
        }
    }
    out[used] = 0;
    true
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_sound_member_file(
    d: *const dg_runtime_t,
    m: *const dg_member_t,
) -> *const c_char {
    unsafe {
        if m.is_null() {
            return core::ptr::null();
        }
        let host = dg_sound_host(d as *mut dg_runtime_t);
        for i in 0..(*host).sound_file_count as usize {
            if (*host).sound_files[i].member == (*m).id {
                return (*host).sound_files[i].path.as_ptr();
            }
        }
        (*m).text
    }
}

pub(super) unsafe fn authored_movie_directory(d: *const dg_runtime_t) -> *const c_char {
    unsafe {
        let name = if (*d).movie.is_null() {
            b"".as_slice()
        } else {
            cstr_bytes((*(*(*d).movie).code).name)
        };
        if let Some(folder) = crate::profile::active_profile().movie_directory(name) {
            return folder.as_ptr().cast();
        }
        if let Some(folder) = (*d).platform.movie_path {
            return folder((*d).context);
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_play_stream_path(
    d: *mut dg_runtime_t,
    channel: c_uint,
    path: *const c_char,
) -> bool {
    unsafe {
        if channel >= DG_SOUND_CHANNELS || path.is_null() {
            return false;
        }
        let path_bytes = cstr_bytes(path);
        if dg_p_d85(&(*d).profile) {
            if path_bytes.is_empty()
                || matches!(path_bytes.last().copied(), Some(b':' | b'/' | b'\\'))
            {
                return true;
            }
        }
        let mut virtual_name = [0 as c_char; 192];
        if (*d).profile.stream_paths {
            let current = authored_movie_directory(d);
            let root = if !(*d).profile.media_root.is_null() {
                cstr_bytes((*d).profile.media_root)
            } else {
                b""
            };
            if current.is_null()
                || !dg_stream_path(root, cstr_bytes(current), path_bytes, &mut virtual_name)
            {
                dg_error(d, c"unresolved virtual audio path".as_ptr(), path);
                return false;
            }
        } else {
            let mut base = 0usize;
            let mut folder = 0usize;
            for (i, &b) in path_bytes.iter().enumerate() {
                if matches!(b, b'\\' | b'/' | b':') {
                    folder = base;
                    base = i + 1;
                }
            }
            let mut folder_length = 0usize;
            while folder + folder_length < path_bytes.len()
                && !matches!(path_bytes[folder + folder_length], b'\\' | b'/' | b':')
            {
                folder_length += 1;
            }
            let folder_slice = if folder == base {
                &b""[..]
            } else {
                &path_bytes[folder..folder + folder_length]
            };
            write_c_parts(&mut virtual_name, &[folder_slice, b"/", &path_bytes[base..]]);
            let vlen = cstr_bytes(virtual_name.as_ptr()).len();
            if let Some(dot) = (0..vlen).rev().find(|&i| virtual_name[i] as u8 == b'.') {
                virtual_name[dot] = 0;
            }
        }
        for c in &mut virtual_name {
            if *c == 0 {
                break;
            }
            let b = *c as u8;
            if b.is_ascii_uppercase() {
                *c = (b + 32) as c_char;
            }
        }
        let resolved = if let Some(sn) = (*d).platform.stream_name {
            sn((*d).context, virtual_name.as_ptr())
        } else {
            virtual_name.as_ptr()
        };
        if resolved.is_null() || *resolved == 0 {
            // Only an exact, edition-verified absence returns an empty string.
            // D7 continues past the missing quiz voice. D8.5 also demonstrably
            // keeps a playing channel busy. A null result is a package error.
            if !resolved.is_null() && (dg_p_d85(&(*d).profile) || (*d).profile.version == 700) {
                return true;
            }
            dg_error(
                d,
                c"missing packaged streamed sound".as_ptr(),
                virtual_name.as_ptr(),
            );
            return false;
        }
        let ch = channel as usize;
        (*d).sound_paused[ch] = false;
        if let Some(play_file) = (*d).platform.play_file {
            (*dg_sound_host(d)).linked_sound_owner[ch] = d;
            (*d).sound_puppet[ch] = true;
            play_file((*d).context, channel, resolved);
        } else if let Some(trace) = (*d).platform.trace {
            let mut text = [0 as c_char; 128];
            let vb = cstr_bytes(virtual_name.as_ptr());
            let prefix = format!("PLAY_FILE channel={} name=", channel + 1);
            write_c_parts(&mut text, &[prefix.as_bytes(), &vb[..vb.len().min(80)]]);
            trace((*d).context, text.as_ptr());
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_path_base(path: *const c_char) -> *const c_char {
    unsafe {
        if path.is_null() {
            return path;
        }
        let mut base = path;
        let mut p = path;
        while *p != 0 {
            let b = *p as u8;
            if b == b'\\' || b == b'/' || b == b':' {
                base = p.add(1);
            }
            p = p.add(1);
        }
        base
    }
}

fn d10_ends_ci(text: &[u8], suffix: &[u8]) -> bool {
    text.len() >= suffix.len() && text[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
}

fn d10_data_path(path: &[u8], out: &mut [c_char]) -> bool {
    const ROOTS: [&[u8]; 4] = [b"tests_db", b"hilfe", b"global", b"data"];
    for root in ROOTS {
        let n = root.len();
        for p in 0..path.len() {
            if p != 0 && !matches!(path[p - 1], b'\\' | b'/' | b':') {
                continue;
            }
            if p + n >= path.len()
                || !path[p..p + n].eq_ignore_ascii_case(root)
                || !matches!(path[p + n], b'\\' | b'/')
            {
                continue;
            }
            let tail = &path[p..];
            if tail.len() + 1 > out.len() {
                return false;
            }
            for (i, &b) in tail.iter().enumerate() {
                out[i] = (if b == b'\\' { b'/' } else { b }) as c_char;
            }
            out[tail.len()] = 0;
            return true;
        }
    }
    false
}

#[derive(Default)]
struct D10IniHit {
    section_found: bool,
    key_found: bool,
    section_insert: usize,
    key_start: usize,
    key_end: usize,
    value_start: usize,
    value_length: usize,
}

fn d10_ini_scan(text: &[u8], section: &[u8], key: &[u8]) -> D10IniHit {
    let mut hit = D10IniHit::default();
    let mut in_section = false;
    let mut i = 0usize;
    let length = text.len();
    while i < length {
        let line = i;
        while i < length && text[i] != b'\n' {
            i += 1;
        }
        let mut end = i;
        if i < length {
            i += 1;
        }
        while end > line && matches!(text[end - 1], b'\r' | b' ' | b'\t') {
            end -= 1;
        }
        let mut start = line;
        while start < end && matches!(text[start], b' ' | b'\t') {
            start += 1;
        }
        if start >= end {
            continue;
        }
        if text[start] == b'[' {
            let mut close = start + 1;
            while close < end && text[close] != b']' {
                close += 1;
            }
            in_section = text[start + 1..close].eq_ignore_ascii_case(section);
            if in_section && !hit.key_found {
                hit.section_found = true;
                hit.section_insert = i;
            }
            continue;
        }
        if !in_section || hit.key_found {
            continue;
        }
        let mut equals = start;
        while equals < end && text[equals] != b'=' {
            equals += 1;
        }
        if equals >= end {
            continue;
        }
        let mut key_stop = equals;
        while key_stop > start && matches!(text[key_stop - 1], b' ' | b'\t') {
            key_stop -= 1;
        }
        if !text[start..key_stop].eq_ignore_ascii_case(key) {
            continue;
        }
        let mut v = equals + 1;
        while v < end && matches!(text[v], b' ' | b'\t') {
            v += 1;
        }
        hit.key_found = true;
        hit.key_start = line;
        hit.key_end = i;
        hit.value_start = v;
        hit.value_length = end - v;
    }
    hit
}

fn d10_stem_matches(stem: &[u8], name: &[u8]) -> bool {
    let prefix = match name.iter().position(|&b| b == b'.') {
        Some(dot) => &name[..dot],
        None => name,
    };
    stem.eq_ignore_ascii_case(prefix)
}

unsafe fn d10_window_share_one(d: *mut dg_runtime_t, movie: *const dg_movie_t) {
    unsafe {
        if movie.is_null() {
            return;
        }
        let r = (*d).values;
        if movie == (*d).movie {
            return;
        }
        for i in 0..(*r).shared_count as usize {
            if (*r).shared[i] == (*movie).code {
                return;
            }
        }
        if (*r).shared_count >= LV_SHARED || (*d).loaded_count >= DG_FILES {
            dg_error(
                d,
                c"window movie exceeds resident bounds".as_ptr(),
                (*(*movie).code).name,
            );
            return;
        }
        let lidx = (*d).loaded_count as usize;
        (*d).loaded[lidx] = movie;
        (*d).loaded_count += 1;
        let sidx = (*r).shared_count as usize;
        (*r).shared[sidx] = (*movie).code;
        (*r).shared_count += 1;
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_cast_target(
    d: *mut dg_runtime_t,
    cast_name: *const c_char,
) -> *const dg_movie_t {
    unsafe {
        for i in 0..(*d).cast_swap_count as usize {
            if cstr_eq_ci_ptr((*d).cast_swaps[i].name.as_ptr(), cast_name) {
                return (*d).cast_swaps[i].target;
            }
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_swap_member(d: *mut dg_runtime_t, id: u32) -> u32 {
    unsafe {
        if (*d).cast_swap_count == 0 || id == 0 {
            return id;
        }
        let mv = &*(*d).movie;
        for c in 0..mv.cast_count as usize {
            let lib = &*mv.casts.add(c);
            if u32::from(lib.file) != dg_id_file(id) || u32::from(lib.cast) != dg_id_cast(id) {
                continue;
            }
            let swap = d10_cast_target(d, lib.name);
            return if !swap.is_null() {
                dg_id(u32::from((*swap).id), 1, id & 65535)
            } else {
                id
            };
        }
        id
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_castlib(d: *mut dg_runtime_t, id: i32) -> *const dg_cast_t {
    unsafe {
        let mv = &*(*d).movie;
        if id >= 1 && (id as u32) <= u32::from(mv.cast_count) {
            return mv.casts.add((id - 1) as usize);
        }
        let (w, index) = if id >= 512 {
            ((*d).window_movie, (id as u32 - 512) as usize)
        } else if id >= 256 {
            ((*d).window_home, (id as u32 - 256) as usize)
        } else {
            (core::ptr::null(), 0usize)
        };
        if !w.is_null() && index < usize::from((*w).cast_count) {
            return (*w).casts.add(index);
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_castlib_id(d: *mut dg_runtime_t, name: *const c_char) -> i32 {
    unsafe {
        let mv = &*(*d).movie;
        for i in 0..mv.cast_count as usize {
            if cstr_eq_ci_ptr((*mv.casts.add(i)).name, name) {
                return (i as i32) + 1;
            }
        }
        let windows = [(*d).window_home, (*d).window_movie];
        let bases = [256i32, 512i32];
        for n in 0..2 {
            let w = windows[n];
            if w.is_null() || w == (*d).movie {
                continue;
            }
            for i in 0..(*w).cast_count as usize {
                if cstr_eq_ci_ptr((*(*w).casts.add(i)).name, name) {
                    return bases[n] + (i as i32);
                }
            }
        }
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_cast_store(d: *mut dg_runtime_t, file: u32) -> *const c_char {
    unsafe {
        for i in 0..(*d).cast_store_count as usize {
            if (*d).cast_stores[i].file == file {
                return (*d).cast_stores[i].name.as_ptr();
            }
        }
        core::ptr::null()
    }
}

unsafe fn d10_cast_store_bind(
    d: *mut dg_runtime_t,
    lib: *const dg_cast_t,
    stem: *const c_char,
    restore: bool,
) {
    unsafe {
        let mut slot = (*d).cast_store_count as usize;
        for i in 0..(*d).cast_store_count as usize {
            if (*d).cast_stores[i].file == u32::from((*lib).file) {
                slot = i;
            }
        }
        if slot == (*d).cast_store_count as usize {
            if slot >= (*d).cast_stores.len() {
                dg_error(d, c"cast store capacity".as_ptr(), stem);
                return;
            }
            (*d).cast_store_count += 1;
        }
        (*d).cast_stores[slot].file = u32::from((*lib).file);
        write_c_buf(&mut (*d).cast_stores[slot].name, cstr_bytes(stem));
        if restore {
            for i in 0..(*d).dynamic_count as usize {
                let m = &mut (*d).dynamic_members[i].member as *mut dg_member_t;
                if (*m).id != 0 && dg_id_file((*m).id) == u32::from((*lib).file) {
                    if dg_p_d10(&(*d).profile) {
                        dg_cast_images_erase(d, (*m).id);
                    }
                    d6_erase_field(d, (*m).id);
                    core::ptr::write_bytes(m, 0, 1);
                    (*d).dynamic_members[i].name[0] = 0;
                }
            }
            d6_restore_cast_file(d, lib, stem);
        }
        if let Some(trace) = (*d).platform.trace {
            let mut text = [0 as c_char; 96];
            write_c_parts(
                &mut text,
                &[b"CAST_STORE ", cstr_bytes((*lib).name), b" ", cstr_bytes(stem)],
            );
            trace((*d).context, text.as_ptr());
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_window_share(d: *mut dg_runtime_t) {
    unsafe {
        d10_window_share_one(d, (*d).window_home);
        d10_window_share_one(d, (*d).window_movie);
        let windows = [(*d).window_home, (*d).window_movie];
        if let Some(find_movie) = (*d).platform.find_movie {
            for w in windows {
                if w.is_null() {
                    continue;
                }
                for i in 0..(*w).cast_count as usize {
                    let file = u32::from((*(*w).casts.add(i)).file);
                    if !dg_loaded(d, file).is_null() {
                        continue;
                    }
                    d10_window_share_one(d, find_movie((*d).context, core::ptr::null(), file));
                }
            }
        }
        for i in 0..(*d).cast_swap_count as usize {
            d10_window_share_one(d, (*d).cast_swaps[i].target);
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_stage_uses(d: *const dg_runtime_t, m: *const dg_movie_t) -> bool {
    unsafe {
        if m.is_null() {
            return false;
        }
        if (*d).movie == m {
            return true;
        }
        let mv = &*(*d).movie;
        for i in 0..mv.cast_count as usize {
            if (*mv.casts.add(i)).file == (*m).id {
                return true;
            }
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_window_only(d: *const dg_runtime_t, m: *const dg_movie_t) -> bool {
    unsafe {
        if d10_stage_uses(d, m) {
            return false;
        }
        let windows = [(*d).window_home, (*d).window_movie];
        for w in windows {
            if w.is_null() {
                continue;
            }
            if w == m {
                return true;
            }
            for i in 0..(*w).cast_count as usize {
                if (*(*w).casts.add(i)).file == (*m).id {
                    return true;
                }
            }
        }
        for i in 0..(*d).cast_swap_count as usize {
            if (*d).cast_swaps[i].target == m {
                return true;
            }
        }
        false
    }
}

fn window_stem(path: &[u8]) -> [c_char; 40] {
    let base = path
        .iter()
        .rposition(|b| matches!(b, b':' | b'/' | b'\\' | b'@'))
        .map_or(path, |i| &path[i + 1..]);
    let stem = base.iter().rposition(|&b| b == b'.').map_or(base, |i| &base[..i]);
    let mut name = [0; 40];
    write_c_buf(&mut name, stem);
    name
}

unsafe fn window_find(d: *const dg_runtime_t, stem: &[c_char; 40]) -> *const dg_movie_t {
    unsafe {
        let Some(find) = (*d).platform.find_movie else {
            return core::ptr::null();
        };
        let direct = find((*d).context, stem.as_ptr(), 0);
        if !direct.is_null() || (*d).movie.is_null() {
            return direct;
        }
        let current = cstr_bytes((*(*(*d).movie).code).name);
        let Some(folder) = current.windows(2).rposition(|pair| pair == b"__") else {
            return core::ptr::null();
        };
        let mut relative = [0; 80];
        write_c_parts(&mut relative, &[&current[..folder + 2], cstr_bytes(stem.as_ptr())]);
        find((*d).context, relative.as_ptr(), 0)
    }
}

unsafe fn d10_window_request(mut d: *mut dg_runtime_t, path: *const c_char) -> bool {
    unsafe {
        while !(*d).window_parent.is_null() {
            d = (*d).window_parent;
        }
        let stem = window_stem(cstr_bytes(path));
        let movie = window_find(d, &stem);
        if movie.is_null() {
            dg_error(d, c"window movie unavailable".as_ptr(), path);
            return false;
        }
        if (*d).window_forget && !(*d).window_runtime.is_null() {
            let active = (*(*d).values).context as *mut dg_runtime_t;
            if active == (*d).window_runtime || (!active.is_null() && (*active).window_native) {
                dg_error(
                    d,
                    c"window reload".as_ptr(),
                    c"active forget must finish first".as_ptr(),
                );
                return false;
            }
            window_dispose(d);
        }
        if (*d).window_movie_queue[0] != 0 && (*d).window_rect == [0; 4] {
            let profile = crate::profile::active_profile();
            let name = cstr_bytes((*(*movie).code).name);
            let (width, height) = profile.movie_size(name).unwrap_or((
                i32::from((*d).profile.stage_width),
                i32::from((*d).profile.stage_height),
            ));
            let left = (i32::from((*d).profile.stage_width) - width) / 2;
            let top = (i32::from((*d).profile.stage_height) - height) / 2;
            (*d).window_rect = [left, top, left + width, top + height];
        }
        window_load(d, movie)
    }
}


#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_window_attach(d: *mut dg_runtime_t, movie: *const dg_movie_t) {
    unsafe {
        window_load(d, movie);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_window_loaded(_d: *mut dg_runtime_t) {}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_window_member(
    d: *mut dg_runtime_t,
    cast_name: *const c_char,
    value: lv_t,
    id: *mut u32,
) -> c_int {
    unsafe {
        let r = (*d).values;
        let mut cast_seen = false;
        let windows = [(*d).window_home, (*d).window_movie];
        for w in windows {
            if w.is_null() || w == (*d).movie {
                continue;
            }
            for c in 0..(*w).cast_count as usize {
                let lib = &*(*w).casts.add(c);
                if !cast_name.is_null() && !cstr_eq_ci_ptr(lib.name, cast_name) {
                    continue;
                }
                cast_seen = true;
                let mut file = dg_loaded(d, u32::from(lib.file));
                let mut lib_cast = u32::from(lib.cast);
                let mut lib_file = u32::from(lib.file);
                let swap = d10_cast_target(d, lib.name);
                if !swap.is_null() {
                    file = swap;
                    lib_cast = 1;
                    lib_file = u32::from((*swap).id);
                }
                let vtype = lv_type(value);
                if vtype == LV_STRING || vtype == LV_SYMBOL {
                    if file.is_null() {
                        continue;
                    }
                    let target_name = lv_cstr(r, value);
                    for i in 0..(*file).member_count as usize {
                        let m = &*(*file).members.add(i);
                        if u32::from(m.cast) == lib_cast && cstr_eq_ci_ptr(m.name, target_name) {
                            *id = dg_id(lib_file, lib_cast, u32::from(m.number));
                            return 1;
                        }
                    }
                } else if !cast_name.is_null() {
                    let number = lv_integer(r, value) as u32;
                    if number != 0 {
                        *id = dg_id(lib_file, lib_cast, number);
                        return 1;
                    }
                }
            }
        }
        if cast_seen { 2 } else { 0 }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_timeouts(d: *mut dg_runtime_t) -> bool {
    unsafe {
        let r = (*d).values;
        // A service tick spans 16 or 17 milliseconds. Keep deadlines in
        // Director milliseconds so a 4 ms animation can advance several
        // pixels per tick, without accumulating rounding error. After a
        // long suspension, only catch up the latest tick.
        let now = ((*d).clock / 60000) as u32;
        for n in 0..DG_TIMEOUTS {
            let i = ((*d).timeout_cursor + n) % DG_TIMEOUTS;
            let idx = i as usize;
            let timer = &mut (*d).timeouts[idx];
            let late = now.wrapping_sub(timer.next) as i32;
            if !timer.active || late < 0 {
                continue;
            }
            let period = (timer.period as i32).max(1) as u32;
            let skip = (late as u32).saturating_sub(16).div_ceil(period);
            timer.next = timer.next.wrapping_add(period.wrapping_mul(skip + 1));
            (*d).timeout_cursor = (i + 1) % DG_TIMEOUTS;
            let ref_val = lv_make(LV_TIMEOUT, (i as i32) + 1);
            let root = (*r).roots[(DG_TIMEOUT_ROOT + i) as usize];
            if lv_type(root) == LV_VOID {
                for m in 0..(*d).loaded_count as usize {
                    if lv_start(
                        r,
                        (*(*d).loaded[m]).code,
                        (*d).timeouts[idx].handler.as_ptr(),
                        0,
                        1,
                        &ref_val,
                    ) {
                        return true;
                    }
                }
                continue;
            }
            // A sprite target resolves against the behaviors currently attached
            // to its channel. A sprite itself is not a script instance.
            if lv_type(root) == LV_SPRITE {
                let channel = lv_id(root) as u32;
                if channel > 0 && channel < dg_p_sprite_limit(&(*d).profile) {
                    let list = (*r).roots[(DG_BEHAVIOR_ROOT + channel) as usize];
                    if lv_type(list) == LV_LIST {
                        for n in 1..=lv_count(r, list) {
                            if lv_start_method(
                                r,
                                lv_at(r, list, n),
                                (*d).timeouts[idx].handler.as_ptr(),
                                1,
                                &ref_val,
                            ) {
                                (*d).current_event_sprite = channel as u16;
                                return true;
                            }
                        }
                    }
                }
                continue;
            }
            if lv_start_method(r, root, (*d).timeouts[idx].handler.as_ptr(), 1, &ref_val) {
                return true;
            }
        }
        false
    }
}

fn d10_flash_unescape(input: &[u8], out: &mut [u8]) -> usize {
    if out.is_empty() {
        return 0;
    }
    let cap = out.len() - 1;
    let mut i = 0usize;
    let mut w = 0usize;
    while i < input.len() && w < cap {
        if input[i] == b'%'
            && i + 2 < input.len()
            && input[i + 1].is_ascii_hexdigit()
            && input[i + 2].is_ascii_hexdigit()
        {
            let hi = (input[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
            let lo = (input[i + 2] as char).to_digit(16).unwrap_or(0) as u8;
            out[w] = (hi << 4) | lo;
            w += 1;
            i += 3;
        } else {
            out[w] = input[i];
            w += 1;
            i += 1;
        }
    }
    out[w] = 0;
    w
}

unsafe fn d10_flash_text_height(
    d: *mut dg_runtime_t,
    field: *const dg_flash_field_t,
    object: lv_t,
    text: *const c_char,
) -> u32 {
    unsafe {
        let r = (*d).values;
        let mut width = i32::from((*field).width);
        let mut size = 0u32;
        if lv_type(object) == LV_PROPLIST {
            let w = lv_get(r, core::ptr::null_mut(), c"_width".as_ptr(), object);
            if lv_type(w) == LV_NUMBER {
                width = lv_numeric(w) as i32;
            }
            let s = lv_get(r, core::ptr::null_mut(), c"size".as_ptr(), object);
            if lv_type(s) == LV_NUMBER && lv_numeric(s) > 0.0 {
                size = lv_numeric(s) as u32;
            }
        }
        let mut wrap_scratch = [0 as c_char; 4096];
        dg_flash_field_wrap(
            field,
            size,
            text,
            width,
            wrap_scratch.as_mut_ptr(),
            wrap_scratch.len() as u32,
        )
    }
}

unsafe fn d10_flash_layer(
    m: *const dg_member_t,
    s: *const dg_sprite_t,
    name: *const c_char,
) -> *const dg_film_layer_t {
    unsafe {
        if m.is_null() || (*m).film_frames.is_null() || (*m).film_count == 0 {
            return core::ptr::null();
        }
        let frame = &*(*m).film_frames.add(dg_film_storage_pose(m, s) as usize);
        for i in 0..frame.count as usize {
            let layer = frame.layers.add(i);
            if !(*layer).name.is_null() && cstr_eq_ci_ptr((*layer).name, name) {
                return layer;
            }
        }
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_flash_set(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    value: lv_t,
) -> bool {
    unsafe {
        if lv_type(owner) != LV_SPRITE || lv_id(owner) < 1 || (lv_id(owner) as u32) >= DG_SPRITES {
            return false;
        }
        let sprite = lv_id(owner) as usize;
        let m = dg_member(d, (*d).sprites[sprite].value.member);
        if !m.is_null() && (*m).source_xtra == 1 && (*m).flash_clip_count != 0 {
            let mut object: lv_t = 0;
            let vm = dg_d10_avm_receiver(d, owner, &mut object);
            if !vm.is_null() {
                return dg_d10_avm_property_set((*d).values, object, name, value);
            }
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_flash_get(
    d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if lv_type(owner) != LV_SPRITE || lv_id(owner) < 1 || (lv_id(owner) as u32) >= DG_SPRITES {
            return false;
        }
        let sprite = lv_id(owner) as u32;
        let m = dg_member(d, (*d).sprites[sprite as usize].value.member);
        if !m.is_null() && (*m).source_xtra == 1 && (*m).flash_clip_count != 0 {
            let mut object: lv_t = 0;
            let vm = dg_d10_avm_receiver(d, owner, &mut object);
            if !vm.is_null() {
                *out = dg_d10_avm_to_lingo(dg_d10_avm_property(d, vm, object, name));
                return true;
            }
        }
        if m.is_null()
            || (*m).source_xtra != 1
            || name.is_null()
            || *name == 0
            || (*name as u8) == b'_'
        {
            return false;
        }
        let r = (*d).values;
        let mut slot = (*d).flash_object_count as usize;
        for i in 0..(*d).flash_object_count as usize {
            if (*d).flash_objects[i].sprite == sprite
                && cstr_eq_ci_ptr((*d).flash_objects[i].name.as_ptr(), name)
            {
                if (*d).flash_objects[i].member == (*m).id {
                    *out = (*r).roots[DG_FLASH_ROOT as usize + i];
                    return true;
                }
                slot = i;
                break;
            }
        }
        if slot == DG_FLASH_OBJECTS as usize {
            dg_error(d, c"flash object capacity".as_ptr(), name);
            return true;
        }
        let field = dg_flash_field_find(m, name);
        let layer = d10_flash_layer(m, &(*d).sprites[sprite as usize], name);
        let object = if !field.is_null() {
            let mut wrap_scratch = [0 as c_char; 4096];
            let height = dg_flash_field_wrap(
                field,
                0,
                (*field).text,
                i32::from((*field).width),
                wrap_scratch.as_mut_ptr(),
                wrap_scratch.len() as u32,
            );
            let fx = if !layer.is_null() && (*layer).affine {
                f64::from((*layer).origin_x) / 65536.0
            } else {
                f64::from((*field).x)
            };
            let fy = if !layer.is_null() && (*layer).affine {
                f64::from((*layer).origin_y) / 65536.0
            } else {
                f64::from((*field).y)
            };
            let fw = if (*field).local_bounds[2] != 0 {
                f64::from((*field).local_bounds[2]) / 65536.0
            } else {
                f64::from((*field).width)
            };
            let fh = if (*field).local_bounds[3] != 0 {
                f64::from((*field).local_bounds[3]) / 65536.0
            } else {
                f64::from((*field).height)
            };
            let pairs = [
                lv_text(r, c"_x".as_ptr(), true),
                lv_num(fx),
                lv_text(r, c"_y".as_ptr(), true),
                lv_num(fy),
                lv_text(r, c"_width".as_ptr(), true),
                lv_num(fw),
                lv_text(r, c"_height".as_ptr(), true),
                lv_num(fh),
                lv_text(r, c"_visible".as_ptr(), true),
                lv_num(1.0),
                lv_text(r, c"_alpha".as_ptr(), true),
                lv_num(100.0),
                lv_text(r, c"_rotation".as_ptr(), true),
                lv_num(0.0),
                lv_text(r, c"_xscale".as_ptr(), true),
                lv_num(100.0),
                lv_text(r, c"_yscale".as_ptr(), true),
                lv_num(100.0),
                lv_text(r, c"size".as_ptr(), true),
                lv_num(f64::from((*(*field).style).size)),
                lv_text(r, c"color".as_ptr(), true),
                lv_make(LV_COLOR, (*(*field).style).color as i32),
                lv_text(r, c"text".as_ptr(), true),
                lv_text(r, (*field).text, false),
                lv_text(r, c"textheight".as_ptr(), true),
                lv_num(f64::from(height)),
            ];
            lv_list(r, pairs.len() as u32, pairs.as_ptr(), true)
        } else if !layer.is_null() {
            let pairs = [
                lv_text(r, c"_x".as_ptr(), true),
                lv_num(f64::from((*layer).origin_x) / 65536.0),
                lv_text(r, c"_y".as_ptr(), true),
                lv_num(f64::from((*layer).origin_y) / 65536.0),
                lv_text(r, c"_width".as_ptr(), true),
                lv_num(f64::from((*layer).value.width)),
                lv_text(r, c"_height".as_ptr(), true),
                lv_num(f64::from((*layer).value.height)),
                lv_text(r, c"_visible".as_ptr(), true),
                lv_num(1.0),
                lv_text(r, c"_alpha".as_ptr(), true),
                lv_num(100.0),
                lv_text(r, c"_rotation".as_ptr(), true),
                lv_num(0.0),
                lv_text(r, c"_xscale".as_ptr(), true),
                lv_num(100.0),
                lv_text(r, c"_yscale".as_ptr(), true),
                lv_num(100.0),
            ];
            lv_list(r, pairs.len() as u32, pairs.as_ptr(), true)
        } else {
            dg_error(d, c"unresolved Flash timeline object".as_ptr(), name);
            *out = 0;
            return true;
        };
        if (*r).failed {
            return true;
        }
        if slot == (*d).flash_object_count as usize {
            (*d).flash_object_count += 1;
        }
        (*d).flash_objects[slot].sprite = sprite;
        (*d).flash_objects[slot].member = (*m).id;
        (*d).flash_objects[slot].overridden = 0;
        write_c_buf(&mut (*d).flash_objects[slot].name, cstr_bytes(name));
        (*r).roots[DG_FLASH_ROOT as usize + slot] = object;
        if let Some(trace) = (*d).platform.trace {
            let mut text = [0 as c_char; 96];
            let prefix = if !field.is_null() {
                format!("FLASH_FIELD_OBJECT sprite={sprite} name=")
            } else {
                format!("FLASH_TIMELINE_OBJECT sprite={sprite} name=")
            };
            write_c_parts(&mut text, &[prefix.as_bytes(), cstr_bytes(name)]);
            trace((*d).context, text.as_ptr());
        }
        *out = object;
        true
    }
}

unsafe fn d10_flash_slot(d: *mut dg_runtime_t, value: lv_t) -> u32 {
    unsafe {
        if lv_type(value) != LV_PROPLIST {
            return 0;
        }
        for i in 0..(*d).flash_object_count as usize {
            if lv_id((*(*d).values).roots[DG_FLASH_ROOT as usize + i]) == lv_id(value)
                && (*d).sprites[(*d).flash_objects[i].sprite as usize].value.member
                    == (*d).flash_objects[i].member
            {
                return (i as u32) + 1;
            }
        }
        0
    }
}

unsafe fn d10_flash_property_bit(name: *const c_char) -> u32 {
    const NAMES: [&[u8]; 9] = [
        b"_x",
        b"_y",
        b"_width",
        b"_height",
        b"_visible",
        b"_alpha",
        b"_rotation",
        b"_xscale",
        b"_yscale",
    ];
    let nb = unsafe { cstr_bytes(name) };
    for (i, &cand) in NAMES.iter().enumerate() {
        if nb.eq_ignore_ascii_case(cand) {
            return 1u32 << i;
        }
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_flash_property_get(
    r: *mut lv_runtime_t,
    object: lv_t,
    name: *const c_char,
    out: *mut lv_t,
) -> bool {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        if !(*d).flash_state.is_null() && dg_d10_avm_property_get(r, object, name, out) {
            return true;
        }
        if (*d).flash_object_count == 0 {
            return false;
        }
        let slot1 = d10_flash_slot(d, object);
        if slot1 == 0 {
            return false;
        }
        let bit = d10_flash_property_bit(name);
        if bit == 0 {
            return false;
        }
        let slot = (slot1 - 1) as usize;
        if (u32::from((*d).flash_objects[slot].overridden) & bit) != 0 {
            return false;
        }
        let channel = (*d).flash_objects[slot].sprite as usize;
        let m = dg_member(d, (*d).sprites[channel].value.member);
        let fname = (*d).flash_objects[slot].name.as_ptr();
        let field = dg_flash_field_find(m, fname);
        let layer = d10_flash_layer(m, &(*d).sprites[channel], fname);
        if layer.is_null() {
            if !field.is_null() && (*m).film_frames.is_null() {
                return false;
            }
            if bit != (1u32 << 4) {
                return false;
            }
            *out = lv_num(0.0);
            return true;
        }
        if !field.is_null() && !(*layer).affine {
            return false;
        }
        let mut value = match bit {
            1 => f64::from((*layer).origin_x) / 65536.0,
            2 => f64::from((*layer).origin_y) / 65536.0,
            4 => f64::from((*layer).value.width),
            8 => f64::from((*layer).value.height),
            16 => 1.0,
            64 => 0.0,
            _ => 100.0,
        };
        let flags = u32::from((*d).flash_objects[slot].overridden);
        if !field.is_null() {
            if bit == 4 {
                value = if (*field).local_bounds[2] != 0 {
                    f64::from((*field).local_bounds[2]) / 65536.0
                } else {
                    f64::from((*field).width)
                };
            }
            if bit == 8 {
                value = if (*field).local_bounds[3] != 0 {
                    f64::from((*field).local_bounds[3]) / 65536.0
                } else {
                    f64::from((*field).height)
                };
            }
            if (*layer).affine {
                let a = f64::from((*layer).matrix[0]) / 65536.0;
                let b = f64::from((*layer).matrix[1]) / 65536.0;
                let c = f64::from((*layer).matrix[2]) / 65536.0;
                let e = f64::from((*layer).matrix[3]) / 65536.0;
                if bit == 128 {
                    value = 100.0 * a.hypot(b);
                }
                if bit == 256 {
                    value = 100.0 * c.hypot(e);
                }
                if bit == 64 {
                    value = b.atan2(a) * (180.0 / core::f64::consts::PI);
                }
            }
        } else {
            if bit == 4 && (flags & 128) != 0 {
                value *= lv_numeric(lv_get(r, core::ptr::null_mut(), c"_xscale".as_ptr(), object))
                    / 100.0;
            }
            if bit == 8 && (flags & 256) != 0 {
                value *= lv_numeric(lv_get(r, core::ptr::null_mut(), c"_yscale".as_ptr(), object))
                    / 100.0;
            }
            if bit == 128 && (flags & 4) != 0 && (*layer).value.width != 0 {
                value = 100.0
                    * lv_numeric(lv_get(r, core::ptr::null_mut(), c"_width".as_ptr(), object))
                    / f64::from((*layer).value.width);
            }
            if bit == 256 && (flags & 8) != 0 && (*layer).value.height != 0 {
                value = 100.0
                    * lv_numeric(lv_get(r, core::ptr::null_mut(), c"_height".as_ptr(), object))
                    / f64::from((*layer).value.height);
            }
        }
        *out = lv_num(value);
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_flash_property_changed(
    r: *mut lv_runtime_t,
    object: lv_t,
    name: *const c_char,
) {
    unsafe {
        let d = (*r).context as *mut dg_runtime_t;
        let slot1 = d10_flash_slot(d, object);
        if slot1 == 0 {
            return;
        }
        let slot = (slot1 - 1) as usize;
        let bit = d10_flash_property_bit(name);
        let mut other = match bit {
            4 => 128u32,
            8 => 256u32,
            128 => 4u32,
            256 => 8u32,
            _ => 0u32,
        };
        let m = dg_member(d, (*d).flash_objects[slot].member);
        if !dg_flash_field_find(m, (*d).flash_objects[slot].name.as_ptr()).is_null() {
            other = 0;
        }
        (*d).flash_objects[slot].overridden =
            ((u32::from((*d).flash_objects[slot].overridden) & !other) | bit) as u16;
        dg_sprite_changed(d, (*d).flash_objects[slot].sprite);
        (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
    }
}

struct D85Xml<'a> {
    data: &'a [u8],
    p: usize,
    error: Option<*const c_char>,
}

impl<'a> D85Xml<'a> {
    fn starts(&self, s: &[u8]) -> bool {
        self.data.len().saturating_sub(self.p) >= s.len()
            && &self.data[self.p..self.p + s.len()] == s
    }

    fn skip_to(&mut self, s: &[u8]) {
        while self.p < self.data.len() && !self.starts(s) {
            self.p += 1;
        }
        self.p = (self.p + s.len()).min(self.data.len());
    }

    fn space(&mut self) {
        while self.p < self.data.len() && is_c_space(self.data[self.p]) {
            self.p += 1;
        }
    }
}

fn parse_c_ulong(bytes: &[u8], base: u32) -> u32 {
    let mut i = 0usize;
    while i < bytes.len() && is_c_space(bytes[i]) {
        i += 1;
    }
    let mut neg = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        neg = bytes[i] == b'-';
        i += 1;
    }
    if base == 16
        && i + 1 < bytes.len()
        && bytes[i] == b'0'
        && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X')
    {
        i += 2;
    }
    let mut acc: u64 = 0;
    while i < bytes.len() {
        let d = match (bytes[i] as char).to_digit(base) {
            Some(v) => u64::from(v),
            None => break,
        };
        acc = acc.wrapping_mul(u64::from(base)).wrapping_add(d);
        i += 1;
    }
    if neg {
        (acc.wrapping_neg()) as u32
    } else {
        acc as u32
    }
}

unsafe fn d85_xml_string(r: *mut lv_runtime_t, slice: &[u8]) -> lv_t {
    unsafe {
        let mut out = Vec::with_capacity(slice.len().min(32767) + 1);
        let mut from = 0usize;
        let to = slice.len();
        while from < to && out.len() + 5 < 32768 {
            if slice[from] != b'&' {
                out.push(slice[from]);
                from += 1;
                continue;
            }
            let semi = slice[from..to].iter().position(|&b| b == b';').map(|o| from + o);
            let Some(semi) = semi else {
                out.push(slice[from]);
                from += 1;
                continue;
            };
            if semi - from > 10 {
                out.push(slice[from]);
                from += 1;
                continue;
            }
            let name = &slice[from + 1..semi];
            let code: u32 = if name == b"amp" {
                u32::from(b'&')
            } else if name == b"lt" {
                u32::from(b'<')
            } else if name == b"gt" {
                u32::from(b'>')
            } else if name == b"quot" {
                u32::from(b'"')
            } else if name == b"apos" {
                u32::from(b'\'')
            } else if name.len() > 1 && name[0] == b'#' {
                if name[1] == b'x' {
                    parse_c_ulong(&name[2..], 16)
                } else {
                    parse_c_ulong(&name[1..], 10)
                }
            } else {
                0
            };
            if code == 0 {
                out.push(slice[from]);
                from += 1;
                continue;
            }
            if code < 0x80 {
                out.push(code as u8);
            } else if code < 0x800 {
                out.push((0xc0 | (code >> 6)) as u8);
                out.push((0x80 | (code & 63)) as u8);
            } else {
                out.push((0xe0 | (code >> 12)) as u8);
                out.push((0x80 | ((code >> 6) & 63)) as u8);
                out.push((0x80 | (code & 63)) as u8);
            }
            from = semi + 1;
        }
        out.push(0);
        lv_text(r, out.as_ptr() as *const c_char, false)
    }
}

unsafe fn d85_xml_node(
    r: *mut lv_runtime_t,
    name: lv_t,
    attribute_names: lv_t,
    attribute_values: lv_t,
    children: lv_t,
    text: lv_t,
) -> lv_t {
    unsafe {
        let pairs = [
            lv_symbol(r, c"name".as_ptr()),
            name,
            lv_symbol(r, c"attributename".as_ptr()),
            attribute_names,
            lv_symbol(r, c"attributevalue".as_ptr()),
            attribute_values,
            lv_symbol(r, c"child".as_ptr()),
            children,
            lv_symbol(r, c"text".as_ptr()),
            text,
        ];
        lv_list(r, 10, pairs.as_ptr(), true)
    }
}

unsafe fn d85_xml_element(r: *mut lv_runtime_t, x: &mut D85Xml<'_>, depth: u32) -> lv_t {
    unsafe {
        if depth > 32 || x.p >= x.data.len() || x.data[x.p] != b'<' {
            x.error = Some(c"element expected".as_ptr());
            return 0;
        }
        x.p += 1;
        let start = x.p;
        while x.p < x.data.len()
            && !is_c_space(x.data[x.p])
            && x.data[x.p] != b'/'
            && x.data[x.p] != b'>'
        {
            x.p += 1;
        }
        let name = d85_xml_string(r, &x.data[start..x.p]);
        let mut keys = [0u64; 64];
        let mut values = [0u64; 128];
        let mut attributes = 0usize;
        let mut closed = false;
        loop {
            x.space();
            if x.p >= x.data.len() {
                x.error = Some(c"unterminated tag".as_ptr());
                return 0;
            }
            if x.data[x.p] == b'/' {
                closed = true;
                x.p += 1;
                x.skip_to(b">");
                break;
            }
            if x.data[x.p] == b'>' {
                x.p += 1;
                break;
            }
            let key = x.p;
            while x.p < x.data.len() && x.data[x.p] != b'=' && !is_c_space(x.data[x.p]) {
                x.p += 1;
            }
            let key_end = x.p;
            x.space();
            if x.p >= x.data.len() || x.data[x.p] != b'=' {
                x.error = Some(c"attribute without value".as_ptr());
                return 0;
            }
            x.p += 1;
            x.space();
            let quote = x.data.get(x.p).copied().unwrap_or(0);
            if quote != b'"' && quote != b'\'' {
                x.error = Some(c"unquoted attribute".as_ptr());
                return 0;
            }
            x.p += 1;
            let value = x.p;
            while x.p < x.data.len() && x.data[x.p] != quote {
                x.p += 1;
            }
            if attributes < 64 {
                keys[attributes] = d85_xml_string(r, &x.data[key..key_end]);
                values[2 * attributes] = keys[attributes];
                values[2 * attributes + 1] = d85_xml_string(r, &x.data[value..x.p]);
                attributes += 1;
            }
            if x.p < x.data.len() {
                x.p += 1;
            }
        }
        let mut children: Vec<lv_t> = Vec::with_capacity(16);
        while !closed && x.error.is_none() {
            if x.p >= x.data.len() {
                x.error = Some(c"unterminated element".as_ptr());
                break;
            }
            if x.starts(b"</") {
                x.skip_to(b">");
                break;
            }
            if x.starts(b"<!--") {
                x.skip_to(b"-->");
                continue;
            }
            if x.starts(b"<?") {
                x.skip_to(b"?>");
                continue;
            }
            let child = if x.starts(b"<![CDATA[") {
                x.p += 9;
                let data_start = x.p;
                x.skip_to(b"]]>");
                let cdata_len = x.p.saturating_sub(3).saturating_sub(data_start);
                Some(d85_xml_node(
                    r,
                    lv_text(r, c"".as_ptr(), false),
                    lv_list(r, 0, core::ptr::null(), false),
                    lv_list(r, 0, core::ptr::null(), true),
                    lv_list(r, 0, core::ptr::null(), false),
                    lv_bytes(
                        r,
                        x.data[data_start..].as_ptr() as *const c_void,
                        cdata_len as u32,
                    ),
                ))
            } else if x.data[x.p] == b'<' {
                let c = d85_xml_element(r, x, depth + 1);
                if x.error.is_none() { Some(c) } else { None }
            } else {
                let text_start = x.p;
                let mut blank = true;
                while x.p < x.data.len() && x.data[x.p] != b'<' {
                    if !is_c_space(x.data[x.p]) {
                        blank = false;
                    }
                    x.p += 1;
                }
                if !blank {
                    Some(d85_xml_node(
                        r,
                        lv_text(r, c"".as_ptr(), false),
                        lv_list(r, 0, core::ptr::null(), false),
                        lv_list(r, 0, core::ptr::null(), true),
                        lv_list(r, 0, core::ptr::null(), false),
                        d85_xml_string(r, &x.data[text_start..x.p]),
                    ))
                } else {
                    None
                }
            };
            if let Some(c) = child {
                children.push(c);
            }
        }
        let list = lv_list(
            r,
            children.len() as u32,
            if children.is_empty() {
                core::ptr::null()
            } else {
                children.as_ptr()
            },
            false,
        );
        d85_xml_node(
            r,
            name,
            lv_list(r, attributes as u32, keys.as_ptr(), false),
            lv_list(r, (2 * attributes) as u32, values.as_ptr(), true),
            list,
            0,
        )
    }
}

unsafe fn d10_video_init(d: *mut dg_runtime_t, s: *mut dg_sprite_t) {
    unsafe {
        if (*s).media_member == (*s).value.member {
            return;
        }
        let m = dg_member(d, (*s).value.member);
        (*s).media_member = (*s).value.member;
        (*s).media_frame = u32::MAX;
        (*s).media_kind = if !m.is_null() && (*m).source_xtra == 1 && (*m).film_count != 0 {
            2
        } else if dg_is_video(m) {
            1
        } else {
            0
        };
        (*s).video_time = 0.0;
        (*s).video_start = 0;
        (*s).video_stop = 0;
        (*s).video_volume = 255;
        (*s).video_serial = (*s).video_serial.wrapping_add(1);
        (*s).video_rate = if (*s).media_kind == 1
            && (*m).samples != 0
            && ((*m).video_flags & 256) == 0
        {
            1.0
        } else {
            0.0
        };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_video_tick(d: *mut dg_runtime_t) {
    unsafe {
        for i in 1..DG_SPRITES as usize {
            let s = &mut (*d).sprites[i] as *mut dg_sprite_t;
            if (*s).value.type_ == 0 && (*s).media_member == 0 {
                continue;
            }
            if (*s).media_member != (*s).value.member {
                d10_video_init(d, s);
            }
            if (*s).value.type_ == 0 || (*s).media_kind == 0 {
                continue;
            }
            let m = dg_member(d, (*s).value.member);
            if (*s).media_kind == 2 && !m.is_null() {
                dg_flash_tick(d, s, m);
                if (*m).flash_direct_to_stage != 0
                    && dg_flash_rate(d, m, s, core::ptr::null_mut()) != 0
                    && dg_flash_step_sprite(d, s, m)
                {
                    dg_sprite_changed(d, i as u32);
                }
                continue;
            }
            if !dg_is_video(m) || (*s).video_rate == 0.0 {
                continue;
            }
            let stop = if (*s).video_stop != 0 && (*s).video_stop < (*m).samples {
                f64::from((*s).video_stop)
            } else {
                f64::from((*m).samples)
            };
            let start = if f64::from((*s).video_start) < stop {
                f64::from((*s).video_start)
            } else {
                0.0
            };
            (*s).video_time += 10.0 * (*s).video_rate;
            if (*s).video_time >= stop || (*s).video_time < start {
                if dg_member_looping(d, m) && stop > start {
                    let span = stop - start;
                    let mut offset = ((*s).video_time - start) % span;
                    if offset < 0.0 {
                        offset += span;
                    }
                    (*s).video_time = start + offset;
                    (*s).video_serial = (*s).video_serial.wrapping_add(1);
                } else {
                    (*s).video_time = if (*s).video_time < start { start } else { stop };
                    (*s).video_rate = 0.0;
                }
            }
            dg_sprite_changed(d, i as u32);
        }
    }
}

unsafe fn d10_video_seek(s: *mut dg_sprite_t, m: *const dg_member_t, time: f64) {
    unsafe {
        (*s).video_time = f64::min(f64::max(0.0, time), f64::from((*m).samples));
        (*s).video_serial = (*s).video_serial.wrapping_add(1);
    }
}

unsafe fn d85_system_date(r: *mut lv_runtime_t) -> lv_t {
    unsafe {
        let time = super::calendar::now();
        let pairs = [
            lv_symbol(r, c"year".as_ptr()),
            lv_num(f64::from(time.year)),
            lv_symbol(r, c"month".as_ptr()),
            lv_num(f64::from(time.month)),
            lv_symbol(r, c"day".as_ptr()),
            lv_num(f64::from(time.day)),
        ];
        lv_list(r, 6, pairs.as_ptr(), true)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d85_idle_timeout(d: *mut dg_runtime_t) -> bool {
    unsafe {
        if (*d).timeout_script[0] == 0
            || (*d).timeout_length == 0
            || (*d).ticks.wrapping_sub((*d).last_input_tick) < (*d).timeout_length
        {
            return false;
        }
        (*d).last_input_tick = (*d).ticks;
        for i in 0..(*d).loaded_count as usize {
            if lv_start(
                (*d).values,
                (*(*d).loaded[i]).code,
                (*d).timeout_script.as_ptr(),
                0,
                0,
                core::ptr::null(),
            ) {
                return true;
            }
        }
        false
    }
}

unsafe fn d85_member_text(d: *mut dg_runtime_t, m: *const dg_member_t) -> *const c_char {
    unsafe {
        for j in 0..(*d).field_count as usize {
            if (*d).field_members[j] == (*m).id {
                return lv_cstr((*d).values, (*(*d).values).roots[DG_FIELD_TEXT_ROOT as usize + j]);
            }
        }
        if !(*m).text.is_null() {
            (*m).text
        } else {
            c"".as_ptr()
        }
    }
}

fn d85_char_byte(text: &[u8], index: i32) -> usize {
    let mut at = 0usize;
    let mut n = 0i32;
    while at < text.len() && n < index {
        at += 1;
        while at < text.len() && (text[at] & 0xc0) == 0x80 {
            at += 1;
        }
        n += 1;
    }
    at
}

fn d85_byte_char(text: &[u8], byte: usize) -> i32 {
    let mut n = 0i32;
    let limit = byte.min(text.len());
    for &b in &text[..limit] {
        if (b & 0xc0) != 0x80 {
            n += 1;
        }
    }
    n
}

unsafe fn d85_nearest_index(d: *mut dg_runtime_t, rgb: u32) -> u32 {
    unsafe {
        let mut best = 255u32;
        let mut best_distance = u32::MAX;
        let pal = if !(*d).movie.is_null() {
            dg_stage_palette(d)
        } else {
            core::ptr::null()
        };
        if !pal.is_null() {
            for i in 0..256usize {
                let p = *pal.add(i);
                let dr = ((p >> 16) & 255) as i32 - ((rgb >> 16) & 255) as i32;
                let dg = ((p >> 8) & 255) as i32 - ((rgb >> 8) & 255) as i32;
                let db = (p & 255) as i32 - (rgb & 255) as i32;
                let distance = (dr * dr + dg * dg + db * db) as u32;
                if distance < best_distance {
                    best_distance = distance;
                    best = i as u32;
                }
            }
        }
        best
    }
}

unsafe fn d85_sprite_char(d: *mut dg_runtime_t, channel: u32, point: lv_t) -> c_int {
    unsafe {
        let Some(text_char_at) = (*d).platform.text_char_at else {
            return -1;
        };
        if channel == 0 || channel >= DG_SPRITES || lv_type(point) != LV_LIST {
            return -1;
        }
        let s = &(*d).sprites[channel as usize];
        let m = dg_member(d, s.value.member);
        if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
            return -1;
        }
        let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
        dg_sprite_bounds(d, s, &mut l, &mut t, &mut rr, &mut b);
        text_char_at(
            (*d).context,
            (*m).id,
            channel,
            lv_integer((*d).values, lv_at((*d).values, point, 1)) - l,
            lv_integer((*d).values, lv_at((*d).values, point, 2)) - t,
        )
    }
}

unsafe fn d85_sound_entry(d: *mut dg_runtime_t, mut entry: lv_t) -> u32 {
    unsafe {
        if lv_type(entry) == LV_PROPLIST {
            entry = lv_get((*d).values, core::ptr::null_mut(), c"member".as_ptr(), entry);
        }
        if lv_type(entry) == LV_MEMBER {
            lv_id(entry) as u32
        } else {
            0
        }
    }
}

unsafe fn d85_sound_start(d: *mut dg_runtime_t, channel: u32, id: u32) {
    unsafe {
        let m = dg_member(d, id);
        if m.is_null() || (*m).type_ != 6 {
            if let Some(trace) = (*d).platform.trace {
                trace((*d).context, c"SOUND_PLAY_EMPTY".as_ptr());
            }
            return;
        }
        let ch = channel as usize;
        (*d).sounds[ch] = (*m).id;
        (*d).sound_puppet[ch] = true;
        (*d).sound_serial[ch] = (*d).sound_serial[ch].wrapping_add(1);
        dg_play_member(d, channel, m);
    }
}

unsafe fn d85_sound_queue(d: *mut dg_runtime_t, channel: u32, id: u32) {
    unsafe {
        let ch = channel as usize;
        if id != 0 && u32::from((*d).sound_queue_count[ch]) < DG_SOUND_QUEUE {
            let idx = usize::from((*d).sound_queue_count[ch]);
            (*d).sound_queue[ch][idx] = id;
            (*d).sound_queue_count[ch] += 1;
        }
    }
}

unsafe fn d85_sound_busy(d: *mut dg_runtime_t, channel: u32) -> bool {
    unsafe {
        (*d).platform
            .sound_busy
            .is_some_and(|f| f((*d).context, channel))
    }
}

unsafe fn d85_sound_next(d: *mut dg_runtime_t, channel: u32) {
    unsafe {
        let ch = channel as usize;
        let id = (*d).sound_queue[ch][0];
        (*d).sound_queue_count[ch] -= 1;
        let rem = usize::from((*d).sound_queue_count[ch]);
        (*d).sound_queue[ch].copy_within(1..1 + rem, 0);
        d85_sound_start(d, channel, id);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d85_sound_service(d: *mut dg_runtime_t) {
    unsafe {
        for ch in 0..DG_SOUND_CHANNELS {
            let idx = ch as usize;
            if !(*d).sound_chain[idx] || d85_sound_busy(d, ch) {
                continue;
            }
            if (*d).sound_queue_count[idx] != 0 {
                d85_sound_next(d, ch);
            } else {
                (*d).sound_chain[idx] = false;
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_get(
    mut d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if dg_flash_playback_property(d, name, owner, out, false) {
            return true;
        }
        if linked_get(d, name, owner, out) {
            return true;
        }
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let otype = lv_type(owner);
        if otype == LV_SPRITE && ln == LN_MOUSEOVERBUTTON {
            *out = lv_num(0.0);
            return true;
        }
        if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_RTF {
            let m = dg_member(d, lv_id(owner) as u32);
            *out = lv_text(
                r,
                if !m.is_null() {
                    d6_text(d, m)
                } else {
                    c"".as_ptr()
                },
                false,
            );
            return true;
        }
        if otype == LV_SPRITE
            && matches!(
                ln,
                LN_MEDIABUSY
                    | LN_MOVIERATE
                    | LN_CURRENTTIME
                    | LN_MOVIETIME
                    | LN_STARTTIME
                    | LN_STOPTIME
                    | LN_VOLUME
            )
        {
            let s = dg_sprite(d, owner);
            let m = if !s.is_null() && (*s).value.type_ != 0 {
                dg_member(d, (*s).value.member)
            } else {
                core::ptr::null()
            };
            if !dg_is_video(m) {
                *out = lv_num(0.0);
                return true;
            }
            d10_video_init(d, s);
            *out = match ln {
                LN_MEDIABUSY => lv_num(
                    if (*s).video_rate != 0.0 && (*s).video_time < f64::from((*m).samples) {
                        1.0
                    } else {
                        0.0
                    },
                ),
                LN_MOVIERATE => lv_num((*s).video_rate),
                LN_VOLUME => lv_num(f64::from((*s).video_volume)),
                LN_STARTTIME | LN_STOPTIME => lv_num(f64::from(
                    (if ln == LN_STARTTIME {
                        (*s).video_start
                    } else {
                        (*s).video_stop
                    }) / 10,
                )),
                LN_CURRENTTIME => lv_num(((*s).video_time * 10.0 / 6.0).floor()),
                _ => lv_num(((*s).video_time / 10.0).floor()),
            };
            return true;
        }
        if otype == LV_SPRITE && ln == LN_DURATION {
            let s = dg_sprite(d, owner);
            let m = if !s.is_null() && (*s).value.type_ != 0 {
                dg_member(d, (*s).value.member)
            } else {
                core::ptr::null()
            };
            if dg_is_video(m) {
                *out = lv_num(if (*m).source_xtra == 3 {
                    (f64::from((*m).samples) * 10.0 / 6.0).floor()
                } else {
                    (f64::from((*m).samples) / 10.0).floor()
                });
                return true;
            }
            if !m.is_null() && (*m).type_ == 6 {
                *out = lv_num(if (*m).rate != 0 {
                    (f64::from((*m).samples) * 1000.0 / f64::from((*m).rate)).floor()
                } else {
                    0.0
                });
                return true;
            }
            *out = lv_num(0.0);
            return true;
        }
        if otype == LV_MEMBER && ln == LN_SELECTION {
            let elems = [lv_num(f64::from((*d).sel_start)), lv_num(f64::from((*d).sel_end))];
            *out = lv_list(r, 2, elems.as_ptr(), false);
            return true;
        }
        if otype == LV_SPRITE && ln == LN_EDITABLE {
            let ch = lv_id(owner);
            let ed = if ch >= 0 && (ch as u32) < DG_SPRITES {
                let ov = (*d).sprite_editable[ch as usize];
                if ov != 0 {
                    ov > 0
                } else {
                    let s = dg_sprite(d, owner);
                    let m = if !s.is_null() && (*s).value.type_ != 0 {
                        dg_member(d, (*s).value.member)
                    } else {
                        core::ptr::null()
                    };
                    !m.is_null() && (*m).editable
                }
            } else {
                false
            };
            *out = lv_num(if ed { 1.0 } else { 0.0 });
            return true;
        }
        if otype == LV_MEMBER && matches!(ln, LN_DURATION | LN_VIDEOWIDTH | LN_VIDEOHEIGHT) {
            let m = dg_member(d, lv_id(owner) as u32);
            if dg_is_video(m) {
                *out = lv_num(match ln {
                    LN_DURATION => {
                        if (*m).source_xtra == 3 {
                            (f64::from((*m).samples) * 10.0 / 6.0).floor()
                        } else {
                            (f64::from((*m).samples) / 10.0).floor()
                        }
                    }
                    LN_VIDEOWIDTH => f64::from((*m).width),
                    _ => f64::from((*m).height),
                });
                return true;
            }
        }
        if dg_p_d85(&(*d).profile)
            && otype == LV_XTRA
            && lv_id(owner) == 5
            && matches!(ln, LN_AMPVALUE | LN_RESOLUTION)
        {
            if ln == LN_RESOLUTION {
                *out = lv_num(f64::from((*d).amp_resolution));
                return true;
            }
            let curve = (*r).roots[DG_AMP_ROOT as usize];
            let ch = if (*d).amp_channel != 0 {
                u32::from((*d).amp_channel) - 1
            } else {
                0
            };
            let mut value = 0u32;
            if (*d).amp_channel != 0 && lv_type(curve) == LV_LIST {
                if let (Some(sound_pos), Some(sound_busy)) =
                    ((*d).platform.sound_position, (*d).platform.sound_busy)
                {
                    if sound_busy((*d).context, ch) {
                        let index = sound_pos((*d).context, ch)
                            .wrapping_mul(u32::from((*d).amp_resolution))
                            / 1000
                            + 1;
                        if index <= lv_count(r, curve) {
                            value = lv_integer(r, lv_at(r, curve, index)) as u32;
                        }
                    }
                }
            }
            *out = lv_num(f64::from(value as i32));
            return true;
        }
        if otype == LV_MEMBER && ln == LN_SCRIPTTYPE {
            let m = dg_member(d, lv_id(owner) as u32);
            let movie = if !m.is_null() {
                dg_loaded(d, dg_id_file((*m).id))
            } else {
                core::ptr::null()
            };
            let mut kind: *const c_char = core::ptr::null();
            if !movie.is_null() && (*m).cast != 0 && (*m).cast <= (*movie).cast_count {
                let code = &*(*movie).code;
                let cname = (*(*movie).casts.add(usize::from((*m).cast - 1))).name;
                for i in 0..code.count as usize {
                    let h = &*code.handlers.add(i);
                    if h.member == (*m).number && !h.cast.is_null() && cstr_eq_ci_ptr(h.cast, cname)
                    {
                        kind = h.kind;
                        break;
                    }
                }
            }
            *out = if kind.is_null() {
                0
            } else {
                let kb = cstr_bytes(kind);
                let sym = if kb.windows(5).any(|w| w == b"Movie") {
                    c"movie".as_ptr()
                } else if kb.windows(6).any(|w| w == b"Parent") {
                    c"parent".as_ptr()
                } else {
                    c"score".as_ptr()
                };
                lv_symbol(r, sym)
            };
            return true;
        }
        if dg_p_d85(&(*d).profile) && otype == LV_MEMBER && ln == LN_HYPERLINKS {
            let extra = dg_text_extra(d, lv_id(owner) as u32);
            let mut ranges = [0u64; 255];
            let count = if !extra.is_null() {
                usize::from((*extra).link_count).min(255)
            } else {
                0
            };
            for i in 0..count {
                let lk = &*(*extra).links.add(i);
                let pair = [lv_num(f64::from(lk.first as i32)), lv_num(f64::from(lk.last as i32))];
                ranges[i] = lv_list(r, 2, pair.as_ptr(), false);
            }
            *out = lv_list(r, count as u32, ranges.as_ptr(), false);
            return true;
        }
        if otype == LV_COLOR && matches!(ln, LN_RED | LN_GREEN | LN_BLUE) {
            let rgb = if let Some(index) = lv_color_index(owner) {
                let pal = dg_stage_palette(d);
                if pal.is_null() { 0 } else { *pal.add(usize::from(index)) }
            } else {
                lv_id(owner) as u32
            };
            let shift = if ln == LN_RED {
                16
            } else if ln == LN_GREEN {
                8
            } else {
                0
            };
            *out = lv_num(f64::from(((rgb >> shift) & 255) as i32));
            return true;
        }
        if otype == LV_COLOR && ln == LN_PALETTEINDEX {
            let index = lv_color_index(owner)
                .map(u32::from)
                .unwrap_or_else(|| d85_nearest_index(d, lv_id(owner) as u32));
            *out = lv_num(f64::from(index));
            return true;
        }
        if otype == LV_COLOR && ln == LN_COLORTYPE {
            let kind = if lv_color_index(owner).is_some() {
                c"paletteIndex"
            } else {
                c"rgb"
            };
            *out = lv_symbol(r, kind.as_ptr());
            return true;
        }
        if otype == LV_MEMBER && matches!(ln, LN_CUEPOINTTIMES | LN_CUEPOINTNAMES) {
            let m = dg_member(d, lv_id(owner) as u32);
            let mut items = [0u64; 255];
            let count = if !m.is_null() {
                usize::from((*m).cue_count)
            } else {
                0
            };
            for i in 0..count {
                let cue = &*(*m).cues.add(i);
                items[i] = if ln == LN_CUEPOINTTIMES {
                    lv_num(f64::from(cue.milliseconds as i32))
                } else {
                    lv_text(
                        r,
                        if !cue.name.is_null() {
                            cue.name
                        } else {
                            c"".as_ptr()
                        },
                        false,
                    )
                };
            }
            *out = lv_list(r, count as u32, items.as_ptr(), false);
            return true;
        }
        if otype == LV_MEMBER && ln == LN_SCRIPT {
            let m = dg_member(d, lv_id(owner) as u32);
            if !m.is_null() && (*m).type_ == 11 {
                *out = lv_make(LV_SCRIPT, lv_id(owner));
                return true;
            }
        }
        if otype == LV_MEMBER && ln == LN_ALIGNMENT {
            let m = dg_member(d, lv_id(owner) as u32);
            if !m.is_null() && ((*m).type_ == 3 || (*m).type_ == 7) {
                let mut align = if !(*m).text_style.is_null() {
                    u32::from((*(*m).text_style).align)
                } else {
                    0
                };
                for i in 0..(*d).field_count as usize {
                    if (*d).field_members[i] == (*m).id && (*d).field_align[i] != 0 {
                        align = u32::from((*d).field_align[i] - 1);
                    }
                }
                let s = if align == 1 {
                    c"center".as_ptr()
                } else if align == 2 {
                    c"right".as_ptr()
                } else {
                    c"left".as_ptr()
                };
                *out = lv_text(r, s, true);
                return true;
            }
        }
        if otype == LV_MEMBER && ln == LN_DURATION {
            let m = dg_member(d, lv_id(owner) as u32);
            if !m.is_null() && (*m).type_ == 6 {
                let ms = if (*m).rate != 0 {
                    (u64::from((*m).samples) * 1000 / u64::from((*m).rate)) as i32
                } else {
                    0
                };
                *out = lv_num(f64::from(ms));
                return true;
            }
        }
        if otype == LV_MEMBER && (cstr_eq_ci(name, b"linked") || ln == LN_FILENAME) {
            let m = dg_member(d, lv_id(owner) as u32);
            if !m.is_null() && (*m).type_ == 6 {
                let file = dg_sound_member_file(d, m);
                *out = if ln == LN_FILENAME {
                    lv_text(
                        r,
                        if !file.is_null() { file } else { c"".as_ptr() },
                        false,
                    )
                } else {
                    lv_num(if !file.is_null() && *file != 0 { 1.0 } else { 0.0 })
                };
                return true;
            }
            if !m.is_null() && (*m).type_ == 9 && (*m).linked_movie != 0 {
                let target = (*d)
                    .platform
                    .find_movie
                    .map(|f| f((*d).context, core::ptr::null(), u32::from((*m).linked_movie)))
                    .unwrap_or(core::ptr::null());
                let fname = if !target.is_null()
                    && !(*target).code.is_null()
                    && !(*(*target).code).name.is_null()
                {
                    (*(*target).code).name
                } else {
                    c"".as_ptr()
                };
                *out = if ln == LN_FILENAME {
                    lv_text(r, fname, false)
                } else {
                    lv_num(if *fname != 0 { 1.0 } else { 0.0 })
                };
                return true;
            }
        }
        if otype == LV_VOID {
            match ln {
                LN_PARAMCOUNT => {
                    *out = lv_num(f64::from(lv_param_count(r)));
                    return true;
                }
                LN_XTRALIST => {
                    const FILES: [*const c_char; 4] = [
                        c"DIRECTME.X32".as_ptr(),
                        c"QTASSET.X32".as_ptr(),
                        c"FILEIO.X32".as_ptr(),
                        c"BUDAPI.X32".as_ptr(),
                    ];
                    let mut items = [0u64; 4];
                    for i in 0..4 {
                        let pair = [
                            lv_symbol(r, c"name".as_ptr()),
                            lv_text(r, FILES[i], false),
                            lv_symbol(r, c"filename".as_ptr()),
                            lv_text(r, FILES[i], false),
                        ];
                        items[i] = lv_list(r, 4, pair.as_ptr(), true);
                    }
                    *out = lv_list(r, 4, items.as_ptr(), false);
                    return true;
                }
                LN_IDLEHANDLERPERIOD => {
                    *out = lv_num(f64::from((*d).idle_handler_period));
                    return true;
                }
                LN_TIMEOUTLENGTH => {
                    *out = lv_num(f64::from((*d).timeout_length as i32));
                    return true;
                }
                LN_TIMEOUTSCRIPT => {
                    *out = lv_text(r, (*d).timeout_script.as_ptr(), false);
                    return true;
                }
                LN_TIMEOUTLAPSED => {
                    *out = lv_num(f64::from(
                        (*d).ticks.wrapping_sub((*d).last_input_tick) as i32,
                    ));
                    return true;
                }
                LN_LASTFRAME => {
                    *out = lv_num(f64::from(if !(*d).movie.is_null() {
                        u32::from((*(*d).movie).frame_count)
                    } else {
                        0
                    }));
                    return true;
                }
                LN_SOUNDDEVICE => {
                    *out = lv_text(r, c"DirectSound".as_ptr(), false);
                    return true;
                }
                LN_SOUNDDEVICELIST => {
                    let devices = [
                        lv_text(r, c"MacroMix".as_ptr(), false),
                        lv_text(r, c"DirectSound".as_ptr(), false),
                    ];
                    *out = lv_list(r, 2, devices.as_ptr(), false);
                    return true;
                }
                LN_APPLICATIONNAME => {
                    *out = lv_text(r, c"Projector.exe".as_ptr(), false);
                    return true;
                }
                LN_DATE | LN_SHORTDATE | LN_ABBRDATE | LN_LONGTIME | LN_SHORTTIME | LN_TIME => {
                    *out = super::calendar::text(r, ln);
                    return true;
                }
                LN_SYSTEMDATE if dg_p_d85(&(*d).profile) => {
                    *out = d85_system_date(r);
                    return true;
                }
                LN_WINDOWLIST => {
                    let mut root = d;
                    while !(*root).window_parent.is_null() {
                        root = (*root).window_parent;
                    }
                    let window = lv_make(LV_WINDOW, 1);
                    *out = lv_list(
                        r,
                        u32::from(!(*root).window_runtime.is_null()),
                        &window,
                        false,
                    );
                    return true;
                }
                LN_SCORESELECTION => {
                    *out = lv_list(r, 0, core::ptr::null(), false);
                    return true;
                }
                LN_ALERTHOOK => {
                    *out = 0;
                    return true;
                }
                LN_DEBUGPLAYBACKENABLED => {
                    *out = lv_num(0.0);
                    return true;
                }
                LN_RANDOMSEED => {
                    *out = lv_num(f64::from((*r).random_state));
                    return true;
                }
                LN_SOUNDKEEPDEVICE | LN_USEFASTQUADS => {
                    *out = lv_num(1.0);
                    return true;
                }
                LN_FRAMESOUND1 | LN_FRAMESOUND2 => {
                    let id = (*d).score[if ln == LN_FRAMESOUND1 { 4 } else { 3 }].member;
                    let cast = if id != 0 { dg_member_cast(d, id) } else { 0 };
                    let v = if id != 0 {
                        super::core::member_number(&(*d).profile, cast, id)
                    } else {
                        0
                    };
                    *out = lv_num(f64::from(v));
                    return true;
                }
                LN_MEMORYSIZE => {
                    *out = lv_num(f64::from(8 * 1024 * 1024));
                    return true;
                }
                LN_FREEBYTES | LN_FREEBLOCK => {
                    *out = lv_num(f64::from(4 * 1024 * 1024));
                    return true;
                }
                LN_ACTORLIST => {
                    let slot = (DG_BEHAVIOR_ROOT + DG_SPRITES) as usize;
                    if lv_type((*r).roots[slot]) == LV_VOID {
                        (*r).roots[slot] = lv_list(r, 0, core::ptr::null(), false);
                    }
                    *out = (*r).roots[slot];
                    return true;
                }
                LN_PLATFORM => {
                    *out = lv_text(r, c"Windows,32".as_ptr(), false);
                    return true;
                }
                LN_GLOBALS => {
                    *out = lv_make(LV_GLOBALS_VIEW, 0);
                    return true;
                }
                LN_ROLLOVER => {
                    *out = lv_num(f64::from(dg_mouse_hit(d, (*d).mouse_x, (*d).mouse_y)));
                    return true;
                }
                LN_STAGERIGHT | LN_STAGEBOTTOM | LN_STAGE | LN_DESKTOPRECTLIST => {
                    let sw = if (*d).profile.stage_width != 0 {
                        u32::from((*d).profile.stage_width)
                    } else {
                        800
                    };
                    let sh = if (*d).profile.stage_height != 0 {
                        u32::from((*d).profile.stage_height)
                    } else {
                        600
                    };
                    match ln {
                        LN_STAGERIGHT => *out = lv_num(f64::from(sw as i32)),
                        LN_STAGEBOTTOM => *out = lv_num(f64::from(sh as i32)),
                        LN_STAGE if (*d).profile.version == 600 => {
                            *out = lv_make(LV_WINDOW, 0);
                        }
                        LN_STAGE => {
                            let rect = lv_rect(r, 0.0, 0.0, f64::from(sw as i32), f64::from(sh as i32));
                            let pairs = [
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
                            *out = lv_list(r, 12, pairs.as_ptr(), true);
                        }
                        _ => {
                            let rect = lv_rect(r, 0.0, 0.0, f64::from(sw as i32), f64::from(sh as i32));
                            *out = lv_list(r, 1, &rect, false);
                        }
                    }
                    return true;
                }
                LN_TIMEOUTLIST => {
                    let mut entries = [0u64; DG_TIMEOUTS as usize];
                    let mut active = 0usize;
                    for i in 0..DG_TIMEOUTS as usize {
                        if (*d).timeouts[i].active {
                            entries[active] = lv_make(LV_TIMEOUT, (i as i32) + 1);
                            active += 1;
                        }
                    }
                    *out = lv_list(r, active as u32, entries.as_ptr(), false);
                    return true;
                }
                LN_SCRIPTINGXTRALIST => {
                    *out = lv_list(r, 0, core::ptr::null(), false);
                    return true;
                }
                LN_FRAMETEMPO => {
                    *out = lv_num(f64::from((*d).tempo));
                    return true;
                }
                LN_NUMBEROFCASTLIBS => {
                    *out = lv_num(f64::from((*(*d).movie).cast_count));
                    return true;
                }
                LN_LASTCHANNEL => {
                    *out = lv_num(f64::from(DG_SPRITES - 1));
                    return true;
                }
                _ => return false,
            }
        }
        if otype == LV_SPRITE && matches!(ln, LN__ROOT | LN__LEVEL0) {
            *out = owner;
            return true;
        }
        if otype == LV_SPRITE && ln == LN_FRAME {
            let n = lv_id(owner) as u32;
            let m = if n < DG_SPRITES {
                dg_member(d, (*d).sprites[n as usize].value.member)
            } else {
                core::ptr::null()
            };
            let v = if !m.is_null() && (*m).film_count != 0 {
                dg_film_pose(m, &(*d).sprites[n as usize]) + 1
            } else {
                0
            };
            *out = lv_num(f64::from(v));
            return true;
        }
        if otype == LV_SPRITE && ln == LN_PLAYING {
            let n = lv_id(owner) as u32;
            let m = if n < DG_SPRITES {
                dg_member(d, (*d).sprites[n as usize].value.member)
            } else {
                core::ptr::null()
            };
            let playing = !m.is_null()
                && (*m).film_count > 1
                && !(*d).sprites[n as usize].film_paused
                && ((*m).film_loop != 0
                    || (*d).sprites[n as usize].film_frame + 1 < u32::from((*m).film_count));
            *out = lv_num(if playing { 1.0 } else { 0.0 });
            return true;
        }
        if otype == LV_CASTLIB && ln == LN_FILENAME {
            let lib = d10_castlib(d, lv_id(owner));
            if lib.is_null() {
                dg_error(d, c"cast library range".as_ptr(), name);
                return true;
            }
            let store = d10_cast_store(d, u32::from((*lib).file));
            if !store.is_null() {
                *out = lv_text(r, store, false);
                return true;
            }
            let swap = d10_cast_target(d, (*lib).name);
            if !swap.is_null() {
                for i in 0..(*d).cast_swap_count as usize {
                    if cstr_eq_ci_ptr((*d).cast_swaps[i].name.as_ptr(), (*lib).name) {
                        *out = lv_text(r, (*d).cast_swaps[i].stem.as_ptr(), false);
                        return true;
                    }
                }
            }
            let file = dg_loaded(d, u32::from((*lib).file));
            if dg_p_d85(&(*d).profile)
                && !file.is_null()
                && file != (*d).movie
                && let Some(filename) = crate::profile::active_profile()
                    .source_filename(cstr_bytes((*(*file).code).name))
            {
                *out = lv_text(r, filename.as_ptr().cast(), false);
                return true;
            }
            *out = lv_text(
                r,
                if !file.is_null() {
                    (*(*file).code).name
                } else {
                    c"".as_ptr()
                },
                false,
            );
            return true;
        }
        if otype == LV_CASTLIB && ln == LN_NUMBEROFMEMBERS {
            let lib = d10_castlib(d, lv_id(owner));
            if lib.is_null() {
                dg_error(d, c"cast library range".as_ptr(), name);
                return true;
            }
            let swap = d10_cast_target(d, (*lib).name);
            let file = if !swap.is_null() {
                swap
            } else {
                dg_loaded(d, u32::from((*lib).file))
            };
            let lib_cast = if !swap.is_null() { 1 } else { u32::from((*lib).cast) };
            let lib_file = if !swap.is_null() {
                u32::from((*swap).id)
            } else {
                u32::from((*lib).file)
            };
            let mut highest = 0u32;
            if !file.is_null() {
                for i in 0..(*file).member_count as usize {
                    let m = &*(*file).members.add(i);
                    if u32::from(m.cast) == lib_cast && u32::from(m.number) > highest && !dg_member(d, m.id).is_null() {
                        highest = u32::from(m.number);
                    }
                }
            }
            for i in 0..(*d).dynamic_count as usize {
                let m = &(*d).dynamic_members[i].member;
                if m.type_ != 0
                    && dg_id_file(m.id) == lib_file
                    && u32::from(m.cast) == lib_cast
                    && u32::from(m.number) > highest
                {
                    highest = u32::from(m.number);
                }
            }
            *out = lv_num(f64::from(highest));
            return true;
        }
        if otype == LV_SPRITE && matches!(ln, LN_ENDFRAME | LN_STARTFRAME) {
            let channel = if lv_id(owner) != 0 {
                (lv_id(owner) as u32).wrapping_add(5)
            } else {
                0
            };
            let mv = &*(*d).movie;
            let mut start = 1u32;
            let mut end = if mv.frame_count != 0 {
                u32::from(mv.frame_count)
            } else {
                1
            };
            for f in 1..=u32::from(mv.frame_count) {
                let frame_entry = &*mv.frames.add((f - 1) as usize);
                let mut writes = false;
                for n in 0..u32::from(frame_entry.count) {
                    if u32::from((*mv.deltas.add((frame_entry.first + n) as usize)).channel)
                        == channel
                    {
                        writes = true;
                        break;
                    }
                }
                if !writes {
                    continue;
                }
                if f <= (*d).frame {
                    start = f;
                } else {
                    end = f - 1;
                    break;
                }
            }
            *out = lv_num(f64::from(if ln == LN_ENDFRAME { end } else { start }));
            return true;
        }
        if otype == LV_MEMBER && ln == LN_FRAMECOUNT {
            let m = dg_member(d, lv_id(owner) as u32);
            let v = if !m.is_null() && (*m).film_count != 0 {
                u32::from((*m).film_count)
            } else {
                1
            };
            *out = lv_num(f64::from(v));
            return true;
        }
        if otype == LV_TIMEOUT {
            let slot = (lv_id(owner) as u32).wrapping_sub(1);
            if slot >= DG_TIMEOUTS {
                return false;
            }
            let idx = slot as usize;
            match ln {
                LN_PERSISTENT => {
                    *out = lv_num(if (*d).timeouts[idx].persistent { 1.0 } else { 0.0 });
                    return true;
                }
                LN_PERIOD => {
                    *out = lv_num(f64::from((*d).timeouts[idx].period));
                    return true;
                }
                LN_TIME => {
                    *out = lv_num(f64::from((*d).timeouts[idx].next as i32));
                    return true;
                }
                LN_NAME => {
                    *out = lv_text(r, (*d).timeouts[idx].name.as_ptr(), false);
                    return true;
                }
                LN_TARGET => {
                    *out = (*r).roots[(DG_TIMEOUT_ROOT + slot) as usize];
                    return true;
                }
                LN_FORGET => {
                    (*d).timeouts[idx].active = false;
                    (*r).roots[(DG_TIMEOUT_ROOT + slot) as usize] = 0;
                    *out = 0;
                    return true;
                }
                _ => {}
            }
        }
        if otype == LV_MEMBER && cstr_eq_ci(name, b"loaded") {
            let m = dg_member(d, lv_id(owner) as u32);
            let loaded = !m.is_null()
                && (*m).type_ != 0
                && (matches!((*m).type_, 2 | 3 | 4 | 7 | 8 | 11)
                    || !dg_member_image(d, (*m).id).is_null()
                    || (*d)
                        .platform
                        .member_resident
                        .is_some_and(|f| f((*d).context, (*m).id, false)));
            *out = lv_num(if loaded { 1.0 } else { 0.0 });
            return true;
        }
        if dg_imaging_get(d, name, owner, out) {
            return true;
        }
        if otype != LV_WINDOW {
            return false;
        }
        while !(*d).window_parent.is_null() {
            d = (*d).window_parent;
        }
        if lv_id(owner) == 0 && (*d).profile.version == 600 {
            return match ln {
                LN_BGCOLOR => {
                    *out = lv_make(LV_COLOR, (*d).stage_color as i32);
                    true
                }
                LN_IMAGE | LN_PICTURE => {
                    *out = lv_make(LV_IMAGE, 0);
                    true
                }
                LN_RECT | LN_DRAWRECT | LN_SOURCERECT => {
                    *out = lv_rect(
                        r, 0.0, 0.0, f64::from((*d).profile.stage_width),
                        f64::from((*d).profile.stage_height),
                    );
                    true
                }
                LN_MOVETOFRONT => {
                    (*d).window_focus = false;
                    *out = 0;
                    true
                }
                _ => false,
            };
        }
        match ln {
            LN_VISIBLE => {
                *out = lv_num(if (*d).window_visible { 1.0 } else { 0.0 });
                true
            }
            LN_FILENAME | LN_NAME => {
                let name = if (*d).window_movie_queue[0] != 0
                    && (ln == LN_NAME || (*d).window_movie_name[0] == 0) {
                    (*d).window_movie_queue.as_ptr()
                } else {
                    (*d).window_movie_name.as_ptr()
                };
                *out = lv_text(r, name, false);
                true
            }
            LN_RECT | LN_DRAWRECT | LN_SOURCERECT => {
                *out = lv_rect(
                    r,
                    f64::from((*d).window_rect[0]),
                    f64::from((*d).window_rect[1]),
                    f64::from((*d).window_rect[2]),
                    f64::from((*d).window_rect[3]),
                );
                true
            }
            LN_MODAL => {
                *out = lv_num(f64::from(u8::from(window_is_modal(d))));
                true
            }
            LN_TITLE | LN_TITLEVISIBLE | LN_WINDOWTYPE
                if dg_p_d85(&(*d).profile) && lv_id(owner) != 0 =>
            {
                let props = window_properties(d);
                *out = match ln {
                    LN_TITLE => (*props).title,
                    LN_TITLEVISIBLE => (*props).title_visible,
                    _ => (*props).kind,
                };
                true
            }
            LN_TITLEVISIBLE | LN_WINDOWTYPE => {
                *out = lv_num(0.0);
                true
            }
            LN_TITLE => {
                *out = lv_text(r, c"".as_ptr(), false);
                true
            }
            LN_PICTURE | LN_IMAGE => {
                if (*d).profile.version == 700 && (*d).window_movie_queue[0] != 0 {
                    let name = (*d).window_movie_queue;
                    if (*d).window_runtime.is_null() && !d10_window_request(d, name.as_ptr()) {
                        *out = 0;
                        return true;
                    }
                    let child = crate::c_abi::dg_window_begin(d);
                    if !child.is_null() {
                        let image = crate::c_abi::dg_imaging_read(child, 0);
                        *out = if image.is_null() { 0 } else { lv_make(LV_IMAGE, (*image).id as i32) };
                        crate::c_abi::dg_window_end(d);
                        return true;
                    }
                }
                *out = lv_make(LV_IMAGE, 0);
                true
            }
            LN_CLOSE => {
                (*d).window_open = false;
                (*d).window_visible = false;
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
                *out = 0;
                true
            }
            LN_FORGET => {
                (*d).window_open = false;
                (*d).window_visible = false;
                (*d).window_forget = true;
                *window_properties(d) = WindowProperties::default();
                (*d).window_movie_name[0] = 0;
                (*d).window_movie_queue[0] = 0;
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
                let active = (*(*d).values).context as *mut dg_runtime_t;
                if active != (*d).window_runtime && !active.is_null() && !(*active).window_native {
                    window_dispose(d);
                }
                *out = 0;
                true
            }
            LN_OPEN | LN_MOVETOFRONT => {
                if (*d).window_runtime.is_null() {
                    let name = (*d).window_movie_queue;
                    if name[0] != 0 && !d10_window_request(d, name.as_ptr()) {
                        *out = 0;
                        return true;
                    }
                }
                if ln == LN_OPEN && dg_p_d85(&(*d).profile) && lv_id(owner) != 0 {
                    let props = window_properties(d);
                    if (*props).opened == 0 {
                        (*props).kind = lv_num(4.0);
                        (*props).opened = lv_num(1.0);
                    }
                }
                (*d).window_open = true;
                if ln == LN_OPEN {
                    (*d).window_visible = true;
                }
                (*d).window_focus = true;
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
                *out = 0;
                true
            }
            _ => false,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_set(
    mut d: *mut dg_runtime_t,
    name: *const c_char,
    owner: lv_t,
    mut value: lv_t,
) -> bool {
    unsafe {
        if dg_flash_playback_property(d, name, owner, &mut value, true) {
            return true;
        }
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let otype = lv_type(owner);
        if dg_p_d85(&(*d).profile) && otype == LV_XTRA && lv_id(owner) == 5 && ln == LN_RESOLUTION
        {
            let resolution = lv_integer(r, value);
            (*d).amp_resolution = if resolution > 0 && resolution < 1000 {
                resolution as u16
            } else {
                15
            };
            return true;
        }
        if otype == LV_MEMBER && ln == LN_NAME {
            let m = dg_member(d, lv_id(owner) as u32);
            let same = !m.is_null()
                && !(*m).name.is_null()
                && cstr_eq_ci_ptr((*m).name, lv_cstr(r, value));
            if !same {
                if let Some(trace) = (*d).platform.trace {
                    trace((*d).context, c"MEMBER_RENAME_PENDING".as_ptr());
                }
            }
            return true;
        }
        if otype == LV_VOID {
            match ln {
                LN_IDLEHANDLERPERIOD => {
                    (*d).idle_handler_period = lv_integer(r, value);
                    return true;
                }
                LN_RANDOMSEED => {
                    let s = lv_integer(r, value) as u32;
                    (*r).random_state = if s != 0 { s } else { 1 };
                    return true;
                }
                LN_DEBUGPLAYBACKENABLED
                | LN_SOUNDDEVICE
                | LN_SOUNDKEEPDEVICE
                | LN_USEFASTQUADS
                | LN_SCORESELECTION => return true,
                LN_TIMEOUTLENGTH => {
                    let length = lv_integer(r, value);
                    (*d).timeout_length = if length > 0 { length as u32 } else { 0 };
                    (*d).last_input_tick = (*d).ticks;
                    return true;
                }
                LN_TIMEOUTSCRIPT => {
                    let src = if lv_type(value) == LV_VOID {
                        b""
                    } else {
                        cstr_bytes(lv_cstr(r, value))
                    };
                    write_c_buf(&mut (*d).timeout_script, src);
                    for c in &mut (*d).timeout_script {
                        if *c == 0 {
                            break;
                        }
                        *c = (*c as u8).to_ascii_lowercase() as c_char;
                    }
                    return true;
                }
                LN_ACTORLIST => {
                    (*r).roots[(DG_BEHAVIOR_ROOT + DG_SPRITES) as usize] = value;
                    return true;
                }
                LN_TIMEOUTLIST => {
                    for i in 0..DG_TIMEOUTS as usize {
                        (*d).timeouts[i].active = false;
                        (*r).roots[DG_TIMEOUT_ROOT as usize + i] = 0;
                    }
                    return true;
                }
                LN_WINDOWLIST => {
                    let mut root = d;
                    while !(*root).window_parent.is_null() {
                        root = (*root).window_parent;
                    }
                    if lv_type(value) != LV_LIST || lv_count(r, value) == 0 {
                        (*root).window_open = false;
                        (*root).window_visible = false;
                        (*root).window_forget = true;
                        *window_properties(root) = WindowProperties::default();
                        (*root).window_movie_name[0] = 0;
                        (*root).visual_revision = (*root).visual_revision.wrapping_add(1);
                    }
                    return true;
                }
                _ => {}
            }
        }
        if otype == LV_MEMBER && ln == LN_FILENAME {
            let m = dg_member(d, lv_id(owner) as u32);
            if !m.is_null() && (*m).type_ == 6 && (*m).source_xtra == 0 {
                let path = lv_cstr(r, value);
                let pb = cstr_bytes(path);
                if pb.len() >= (*d).sound_files[0].path.len() {
                    dg_error(d, c"sound filename too long".as_ptr(), path);
                    return true;
                }
                let host = dg_sound_host(d);
                let mut slot = (*host).sound_file_count as usize;
                for i in 0..(*host).sound_file_count as usize {
                    if (*host).sound_files[i].member == (*m).id {
                        slot = i;
                        break;
                    }
                }
                if slot == (*host).sound_file_count as usize {
                    if slot >= (*host).sound_files.len() {
                        dg_error(d, c"sound filename override capacity".as_ptr(), path);
                        return true;
                    }
                    (*host).sound_file_count += 1;
                }
                (*host).sound_files[slot].member = (*m).id;
                write_c_buf(&mut (*host).sound_files[slot].path, pb);
                return true;
            }
            if !m.is_null() && (*m).type_ == 9 && (*m).linked_movie != 0 {
                let mut stem = [0 as c_char; 64];
                write_c_buf(&mut stem, cstr_bytes(d10_path_base(lv_cstr(r, value))));
                let slen = cstr_bytes(stem.as_ptr()).len();
                if let Some(dot) = (0..slen).rev().find(|&i| stem[i] as u8 == b'.') {
                    stem[dot] = 0;
                }
                let target = (*d)
                    .platform
                    .find_movie
                    .map(|f| f((*d).context, stem.as_ptr(), 0))
                    .unwrap_or(core::ptr::null());
                if !target.is_null() && (*target).id == (*m).linked_movie {
                    linked_reset_member(d, (*m).id);
                    return true;
                }
                dg_error(
                    d,
                    c"unsupported linked movie reassignment".as_ptr(),
                    lv_cstr(r, value),
                );
                return true;
            }
        }
        if otype == LV_CASTLIB && ln == LN_FILENAME {
            let lib = d10_castlib(d, lv_id(owner));
            if lib.is_null() {
                dg_error(d, c"cast library range".as_ptr(), name);
                return true;
            }
            let raw = cstr_bytes(lv_cstr(r, value));
            let mut base = 0usize;
            let mut folder: Option<&[u8]> = None;
            for (i, &b) in raw.iter().enumerate() {
                if matches!(b, b':' | b'\\' | b'/') {
                    if i > base && !(i - base == 1 && raw[base] == b'@') {
                        folder = Some(&raw[base..i]);
                    }
                    base = i + 1;
                } else if b == b'@' {
                    base = i + 1;
                }
            }
            let mut stem = [0 as c_char; 48];
            write_c_buf(&mut stem, &raw[base..]);
            let slen = cstr_bytes(stem.as_ptr()).len();
            if let Some(dot) = (0..slen).rev().find(|&i| stem[i] as u8 == b'.') {
                stem[dot] = 0;
            }
            let stem_bytes = cstr_bytes(stem.as_ptr());
            let mut target: *const dg_movie_t = core::ptr::null();
            if let Some(find_movie) = (*d).platform.find_movie {
                let mut candidate = [0 as c_char; 128];
                let mut prefix = [0u8; 64];
                if let Some(fld) = folder {
                    let mut n = 0usize;
                    for &b in fld {
                        if n + 1 >= prefix.len() {
                            break;
                        }
                        let c = b.to_ascii_uppercase();
                        prefix[n] = if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' {
                            c
                        } else {
                            b'_'
                        };
                        n += 1;
                    }
                    write_c_parts(&mut candidate, &[&prefix[..n], b"__", stem_bytes]);
                    target = find_movie((*d).context, candidate.as_ptr(), 0);
                }
                if target.is_null() && !(*d).movie.is_null() && !(*(*d).movie).code.is_null() {
                    let cur = cstr_bytes((*(*(*d).movie).code).name);
                    if let Some(split) = cur.windows(2).position(|w| w == b"__") {
                        if split < prefix.len() {
                            write_c_parts(&mut candidate, &[&cur[..split], b"__", stem_bytes]);
                            target = find_movie((*d).context, candidate.as_ptr(), 0);
                        }
                    }
                }
                if target.is_null() {
                    target = find_movie((*d).context, stem.as_ptr(), 0);
                }
            }
            if target.is_null() {
                d10_cast_store_bind(d, lib, stem.as_ptr(), true);
                return true;
            }
            for i in 0..(*d).cast_store_count as usize {
                if (*d).cast_stores[i].file == u32::from((*lib).file) {
                    for j in i + 1..(*d).cast_store_count as usize {
                        (*d).cast_stores[j - 1] = (*d).cast_stores[j];
                    }
                    (*d).cast_store_count -= 1;
                    break;
                }
            }
            // A packaged archive is not a mutable save binding. Restoring
            // the original archive undoes a swap without opening a save file
            // or clearing the original cast's live members.
            if (*target).id == (*lib).file {
                for i in 0..(*d).cast_swap_count as usize {
                    if cstr_eq_ci_ptr((*d).cast_swaps[i].name.as_ptr(), (*lib).name) {
                        for j in i + 1..(*d).cast_swap_count as usize {
                            (*d).cast_swaps[j - 1] = (*d).cast_swaps[j];
                        }
                        (*d).cast_swap_count -= 1;
                        break;
                    }
                }
                return true;
            }
            let mut slot = (*d).cast_swap_count as usize;
            for i in 0..(*d).cast_swap_count as usize {
                if cstr_eq_ci_ptr((*d).cast_swaps[i].name.as_ptr(), (*lib).name) {
                    slot = i;
                }
            }
            if slot == (*d).cast_swap_count as usize {
                if slot >= (*d).cast_swaps.len() {
                    dg_error(d, c"cast swap capacity".as_ptr(), (*lib).name);
                    return true;
                }
                (*d).cast_swap_count += 1;
            }
            write_c_buf(&mut (*d).cast_swaps[slot].name, cstr_bytes((*lib).name));
            write_c_buf(&mut (*d).cast_swaps[slot].stem, stem_bytes);
            (*d).cast_swaps[slot].target = target;
            d10_window_share_one(d, target);
            for i in 1..DG_SPRITES as usize {
                let id = d10_swap_member(d, (*d).sprites[i].value.member);
                if id != (*d).sprites[i].value.member {
                    dg_set_member(&mut (*d).sprites[i], id);
                    dg_sprite_changed(d, i as u32);
                }
            }
            if let Some(trace) = (*d).platform.trace {
                let mut text = [0 as c_char; 96];
                write_c_parts(
                    &mut text,
                    &[
                        b"CAST_SWAP ",
                        cstr_bytes((*lib).name),
                        b" ",
                        cstr_bytes((*(*target).code).name),
                    ],
                );
                trace((*d).context, text.as_ptr());
            }
            return true;
        }
        if dg_imaging_set(d, name, owner, value) {
            return true;
        }
        if (otype == LV_MEMBER || otype == LV_FIELD) && ln == LN_RTF {
            dg_set_value(r, c"text".as_ptr(), owner, value);
            return true;
        }
        if otype == LV_VOID && ln == LN_ALERTHOOK {
            return true;
        }
        if otype == LV_MEMBER && ln == LN_HILITE {
            return true;
        }
        if otype == LV_MEMBER && ln == LN_SELECTION {
            return true;
        }
        if otype == LV_COLOR
            && matches!(
                ln,
                LN_RED | LN_GREEN | LN_BLUE | LN_PALETTEINDEX | LN_COLORTYPE
            )
        {
            return true;
        }
        if otype == LV_SPRITE && ln == LN_FRAME {
            let args = [owner, value];
            let mut ignored: lv_t = 0;
            if !linked_call(d, c"gotoframe".as_ptr(), 2, args.as_ptr(), &mut ignored) {
                let _ = d10_call(d, c"sprite_go".as_ptr(), 2, args.as_ptr(), &mut ignored);
            }
            return true;
        }
        if otype == LV_SPRITE
            && ln == LN_EDITABLE
            && lv_id(owner) >= 0
            && (lv_id(owner) as u32) < DG_SPRITES
        {
            (*d).sprite_editable[lv_id(owner) as usize] =
                if lv_integer(r, value) != 0 { 1 } else { -1 };
            return true;
        }
        if otype == LV_SPRITE
            && matches!(
                ln,
                LN_MOVIERATE | LN_MOVIETIME | LN_STARTTIME | LN_STOPTIME | LN_VOLUME
            )
        {
            let s = dg_sprite(d, owner);
            let m = if !s.is_null() && (*s).value.type_ != 0 {
                dg_member(d, (*s).value.member)
            } else {
                core::ptr::null()
            };
            if dg_is_video(m) {
                d10_video_init(d, s);
                let number = lv_number(r, value);
                if !number.is_finite() {
                    dg_error(d, c"invalid video control".as_ptr(), name);
                    return true;
                }
                match ln {
                    LN_MOVIERATE => (*s).video_rate = number,
                    LN_VOLUME => (*s).video_volume = f64::min(255.0, f64::max(0.0, number)) as u32,
                    LN_STOPTIME => {
                        (*s).video_stop =
                            f64::min(f64::from((*m).samples), f64::max(0.0, number * 10.0)) as u32;
                    }
                    _ => {
                        d10_video_seek(s, m, number * 10.0);
                        if ln == LN_STARTTIME {
                            (*s).video_start = (*s).video_time as u32;
                        }
                    }
                }
                (*s).video_serial = (*s).video_serial.wrapping_add(1);
                dg_sprite_changed(d, lv_id(owner) as u32);
            }
            return true;
        }
        if otype == LV_TIMEOUT {
            let slot = (lv_id(owner) as u32).wrapping_sub(1);
            if slot >= DG_TIMEOUTS {
                return false;
            }
            let idx = slot as usize;
            match ln {
                LN_PERSISTENT => {
                    (*d).timeouts[idx].persistent = lv_integer(r, value) != 0;
                    return true;
                }
                LN_PERIOD => {
                    let ms = lv_integer(r, value) as u32;
                    (*d).timeouts[idx].period = ms;
                    (*d).timeouts[idx].next = (((*d).clock / 60000) as u32).wrapping_add(ms);
                    return true;
                }
                LN_TIME => {
                    (*d).timeouts[idx].next = lv_integer(r, value) as u32;
                    return true;
                }
                LN_TARGET => {
                    (*r).roots[(DG_TIMEOUT_ROOT + slot) as usize] = value;
                    return true;
                }
                _ => {}
            }
        }
        if otype != LV_WINDOW {
            return false;
        }
        while !(*d).window_parent.is_null() {
            d = (*d).window_parent;
        }
        match ln {
            LN_FILENAME => {
                d10_window_request(d, lv_cstr(r, value));
                true
            }
            LN_VISIBLE => {
                (*d).window_visible = lv_integer(r, value) != 0;
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
                true
            }
            LN_RECT | LN_DRAWRECT => {
                for i in 0..4usize {
                    (*d).window_rect[i] = lv_integer(r, lv_at(r, value, (i + 1) as u32));
                }
                (*d).visual_revision = (*d).visual_revision.wrapping_add(1);
                true
            }
            LN_MODAL => {
                window_set_modal(d, lv_integer(r, value) != 0);
                true
            }
            LN_TITLE | LN_TITLEVISIBLE | LN_WINDOWTYPE
                if dg_p_d85(&(*d).profile) && lv_id(owner) != 0 =>
            {
                let props = window_properties(d);
                match ln {
                    LN_TITLE => (*props).title = if lv_type(value) == LV_STRING {
                        value
                    } else {
                        lv_text(r, lv_cstr(r, value), false)
                    },
                    LN_WINDOWTYPE => {
                        let kind = lv_integer(r, value);
                        if !(*r).failed {
                            (*props).kind = lv_num(f64::from(kind));
                        }
                    }
                    // Director honors this write only for the default type.
                    _ if (*props).kind == lv_num(-1.0) => {
                        (*props).title_visible = lv_num(if crate::lingo::lv_truth(r, value) { 1.0 } else { 0.0 });
                    }
                    _ => {}
                }
                true
            }
            LN_TITLE | LN_TITLEVISIBLE | LN_WINDOWTYPE | LN_NAME => true,
            _ => false,
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d10_call(
    mut d: *mut dg_runtime_t,
    name: *const c_char,
    argc: c_uint,
    a: *const lv_t,
    out: *mut lv_t,
) -> bool {
    unsafe {
        if dg_d10_avm_call(d, name, argc, a, out) {
            return true;
        }
        if linked_call(d, name, argc, a, out) {
            return true;
        }
        let r = (*d).values;
        let ln = lv_name_id(r, name);
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };

        let receiver_slot = if !args.is_empty() {
            d10_flash_slot(d, args[0])
        } else {
            0
        };
        let helper_channel = if receiver_slot != 0 {
            (*d).flash_objects[(receiver_slot - 1) as usize].sprite
        } else if !args.is_empty() && lv_type(args[0]) == LV_SPRITE {
            lv_id(args[0]) as u32
        } else {
            0
        };
        if helper_channel > 0 && helper_channel < DG_SPRITES {
            let m = dg_member(d, (*d).sprites[helper_channel as usize].value.member);
            if !m.is_null() {
                for i in 0..usize::from((*m).flash_helper_count) {
                    let helper = &*(*m).flash_helpers.add(i);
                    if !cstr_eq_ci_ptr(name, helper.name)
                        || helper.method != (receiver_slot != 0)
                    {
                        continue;
                    }
                    if receiver_slot != 0
                        && !cstr_eq_ci_ptr(
                            helper.target,
                            (*d).flash_objects[(receiver_slot - 1) as usize]
                                .name
                                .as_ptr(),
                        )
                    {
                        continue;
                    }
                    let arg = usize::from(helper.argument) + 1;
                    if arg >= args.len()
                        || (helper.operation != 4 && lv_type(args[arg]) != LV_NUMBER)
                    {
                        dg_error(d, c"invalid Flash helper argument".as_ptr(), name);
                        return true;
                    }
                    let mut object: lv_t = if receiver_slot != 0 { args[0] } else { 0 };
                    if receiver_slot == 0 {
                        d10_flash_get(d, helper.target, args[0], &mut object);
                    }
                    if lv_type(object) != LV_PROPLIST {
                        dg_error(d, c"Flash helper target is unavailable".as_ptr(), helper.target);
                        return true;
                    }
                    let field = dg_flash_field_find(m, helper.target);
                    if helper.operation == 3 || helper.operation == 4 {
                        if field.is_null() {
                            dg_error(
                                d,
                                c"Flash text helper requires a text field".as_ptr(),
                                helper.target,
                            );
                            return true;
                        }
                        if helper.operation == 3 {
                            let size = lv_numeric(args[arg]);
                            if !size.is_finite() || size <= 0.0 || size > 65535.0 {
                                dg_error(
                                    d,
                                    c"Flash text size is outside rendering bounds".as_ptr(),
                                    name,
                                );
                                return true;
                            }
                            lv_set(r, core::ptr::null_mut(), c"size".as_ptr(), object, lv_num(size));
                        } else {
                            let encoded = cstr_bytes(lv_cstr(r, args[arg]));
                            let mut decoded = vec![0u8; encoded.len() + 1];
                            d10_flash_unescape(encoded, &mut decoded);
                            let text = lv_text(r, decoded.as_ptr() as *const c_char, false);
                            lv_set(r, core::ptr::null_mut(), c"text".as_ptr(), object, text);
                        }
                        let text = lv_cstr(
                            r,
                            lv_get(r, core::ptr::null_mut(), c"text".as_ptr(), object),
                        );
                        let height = d10_flash_text_height(d, field, object, text);
                        lv_set(
                            r,
                            core::ptr::null_mut(),
                            c"textheight".as_ptr(),
                            object,
                            lv_num(f64::from(height)),
                        );
                    } else {
                        let mut value = lv_numeric(args[arg]);
                        if helper.operation == 1 {
                            let old = lv_get(r, core::ptr::null_mut(), helper.property, object);
                            if lv_type(old) != LV_NUMBER {
                                dg_error(
                                    d,
                                    c"Flash helper requires a numeric property".as_ptr(),
                                    helper.property,
                                );
                                return true;
                            }
                            value += lv_numeric(old);
                        } else if helper.operation != 2 {
                            dg_error(d, c"unsupported Flash helper operation".as_ptr(), name);
                            return true;
                        }
                        lv_set(r, core::ptr::null_mut(), helper.property, object, lv_num(value));
                    }
                    *out = 0;
                    return true;
                }
            }
        }

        if named_windows(&(*d).profile)
            && matches!(ln, LN_OPEN | LN_CLOSE | LN_FORGET | LN_MOVETOFRONT)
            && argc == 1
            && lv_type(args[0]) == LV_WINDOW
        {
            return d10_get(d, name, args[0], out);
        }
        if ln == LN_WINDOW && argc == 1 {
            let wname = lv_cstr(r, args[0]);
            if named_windows(&(*d).profile) && !d10_stem_matches(b"CONTROL", cstr_bytes(wname)) {
                while !(*d).window_parent.is_null() {
                    d = (*d).window_parent;
                }
                let name = window_stem(cstr_bytes(wname));
                let requested = cstr_bytes(name.as_ptr());
                let current = cstr_bytes((*d).window_movie_queue.as_ptr());
                if !current.is_empty() && !current.eq_ignore_ascii_case(requested) {
                    dg_script_error(d, c"another movie window is active".as_ptr(), wname);
                    return true;
                }
                if requested.is_empty() || window_find(d, &name).is_null() {
                    dg_script_error(d, c"window movie unavailable".as_ptr(), wname);
                    return true;
                }
                if current.is_empty() {
                    (*d).window_rect = [0; 4];
                    (*d).window_movie_queue = name;
                }
            } else if !d10_stem_matches(b"CONTROL", cstr_bytes(wname)) {
                dg_script_error(d, c"unsupported movie window".as_ptr(), wname);
                return true;
            }
            if dg_p_d85(&(*d).profile) {
                let props = window_properties(d);
                if (*props).title == 0 {
                    *props = WindowProperties {
                        title: lv_text(r, wname, false),
                        kind: lv_num(-1.0),
                        title_visible: lv_num(1.0),
                        opened: 0,
                    };
                }
            }
            *out = lv_make(LV_WINDOW, 1);
            return true;
        }

        if dg_p_d85(&(*d).profile) {
            if ln == LN_VLIST_REGISTER {
                *out = lv_num(1.0);
                return true;
            }
            if ln == LN_SYSTEMDATE && argc == 0 {
                *out = d85_system_date(r);
                return true;
            }
            if ln == LN_DATE && argc == 3 {
                let mut y = i64::from(lv_integer(r, args[0]));
                let m = i64::from(lv_integer(r, args[1]));
                let day = i64::from(lv_integer(r, args[2]));
                if m <= 2 {
                    y -= 1;
                }
                let era = (if y >= 0 { y } else { y - 399 }) / 400;
                let yoe = y - era * 400;
                let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
                *out = lv_num(
                    (era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468) as f64,
                );
                return true;
            }
            if (ln == LN_READ && argc == 1) || (ln == LN_WRITE && argc == 2) {
                let file = if lv_type(args[0]) == LV_PROPLIST {
                    lv_get(r, core::ptr::null_mut(), c"vlistfile".as_ptr(), args[0])
                } else {
                    0
                };
                if lv_type(file) == LV_STRING {
                    let mut text = vec![0 as c_char; 32768];
                    let mut length = 0u32;
                    if ln == LN_WRITE {
                        let ok = lv_format(r, args[1], text.as_mut_ptr(), text.len())
                            && (*d).platform.write_file.is_some_and(|wf| {
                                let len = cstr_bytes(text.as_ptr()).len() as u32;
                                wf((*d).context, lv_cstr(r, file), text.as_ptr(), len)
                            });
                        *out = lv_num(if ok { 1.0 } else { 0.0 });
                    } else if (*d).platform.read_file.is_some_and(|rf| {
                        rf(
                            (*d).context,
                            lv_cstr(r, file),
                            text.as_mut_ptr(),
                            (text.len() - 1) as u32,
                            &mut length,
                        )
                    }) && length != 0
                    {
                        text[length as usize] = 0;
                        *out = lv_literal(r, text.as_ptr());
                    } else {
                        *out = 0;
                    }
                    return true;
                }
            }
        }

        if ln == LN_SAVEPROPSTODISK && argc == 2 {
            let mut text = vec![0 as c_char; 32768];
            let file = d10_path_base(lv_cstr(r, args[0]));
            let ok = lv_format(r, args[1], text.as_mut_ptr(), text.len())
                && (*d).platform.write_file.is_some_and(|wf| {
                    let len = cstr_bytes(text.as_ptr()).len() as u32;
                    wf((*d).context, file, text.as_ptr(), len)
                });
            *out = if ok { 0 } else { lv_num(-1.0) };
            return true;
        }
        if ln == LN_LOADPROPSFROMDISK && argc == 1 {
            let mut text = vec![0 as c_char; 32768];
            let mut length = 0u32;
            let file = d10_path_base(lv_cstr(r, args[0]));
            if !(*d).platform.read_file.is_some_and(|rf| {
                rf(
                    (*d).context,
                    file,
                    text.as_mut_ptr(),
                    (text.len() - 1) as u32,
                    &mut length,
                )
            }) || length == 0
            {
                *out = lv_num(-1.0);
                return true;
            }
            text[length as usize] = 0;
            *out = lv_literal(r, text.as_ptr());
            return true;
        }
        if ln == LN_PARAM && argc == 1 {
            *out = lv_param(r, lv_integer(r, args[0]) as u32);
            return true;
        }
        if ln == LN_STOPEVENT && argc == 0 {
            (*d).behavior_channel = 0;
            (*d).behavior_cursor = 0;
            if (*d).mouse_down_dispatch {
                (*d).mouse_down_dispatch = false;
                if dg_p_d85(&(*d).profile) {
                    (*d).await_release = (*d).mouse_down;
                    (*d).mouse_down = false;
                    (*d).mouse_released = false;
                    (*d).mouse_up_dispatch = false;
                }
            }
            if (*d).mouse_up_dispatch {
                (*d).mouse_up_dispatch = false;
            }
            return true;
        }
        if ln == LN_REGISTER {
            *out = lv_num(0.0);
            return true;
        }
        if ln == LN_GETOSDIRECTORY && argc == 0 {
            *out = lv_text(r, c"C:\\WINDOWS".as_ptr(), false);
            return true;
        }
        if ln == LN_QUICKTIMEVERSION && argc == 0 {
            *out = lv_num(6.0);
            return true;
        }
        if cstr_eq_ci(name, b"isdirectshowinstalled") && argc <= 1 {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_HALT && argc == 0 {
            (*d).quit = true;
            return true;
        }
        if ln == LN_INSTALLMENU {
            return true;
        }
        if ln == LN_MENU && argc == 1 {
            *out = 0;
            return true;
        }
        if ln == LN_BAFINDDRIVE && argc == 2 {
            *out = lv_text(r, c"".as_ptr(), false);
            return true;
        }
        if ln == LN_BASCREENINFO && argc == 1 {
            let what = cstr_bytes(lv_cstr(r, args[0]));
            let sw = if (*d).profile.stage_width != 0 {
                u32::from((*d).profile.stage_width)
            } else {
                800
            };
            let sh = if (*d).profile.stage_height != 0 {
                u32::from((*d).profile.stage_height)
            } else {
                600
            };
            let v = if d10_ends_ci(what, b"width") {
                sw as i32
            } else if d10_ends_ci(what, b"height") {
                sh as i32
            } else if d10_ends_ci(what, b"depth") {
                32
            } else {
                0
            };
            *out = lv_num(f64::from(v));
            return true;
        }
        if ln == LN_BAREGISTER {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_NEW && argc == 1 && lv_type(args[0]) == LV_VOID {
            *out = 0;
            return true;
        }
        if ln == LN_TIMEOUT
            && argc == 1
            && matches!(lv_type(args[0]), LV_STRING | LV_SYMBOL)
        {
            let timeout_name = lv_cstr(r, args[0]);
            let mut slot: Option<usize> = None;
            for i in 0..DG_TIMEOUTS as usize {
                if (*d).timeouts[i].active
                    && cstr_eq_ci_ptr((*d).timeouts[i].name.as_ptr(), timeout_name)
                {
                    slot = Some(i);
                    break;
                }
            }
            if slot.is_none() {
                for i in 0..DG_TIMEOUTS as usize {
                    if !(*d).timeouts[i].active {
                        slot = Some(i);
                        break;
                    }
                }
            }
            let Some(idx) = slot else {
                dg_error(d, c"timeout capacity".as_ptr(), timeout_name);
                return true;
            };
            write_c_buf(&mut (*d).timeouts[idx].name, cstr_bytes(timeout_name));
            *out = lv_make(LV_TIMEOUT, (idx as i32) + 1);
            return true;
        }
        if ln == LN_NEW && (argc == 4 || argc == 3) && lv_type(args[0]) == LV_TIMEOUT {
            let slot = (lv_id(args[0]) as u32).wrapping_sub(1);
            if slot >= DG_TIMEOUTS {
                return false;
            }
            let idx = slot as usize;
            let ms = lv_integer(r, args[1]) as u32;
            write_c_buf(&mut (*d).timeouts[idx].handler, cstr_bytes(lv_cstr(r, args[2])));
            (*d).timeouts[idx].period = ms;
            (*d).timeouts[idx].next = (((*d).clock / 60000) as u32).wrapping_add(ms);
            (*d).timeouts[idx].active = true;
            (*d).timeouts[idx].persistent = false;
            (*r).roots[(DG_TIMEOUT_ROOT + slot) as usize] = if argc == 4 { args[3] } else { 0 };
            *out = args[0];
            return true;
        }
        if ln == LN_FORGET && argc >= 1 && lv_type(args[0]) == LV_TIMEOUT {
            let slot = (lv_id(args[0]) as u32).wrapping_sub(1);
            if slot < DG_TIMEOUTS {
                (*d).timeouts[slot as usize].active = false;
                (*r).roots[(DG_TIMEOUT_ROOT + slot) as usize] = 0;
            }
            return true;
        }
        if ln == LN_SAVE && argc == 2 && lv_type(args[0]) == LV_CASTLIB {
            let lib = d10_castlib(d, lv_id(args[0]));
            if lib.is_null() {
                dg_error(d, c"new cast library".as_ptr(), c"invalid".as_ptr());
                return true;
            }
            let mut stem = [0 as c_char; 24];
            write_c_buf(&mut stem, cstr_bytes(d10_path_base(lv_cstr(r, args[1]))));
            if !dg_p_d85(&(*d).profile) {
                let slen = cstr_bytes(stem.as_ptr()).len();
                if let Some(dot) = (0..slen).rev().find(|&i| stem[i] as u8 == b'.') {
                    stem[dot] = 0;
                }
            }
            d10_cast_store_bind(d, lib, stem.as_ptr(), false);
            let ok = d6_save_cast(d, lib);
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            if !ok {
                dg_error(d, c"cast save".as_ptr(), c"failed".as_ptr());
            }
            return true;
        }
        if ln == LN_LABEL && argc == 1 && matches!(lv_type(args[0]), LV_STRING | LV_SYMBOL) {
            let label_name = lv_cstr(r, args[0]);
            let mv = &*(*d).movie;
            let mut frame_number = 0u32;
            for i in 0..mv.label_count as usize {
                let lbl = &*mv.labels.add(i);
                if cstr_eq_ci_ptr(lbl.name, label_name) {
                    frame_number = u32::from(lbl.frame);
                }
            }
            *out = lv_num(f64::from(frame_number));
            return true;
        }
        if matches!(ln, LN_PRELOAD | LN_PRELOADMEMBER)
            && argc == 1
            && lv_type(args[0]) == LV_MEMBER
        {
            let m = dg_member(d, lv_id(args[0]) as u32);
            let resident = !m.is_null()
                && (*m).type_ != 0
                && (matches!((*m).type_, 2 | 3 | 4 | 7 | 8 | 11)
                    || !dg_member_image(d, (*m).id).is_null()
                    || (*d)
                        .platform
                        .member_resident
                        .is_some_and(|f| f((*d).context, (*m).id, true)));
            *out = lv_num(if resident {
                f64::from((*m).number)
            } else {
                0.0
            });
            (*r).the_result = *out;
            return true;
        }
        if matches!(
            ln,
            LN_PRELOAD | LN_PRELOADMEMBER | LN_PRELOADCAST | LN_PRELOADNETTHING
        ) {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_FLUSHINPUTEVENTS && argc == 0 {
            (*d).key_count = 0;
            (*d).key_first = 0;
            return true;
        }
        if ln == LN_WINDOWPRESENT && argc == 1 {
            while !(*d).window_parent.is_null() {
                d = (*d).window_parent;
            }
            let name = lv_cstr(r, args[0]);
            let stem = window_stem(cstr_bytes(name));
            let registered = cstr_bytes((*d).window_movie_queue.as_ptr());
            let present = if !registered.is_empty() {
                registered.eq_ignore_ascii_case(cstr_bytes(stem.as_ptr()))
            } else {
                (*d).window_movie_name[0] != 0 && d10_stem_matches(b"CONTROL", cstr_bytes(name))
            };
            *out = lv_num(if present { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_TELL_CHILD && argc == 2 {
            let parent = if lv_type(args[0]) == LV_SPRITE {
                args[0]
            } else {
                lv_make(LV_SPRITE, lv_integer(r, args[0]))
            };
            *out = dg_film_tell(d, parent, lv_integer(r, args[1]) as u32);
            return true;
        }
        if matches!(ln, LN_SPRITE_FRAME | LN_SPRITE_LASTFRAME) && argc == 1 {
            let native_frame = dg_film_frame(d, args[0], ln == LN_SPRITE_LASTFRAME);
            if native_frame != 0 {
                *out = lv_num(f64::from(native_frame));
                return true;
            }
            let n = if lv_type(args[0]) == LV_SPRITE {
                lv_id(args[0]) as u32
            } else {
                lv_integer(r, args[0]) as u32
            };
            let m = if n < DG_SPRITES {
                dg_member(d, (*d).sprites[n as usize].value.member)
            } else {
                core::ptr::null()
            };
            if m.is_null() || (*m).film_count == 0 {
                *out = lv_num(0.0);
                return true;
            }
            let fc = u32::from((*m).film_count);
            let pose = if (*d).sprites[n as usize].film_frame < fc {
                (*d).sprites[n as usize].film_frame
            } else {
                fc - 1
            };
            *out = lv_num(f64::from(if ln == LN_SPRITE_LASTFRAME {
                fc
            } else {
                pose + 1
            }));
            return true;
        }
        if cstr_eq_ci(name, b"sprite_lastchannel") && argc == 1 {
            *out = lv_num(f64::from(dg_film_last_channel(d, args[0])));
            return true;
        }
        if ln == LN_SPRITE_GO && argc == 2 {
            let n = if lv_type(args[0]) == LV_SPRITE {
                lv_id(args[0]) as u32
            } else {
                lv_integer(r, args[0]) as u32
            };
            let mut frame: i64 = 0;
            if lv_type(args[1]) != LV_NUMBER {
                let label = lv_cstr(r, args[1]);
                let m = if n < DG_SPRITES {
                    dg_member(d, (*d).sprites[n as usize].value.member)
                } else {
                    core::ptr::null()
                };
                if !m.is_null() {
                    for i in 0..usize::from((*m).flash_label_count) {
                        let fl = &*(*m).flash_labels.add(i);
                        if cstr_eq_ci_ptr(fl.name, label) {
                            frame = i64::from(fl.frame);
                        }
                    }
                }
                if frame == 0 {
                    if let Some(trace) = (*d).platform.trace {
                        let mut text = [0 as c_char; 96];
                        let prefix = format!("FLASH_LABEL_PENDING sprite={n} label=");
                        write_c_parts(&mut text, &[prefix.as_bytes(), cstr_bytes(label)]);
                        trace((*d).context, text.as_ptr());
                    }
                    return true;
                }
            } else {
                frame = i64::from(lv_integer(r, args[1]));
            }
            if frame >= 1 && dg_film_go(d, args[0], frame as u32) {
                return true;
            }
            if n < DG_SPRITES && frame >= 1 {
                let target_f = (frame as u32) - 1;
                if (*d).sprites[n as usize].film_frame != target_f {
                    (*d).sprites[n as usize].film_frame = target_f;
                    dg_sprite_changed(d, n);
                }
                let s = &mut (*d).sprites[n as usize] as *mut dg_sprite_t;
                let m = dg_member(d, (*s).value.member);
                dg_film_stop_action(m, s);
                dg_flash_seek_sprite(d, s, m);
            }
            return true;
        }
        if ln == LN_FINDLABEL && argc == 2 && lv_type(args[0]) == LV_SPRITE {
            let n = lv_id(args[0]) as u32;
            let m = if n < DG_SPRITES {
                dg_member(d, (*d).sprites[n as usize].value.member)
            } else {
                core::ptr::null()
            };
            let label = lv_cstr(r, args[1]);
            let mut frame = 0u32;
            if !m.is_null() {
                for i in 0..usize::from((*m).flash_label_count) {
                    let fl = &*(*m).flash_labels.add(i);
                    if cstr_eq_ci_ptr(fl.name, label) {
                        frame = u32::from(fl.frame);
                    }
                }
            }
            *out = lv_num(f64::from(frame));
            return true;
        }
        if (dg_p_d85(&(*d).profile) || dg_p_d10(&(*d).profile))
            && matches!(
                ln,
                LN_QUEUE | LN_SETPLAYLIST | LN_GETPLAYLIST | LN_PLAY | LN_PLAYNEXT
            )
            && argc >= 1
            && lv_type(args[0]) == LV_SOUND
        {
            let ch = (lv_id(args[0]) as u32).wrapping_sub(1);
            if ch >= DG_SOUND_CHANNELS {
                dg_error(d, c"audio channel".as_ptr(), name);
                return true;
            }
            let idx = ch as usize;
            if ln == LN_PLAYNEXT && argc == 1 {
                (*d).sound_paused[idx] = false;
                if (*d).sound_queue_count[idx] != 0 {
                    d85_sound_next(d, ch);
                    (*d).sound_chain[idx] = true;
                } else {
                    (*d).sounds[idx] = 0;
                    (*d).sound_puppet[idx] = false;
                    (*d).sound_serial[idx] = (*d).sound_serial[idx].wrapping_add(1);
                    (*d).sound_chain[idx] = false;
                    dg_play_member(d, ch, core::ptr::null());
                }
                return true;
            }
            if ln == LN_QUEUE && argc == 2 {
                let entry = d85_sound_entry(d, args[1]);
                d85_sound_queue(d, ch, entry);
                return true;
            }
            if ln == LN_SETPLAYLIST && argc == 2 {
                (*d).sound_queue_count[idx] = 0;
                let count = if lv_type(args[1]) == LV_LIST {
                    lv_count(r, args[1])
                } else {
                    0
                };
                for i in 1..=count {
                    let entry = d85_sound_entry(d, lv_at(r, args[1], i));
                    d85_sound_queue(d, ch, entry);
                }
                return true;
            }
            if ln == LN_GETPLAYLIST && argc == 1 {
                let mut items = [0u64; DG_SOUND_QUEUE as usize];
                let qcount = usize::from((*d).sound_queue_count[idx]);
                for i in 0..qcount {
                    let pair = [
                        lv_symbol(r, c"member".as_ptr()),
                        lv_make(LV_MEMBER, (*d).sound_queue[idx][i] as i32),
                    ];
                    items[i] = lv_list(r, 2, pair.as_ptr(), true);
                }
                *out = lv_list(r, qcount as u32, items.as_ptr(), false);
                return true;
            }
            if ln == LN_PLAY && argc == 1 {
                if (*d).sound_paused[idx] {
                    if let Some(sp) = (*d).platform.sound_pause {
                        sp((*d).context, ch, false);
                        (*d).sound_paused[idx] = false;
                    } else {
                        dg_error(d, c"sound pause service unavailable".as_ptr(), name);
                    }
                }
                if !d85_sound_busy(d, ch) && (*d).sound_queue_count[idx] != 0 {
                    d85_sound_next(d, ch);
                }
                (*d).sound_chain[idx] = true;
                return true;
            }
            if ln == LN_PLAY && argc == 2 && lv_type(args[1]) == LV_PROPLIST {
                let entry = d85_sound_entry(d, args[1]);
                d85_sound_start(d, ch, entry);
                (*d).sound_chain[idx] = true;
                return true;
            }
            if ln == LN_PLAY && argc == 2 {
                (*d).sound_chain[idx] = true;
            }
        }
        if ln == LN_PLAY
            && argc == 2
            && lv_type(args[0]) == LV_SOUND
            && lv_type(args[1]) == LV_MEMBER
        {
            let play_channel = (lv_id(args[0]) as u32).wrapping_sub(1);
            if play_channel >= DG_SOUND_CHANNELS {
                dg_error(d, c"audio channel".as_ptr(), name);
                return true;
            }
            let m = dg_member(d, lv_id(args[1]) as u32);
            if !m.is_null() && (*m).type_ == 6 {
                let idx = play_channel as usize;
                (*d).sounds[idx] = (*m).id;
                (*d).sound_puppet[idx] = true;
                (*d).sound_serial[idx] = (*d).sound_serial[idx].wrapping_add(1);
                dg_play_member(d, play_channel, m);
            } else if let Some(trace) = (*d).platform.trace {
                trace((*d).context, c"SOUND_PLAY_EMPTY".as_ptr());
            }
            return true;
        }
        if matches!(ln, LN_SPRITE_GETAPROP | LN_SPRITE_SETAPROP)
            && argc >= 2
            && lv_type(args[0]) == LV_SPRITE
        {
            let prop = lv_cstr(r, args[1]);
            let instance = dg_behavior_property(d, lv_id(args[0]) as u32, prop);
            if ln == LN_SPRITE_GETAPROP {
                *out = if lv_type(instance) == LV_INSTANCE {
                    lv_get(r, core::ptr::null_mut(), prop, instance)
                } else {
                    0
                };
            } else if argc >= 3 && lv_type(instance) == LV_INSTANCE {
                lv_set(r, core::ptr::null_mut(), prop, instance, args[2]);
            }
            return true;
        }
        if ln == LN_ISBUSY && argc == 1 && lv_type(args[0]) == LV_SOUND {
            let sid = lv_id(args[0]);
            let busy = sid >= 1
                && (sid as u32) <= DG_SOUND_CHANNELS
                && (*d)
                    .platform
                    .sound_busy
                    .is_some_and(|f| f((*d).context, (sid as u32) - 1));
            *out = lv_num(if busy { 1.0 } else { 0.0 });
            return true;
        }
        if argc == 2 && lv_type(args[0]) == LV_SPRITE && cstr_eq_ci(name, b"setvolume") {
            let s = dg_sprite(d, args[0]);
            if s.is_null() || (*s).value.type_ == 0 {
                return false;
            }
            let m = dg_member(d, (*s).value.member);
            if !dg_is_video(m) || (*m).source_xtra != 3 {
                return false;
            }
            // DirectMedia accepts decibels. The mixer uses linear amplitude.
            let db = lv_number(r, args[1]);
            if !db.is_finite() {
                dg_error(d, c"invalid video control".as_ptr(), name);
                return true;
            }
            d10_video_init(d, s);
            (*s).video_volume = (255.0 * 10_f64.powf(db.min(0.0) / 20.0)).round() as u32;
            (*s).video_serial = (*s).video_serial.wrapping_add(1);
            dg_sprite_changed(d, lv_id(args[0]) as u32);
            *out = 0;
            return true;
        }
        if matches!(ln, LN_VIDEOPAUSE | LN_VIDEOPLAY | LN_VIDEOSEEK | LN_VIDEOSTOP)
            && argc >= 1
            && lv_type(args[0]) == LV_SPRITE
        {
            let s = dg_sprite(d, args[0]);
            let m = if !s.is_null() && (*s).value.type_ != 0 {
                dg_member(d, (*s).value.member)
            } else {
                core::ptr::null()
            };
            if !dg_is_video(m) {
                return true;
            }
            d10_video_init(d, s);
            match ln {
                LN_VIDEOPLAY => {
                    if (*s).video_time >= f64::from((*m).samples) {
                        d10_video_seek(s, m, 0.0);
                    }
                    (*s).video_rate = 1.0;
                }
                LN_VIDEOPAUSE => {
                    (*s).video_rate = 0.0;
                }
                LN_VIDEOSTOP => {
                    (*s).video_rate = 0.0;
                    d10_video_seek(s, m, 0.0);
                }
                _ if argc >= 2 => {
                    d10_video_seek(s, m, lv_number(r, args[1]) * 6.0 / 10.0);
                }
                _ => {}
            }
            (*s).video_serial = (*s).video_serial.wrapping_add(1);
            dg_sprite_changed(d, lv_id(args[0]) as u32);
            return true;
        }
        if dg_p_d85(&(*d).profile) {
            if matches!(ln, LN_TICKS | LN_MILLISECONDS) && argc == 0 {
                *out = lv_num(if ln == LN_TICKS {
                    f64::from((*d).ticks)
                } else {
                    ((*d).clock / 60000) as f64
                });
                return true;
            }
            if ln == LN_PARSESTRING && argc == 2 && lv_type(args[0]) == LV_PROPLIST {
                let text = cstr_bytes(lv_cstr(r, args[1]));
                let mut x = D85Xml {
                    data: text,
                    p: 0,
                    error: None,
                };
                loop {
                    x.space();
                    if x.starts(b"<?") {
                        x.skip_to(b"?>");
                    } else if x.starts(b"<!") {
                        x.skip_to(b">");
                    } else {
                        break;
                    }
                }
                let root = d85_xml_element(r, &mut x, 0);
                if let Some(err) = x.error {
                    lv_set(
                        r,
                        core::ptr::null_mut(),
                        c"xmlerror".as_ptr(),
                        args[0],
                        lv_text(r, err, false),
                    );
                    *out = lv_num(-1.0);
                    return true;
                }
                let child_list = lv_list(r, 1, &root, false);
                lv_set(
                    r,
                    core::ptr::null_mut(),
                    c"child".as_ptr(),
                    args[0],
                    child_list,
                );
                lv_set(r, core::ptr::null_mut(), c"xmlerror".as_ptr(), args[0], 0);
                *out = lv_num(0.0);
                return true;
            }
            if ln == LN_GETERROR && argc == 1 && lv_type(args[0]) == LV_PROPLIST {
                *out = lv_get(r, core::ptr::null_mut(), c"xmlerror".as_ptr(), args[0]);
                return true;
            }
        }
        if ln == LN_HANDLERS
            && argc == 1
            && matches!(lv_type(args[0]), LV_INSTANCE | LV_SCRIPT)
        {
            let script = if lv_type(args[0]) == LV_SCRIPT {
                args[0]
            } else {
                lv_get(r, core::ptr::null_mut(), c"script".as_ptr(), args[0])
            };
            let mut names = [0u64; 128];
            let mut count = 0usize;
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
                    if h.member == member && cstr_eq_ci_ptr(h.cast, cast_name) {
                        names[count] = lv_symbol(r, h.name);
                        count += 1;
                    }
                }
            }
            *out = lv_list(r, count as u32, names.as_ptr(), false);
            return true;
        }
        if matches!(ln, LN_PAUSE | LN_PLAY) && argc == 1 && lv_type(args[0]) == LV_SOUND {
            let channel = lv_id(args[0]) as u32;
            if channel == 0 || channel > DG_SOUND_CHANNELS {
                dg_error(d, c"sound channel".as_ptr(), name);
            } else if let Some(sound_pause) = (*d).platform.sound_pause {
                sound_pause((*d).context, channel - 1, ln == LN_PAUSE);
                (*d).sound_paused[(channel - 1) as usize] = ln == LN_PAUSE;
            } else {
                dg_error(d, c"sound pause service unavailable".as_ptr(), name);
            }
            return true;
        }
        if dg_imaging_call(d, name, argc, a, out) {
            return true;
        }
        if ln == LN_GOTOFRAME && argc == 2 && lv_type(args[0]) == LV_SPRITE {
            return d10_call(d, c"sprite_go".as_ptr(), 2, a, out);
        }
        if ln == LN_STOP && argc == 1 && lv_type(args[0]) == LV_SPRITE {
            let n = lv_id(args[0]) as u32;
            if n < DG_SPRITES {
                (*d).sprites[n as usize].film_paused = true;
                dg_flash_play(d, n, false);
            }
            return true;
        }
        if ln == LN_SOUND_PLAYFILE && argc == 2 {
            let channel = lv_integer(r, args[0]);
            if channel < 1 || (channel as u32) > DG_SOUND_CHANNELS {
                dg_error(d, c"sound channel".as_ptr(), name);
                return true;
            }
            dg_play_stream_path(d, (channel as u32) - 1, lv_cstr(r, args[1]));
            return true;
        }
        if argc >= 1
            && d10_flash_slot(d, args[0]) != 0
            && matches!(
                ln,
                LN_SETTEXT
                    | LN_SETTEXTFORMAT
                    | LN_GETTEXTFORMAT
                    | LN_GOTOANDSTOP
                    | LN_GOTOANDPLAY
                    | LN_PLAY
                    | LN_STOP
            )
        {
            let slot = (d10_flash_slot(d, args[0]) - 1) as usize;
            let sprite = (*d).flash_objects[slot].sprite;
            let m = dg_member(d, (*d).sprites[sprite as usize].value.member);
            let field = dg_flash_field_find(m, (*d).flash_objects[slot].name.as_ptr());
            if ln == LN_SETTEXT && argc >= 2 {
                let mut decoded = [0u8; 2048];
                d10_flash_unescape(cstr_bytes(lv_cstr(r, args[1])), &mut decoded);
                let dec_ptr = decoded.as_ptr() as *const c_char;
                let tv = lv_text(r, dec_ptr, false);
                lv_set(r, core::ptr::null_mut(), c"text".as_ptr(), args[0], tv);
                if !field.is_null() {
                    let h = d10_flash_text_height(d, field, args[0], dec_ptr);
                    lv_set(
                        r,
                        core::ptr::null_mut(),
                        c"textheight".as_ptr(),
                        args[0],
                        lv_num(f64::from(h)),
                    );
                }
                dg_sprite_changed(d, sprite);
            }
            if ln == LN_GETTEXTFORMAT {
                let pairs = [
                    lv_text(r, c"size".as_ptr(), true),
                    lv_get(r, core::ptr::null_mut(), c"size".as_ptr(), args[0]),
                    lv_text(r, c"color".as_ptr(), true),
                    lv_get(r, core::ptr::null_mut(), c"color".as_ptr(), args[0]),
                ];
                *out = lv_list(r, pairs.len() as u32, pairs.as_ptr(), true);
            }
            if ln == LN_SETTEXTFORMAT {
                let format = if argc >= 4 {
                    args[3]
                } else if argc >= 2 {
                    args[1]
                } else {
                    0
                };
                if argc >= 4 {
                    if let Some(trace) = (*d).platform.trace {
                        trace((*d).context, c"FLASH_FORMAT_RANGE_PENDING".as_ptr());
                    }
                } else if lv_type(format) == LV_PROPLIST {
                    let size = lv_get(r, core::ptr::null_mut(), c"size".as_ptr(), format);
                    if lv_type(size) == LV_NUMBER && lv_numeric(size) > 0.0 {
                        lv_set(r, core::ptr::null_mut(), c"size".as_ptr(), args[0], size);
                    }
                    let color = lv_get(r, core::ptr::null_mut(), c"color".as_ptr(), format);
                    if lv_type(color) != LV_VOID {
                        lv_set(r, core::ptr::null_mut(), c"color".as_ptr(), args[0], color);
                    }
                    if !field.is_null() {
                        let text = lv_cstr(
                            r,
                            lv_get(r, core::ptr::null_mut(), c"text".as_ptr(), args[0]),
                        );
                        let h = d10_flash_text_height(d, field, args[0], text);
                        lv_set(
                            r,
                            core::ptr::null_mut(),
                            c"textheight".as_ptr(),
                            args[0],
                            lv_num(f64::from(h)),
                        );
                    }
                    dg_sprite_changed(d, sprite);
                }
            }
            return true;
        }
        if matches!(ln, LN_SETVARIABLE | LN_GETVARIABLE)
            && argc >= 2
            && lv_type(args[0]) == LV_SPRITE
            && lv_id(args[0]) >= 1
            && (lv_id(args[0]) as u32) < DG_SPRITES
        {
            let sid = lv_id(args[0]);
            let m = dg_member(d, (*d).sprites[sid as usize].value.member);
            let variable = lv_cstr(r, args[1]);
            let mut field: *const dg_flash_field_t = core::ptr::null();
            if !m.is_null() {
                for i in 0..usize::from((*m).flash_field_count) {
                    let f = (*m).flash_fields.add(i);
                    if cstr_eq_ci_ptr((*f).variable, variable) {
                        field = f;
                    }
                }
            }
            if field.is_null() {
                if let Some(trace) = (*d).platform.trace {
                    let mut text = [0 as c_char; 96];
                    let prefix = format!("FLASH_VARIABLE_PENDING sprite={sid} name=");
                    write_c_parts(&mut text, &[prefix.as_bytes(), cstr_bytes(variable)]);
                    trace((*d).context, text.as_ptr());
                }
                *out = 0;
                return true;
            }
            let mut object: lv_t = 0;
            d10_flash_get(d, (*field).name, args[0], &mut object);
            if lv_type(object) != LV_PROPLIST {
                return true;
            }
            if ln == LN_SETVARIABLE && argc >= 3 {
                let mut decoded = [0u8; 2048];
                d10_flash_unescape(cstr_bytes(lv_cstr(r, args[2])), &mut decoded);
                let dec_ptr = decoded.as_ptr() as *const c_char;
                let tv = lv_text(r, dec_ptr, false);
                lv_set(r, core::ptr::null_mut(), c"text".as_ptr(), object, tv);
                let h = d10_flash_text_height(d, field, object, dec_ptr);
                lv_set(
                    r,
                    core::ptr::null_mut(),
                    c"textheight".as_ptr(),
                    object,
                    lv_num(f64::from(h)),
                );
                dg_sprite_changed(d, sid as u32);
            } else if ln == LN_GETVARIABLE {
                *out = lv_get(r, core::ptr::null_mut(), c"text".as_ptr(), object);
            }
            return true;
        }
        if matches!(ln, LN_SETFLASHPROPERTY | LN_GETFLASHPROPERTY)
            && argc >= 3
            && lv_type(args[0]) == LV_SPRITE
        {
            let mut key = [0 as c_char; 32];
            let prop_bytes = cstr_bytes(lv_cstr(r, args[2]));
            let prefix: &[u8] = if prop_bytes.first() == Some(&b'_') {
                b""
            } else {
                b"_"
            };
            write_c_parts(&mut key, &[prefix, prop_bytes]);
            for c in &mut key {
                if *c == 0 {
                    break;
                }
                let b = *c as u8;
                if b.is_ascii_uppercase() {
                    *c = (b + 32) as c_char;
                }
            }
            if cstr_eq_ci(key.as_ptr(), b"_posx") {
                write_c_buf(&mut key, b"_x");
            } else if cstr_eq_ci(key.as_ptr(), b"_posy") {
                write_c_buf(&mut key, b"_y");
            }
            let channel = lv_id(args[0]);
            let m = if channel > 0 && (channel as u32) < DG_SPRITES {
                dg_member(d, (*d).sprites[channel as usize].value.member)
            } else {
                core::ptr::null()
            };
            let target = lv_cstr(r, args[1]);
            if !m.is_null()
                && (*m).source_xtra == 1
                && (*m).flash_clip_count == 0
                && dg_flash_field_find(m, target).is_null()
            {
                let mut found = false;
                if !(*m).film_frames.is_null() {
                    for f in 0..usize::from((*m).film_count) {
                        let ff = &*(*m).film_frames.add(f);
                        for l in 0..usize::from(ff.count) {
                            let layer = &*ff.layers.add(l);
                            if !layer.name.is_null() && cstr_eq_ci_ptr(layer.name, target) {
                                found = true;
                            }
                        }
                    }
                }
                if !found {
                    if let Some(trace) = (*d).platform.trace {
                        let mut message = [0 as c_char; 128];
                        let tb = cstr_bytes(target);
                        let pfx = format!("FLASH_TARGET_ABSENT sprite={channel} name=");
                        write_c_parts(&mut message, &[pfx.as_bytes(), &tb[..tb.len().min(64)]]);
                        trace((*d).context, message.as_ptr());
                    }
                    *out = lv_num(0.0);
                    return true;
                }
            }
            let mut object: lv_t = 0;
            d10_flash_get(d, target, args[0], &mut object);
            if lv_type(object) != LV_PROPLIST {
                *out = 0;
                return true;
            }
            if ln == LN_SETFLASHPROPERTY && argc >= 4 {
                lv_set(r, core::ptr::null_mut(), key.as_ptr(), object, args[3]);
                if channel >= 1 && (channel as u32) < DG_SPRITES {
                    dg_sprite_changed(d, channel as u32);
                }
            } else {
                *out = lv_get(r, core::ptr::null_mut(), key.as_ptr(), object);
            }
            return true;
        }
        if ln == LN_BAREADBINFILE && argc >= 1 {
            let mut virtual_path = [0 as c_char; 96];
            let mut length = 0u32;
            *out = 0;
            let raw_path = lv_cstr(r, args[0]);
            let mut ini_data = vec![0u8; 16384];
            let ok = d10_data_path(cstr_bytes(raw_path), &mut virtual_path)
                && (*d).platform.read_data.is_some_and(|rd| {
                    rd(
                        (*d).context,
                        virtual_path.as_ptr(),
                        ini_data.as_mut_ptr() as *mut c_char,
                        ini_data.len() as u32,
                        &mut length,
                    )
                });
            if !ok {
                if let Some(trace) = (*d).platform.trace {
                    let mut text = [0 as c_char; 160];
                    write_c_parts(&mut text, &[b"DATA_FILE_MISSING ", cstr_bytes(raw_path)]);
                    trace((*d).context, text.as_ptr());
                }
                return true;
            }
            *out = lv_byte_list(r, ini_data.as_ptr(), length);
            return true;
        }
        if ln == LN_BAREADINI && argc == 4 {
            let file = d10_path_base(lv_cstr(r, args[3]));
            let mut ini_data = vec![0u8; 16384];
            let mut length = 0u32;
            let mut hit = D10IniHit::default();
            if (*d).platform.read_file.is_some_and(|rf| {
                rf(
                    (*d).context,
                    file,
                    ini_data.as_mut_ptr() as *mut c_char,
                    ini_data.len() as u32,
                    &mut length,
                )
            }) && (length as usize) <= ini_data.len()
            {
                hit = d10_ini_scan(
                    &ini_data[..length as usize],
                    cstr_bytes(lv_cstr(r, args[0])),
                    cstr_bytes(lv_cstr(r, args[1])),
                );
            }
            *out = if hit.key_found {
                lv_bytes(
                    r,
                    ini_data[hit.value_start..].as_ptr() as *const c_void,
                    hit.value_length as u32,
                )
            } else {
                args[2]
            };
            return true;
        }
        if ln == LN_BAWRITEINI && argc == 4 {
            let file = d10_path_base(lv_cstr(r, args[3]));
            let section_ptr = lv_cstr(r, args[0]);
            let key_ptr = lv_cstr(r, args[1]);
            let value_ptr = lv_cstr(r, args[2]);
            let section = cstr_bytes(section_ptr);
            let key = cstr_bytes(key_ptr);
            let value = cstr_bytes(value_ptr);
            let mut ini_data = vec![0u8; 16384];
            let mut length = 0u32;
            if !(*d).platform.read_file.is_some_and(|rf| {
                rf(
                    (*d).context,
                    file,
                    ini_data.as_mut_ptr() as *mut c_char,
                    ini_data.len() as u32,
                    &mut length,
                )
            }) || (length as usize) > ini_data.len()
            {
                length = 0;
            }
            let len = length as usize;
            let hit = d10_ini_scan(&ini_data[..len], section, key);
            let data_tail = if len != 0 { ini_data[len - 1] } else { b'\n' };
            let insert_tail = if hit.section_insert != 0 && hit.section_insert <= len {
                ini_data[hit.section_insert - 1]
            } else {
                b'\n'
            };
            if key.len() + 1 + value.len() + 2 >= 192 || 1 + section.len() + 3 >= 96 {
                dg_error(d, c"ini entry capacity".as_ptr(), key_ptr);
                return true;
            }
            let mut line = Vec::with_capacity(key.len() + value.len() + 3);
            line.extend_from_slice(key);
            line.push(b'=');
            line.extend_from_slice(value);
            line.extend_from_slice(b"\r\n");

            let mut header = Vec::with_capacity(section.len() + 4);
            header.push(b'[');
            header.extend_from_slice(section);
            header.extend_from_slice(b"]\r\n");

            const INI_OUT_CAP: usize = 16640;
            let mut ini_out = Vec::with_capacity(INI_OUT_CAP);
            let mut fits = true;
            let mut append = |src: &[u8]| {
                if ini_out.len() + src.len() > INI_OUT_CAP {
                    fits = false;
                } else {
                    ini_out.extend_from_slice(src);
                }
            };
            if hit.key_found {
                append(&ini_data[..hit.key_start]);
                append(&line);
                append(&ini_data[hit.key_end..len]);
            } else if hit.section_found {
                append(&ini_data[..hit.section_insert]);
                if hit.section_insert != 0 && insert_tail != b'\n' {
                    append(b"\r\n");
                }
                append(&line);
                append(&ini_data[hit.section_insert..len]);
            } else {
                append(&ini_data[..len]);
                if len != 0 && data_tail != b'\n' {
                    append(b"\r\n");
                }
                append(&header);
                append(&line);
            }
            if !fits {
                dg_error(d, c"ini file capacity".as_ptr(), file);
                return true;
            }
            let ok = (*d).platform.write_file.is_some_and(|wf| {
                wf(
                    (*d).context,
                    file,
                    ini_out.as_ptr() as *const c_char,
                    ini_out.len() as u32,
                )
            });
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_BAWRITEFILE && argc == 2 {
            let file = d10_path_base(lv_cstr(r, args[0]));
            let text = lv_cstr(r, args[1]);
            let ok = (*d).platform.write_file.is_some_and(|wf| {
                wf((*d).context, file, text, cstr_bytes(text).len() as u32)
            });
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            return true;
        }
        if matches!(ln, LN_BACOPYFILE | LN_BACOPYFILEPROGRESS | LN_COPYFILE) && argc >= 2 {
            let mut ini_data = vec![0u8; 16384];
            let mut length = 0u32;
            let from = lv_cstr(r, args[0]);
            if let (Some(rf), Some(wf)) = ((*d).platform.read_file, (*d).platform.write_file) {
                if rf(
                    (*d).context,
                    d10_path_base(from),
                    ini_data.as_mut_ptr() as *mut c_char,
                    ini_data.len() as u32,
                    &mut length,
                ) && length != 0
                {
                    let mut target = [0 as c_char; 128];
                    write_c_buf(&mut target, cstr_bytes(d10_path_base(lv_cstr(r, args[1]))));
                    wf(
                        (*d).context,
                        target.as_ptr(),
                        ini_data.as_ptr() as *const c_char,
                        length,
                    );
                }
            }
            *out = lv_num(if ln == LN_COPYFILE { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_BARENAMEFILE && argc >= 2 {
            let from = d10_path_base(lv_cstr(r, args[0]));
            let mut target = [0 as c_char; 128];
            write_c_buf(&mut target, cstr_bytes(d10_path_base(lv_cstr(r, args[1]))));
            let mut ok = false;
            if let Some(rename_file) = (*d).platform.rename_file {
                ok = rename_file((*d).context, from, target.as_ptr());
            } else if let (Some(rf), Some(wf)) = ((*d).platform.read_file, (*d).platform.write_file)
            {
                let mut ini_data = vec![0u8; 16384];
                let mut length = 0u32;
                if rf(
                    (*d).context,
                    from,
                    ini_data.as_mut_ptr() as *mut c_char,
                    ini_data.len() as u32,
                    &mut length,
                ) && length != 0
                {
                    ok = wf(
                        (*d).context,
                        target.as_ptr(),
                        ini_data.as_ptr() as *const c_char,
                        length,
                    );
                    if ok {
                        wf((*d).context, from, c"".as_ptr(), 0);
                    }
                }
            }
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_BAREADFILE && argc == 1 {
            let mut ini_data = vec![0u8; 16384];
            let mut length = 0u32;
            let file = d10_path_base(lv_cstr(r, args[0]));
            if (*d).platform.read_file.is_some_and(|rf| {
                rf(
                    (*d).context,
                    file,
                    ini_data.as_mut_ptr() as *mut c_char,
                    ini_data.len() as u32,
                    &mut length,
                )
            }) && (length as usize) <= ini_data.len()
            {
                *out = lv_bytes(r, ini_data.as_ptr() as *const c_void, length);
            } else {
                *out = lv_text(r, c"".as_ptr(), false);
            }
            return true;
        }
        if ln == LN_BASYSTEMTIME && argc >= 1 {
            let seconds = (*d).ticks / 60;
            let hh = 10 + (seconds / 3600) % 12;
            let mm = (seconds / 60) % 60;
            let ss = seconds % 60;
            let fmt = cstr_bytes(lv_cstr(r, args[0]));
            let mut buf = [0 as c_char; 64];
            let mut pos = 0usize;
            let mut i = 0usize;
            while i < fmt.len() && pos + 4 < buf.len() {
                if fmt[i] == b'%' && i + 1 < fmt.len() {
                    let zero = fmt[i + 1] == b'0';
                    let spec = if zero {
                        fmt.get(i + 2).copied().unwrap_or(0)
                    } else {
                        fmt[i + 1]
                    };
                    let val = match spec {
                        b'H' | b'h' => Some(hh),
                        b'M' | b'm' => Some(mm),
                        b'S' | b's' => Some(ss),
                        _ => None,
                    };
                    if let Some(v) = val {
                        let s = if zero {
                            format!("{v:02}")
                        } else {
                            format!("{v}")
                        };
                        let avail = buf.len() - 1 - pos;
                        let take = s.len().min(avail);
                        for &b in &s.as_bytes()[..take] {
                            buf[pos] = b as c_char;
                            pos += 1;
                        }
                        i += if zero { 3 } else { 2 };
                        continue;
                    }
                }
                buf[pos] = fmt[i] as c_char;
                pos += 1;
                i += 1;
            }
            buf[pos] = 0;
            *out = lv_text(r, buf.as_ptr(), false);
            return true;
        }
        if ln == LN_BAFILEPERMISSIONS && argc >= 1 {
            *out = lv_text(r, c"rw".as_ptr(), false);
            return true;
        }
        if ln == LN_BAFILEAGE && argc >= 1 {
            *out = lv_num(0.0);
            return true;
        }
        if ln == LN_VECTOR && argc <= 3 {
            let vx = if argc >= 1 { lv_number(r, args[0]) } else { 0.0 };
            let vy = if argc >= 2 { lv_number(r, args[1]) } else { 0.0 };
            let vz = if argc >= 3 { lv_number(r, args[2]) } else { 0.0 };
            let pairs = [
                lv_symbol(r, c"x".as_ptr()),
                lv_num(vx),
                lv_symbol(r, c"y".as_ptr()),
                lv_num(vy),
                lv_symbol(r, c"z".as_ptr()),
                lv_num(vz),
            ];
            *out = lv_list(r, 6, pairs.as_ptr(), true);
            return true;
        }
        if ln == LN_DISTANCETO
            && argc == 2
            && lv_type(args[0]) == LV_PROPLIST
            && lv_type(args[1]) == LV_PROPLIST
        {
            let dx = lv_number(r, lv_get(r, core::ptr::null_mut(), c"x".as_ptr(), args[0]))
                - lv_number(r, lv_get(r, core::ptr::null_mut(), c"x".as_ptr(), args[1]));
            let dy = lv_number(r, lv_get(r, core::ptr::null_mut(), c"y".as_ptr(), args[0]))
                - lv_number(r, lv_get(r, core::ptr::null_mut(), c"y".as_ptr(), args[1]));
            let dz = lv_number(r, lv_get(r, core::ptr::null_mut(), c"z".as_ptr(), args[0]))
                - lv_number(r, lv_get(r, core::ptr::null_mut(), c"z".as_ptr(), args[1]));
            *out = lv_num((dx * dx + dy * dy + dz * dz).sqrt());
            return true;
        }
        if ln == LN_BASTAGEHANDLE && argc == 0 {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_BADISABLEMOUSE && argc >= 1 {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_BASETFILEATTRIBUTES && argc >= 1 {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_BAGETFILENAME && argc >= 1 {
            *out = lv_text(r, c"".as_ptr(), false);
            return true;
        }
        if ln == LN_BASETWALLPAPER && argc >= 1 {
            *out = lv_num(0.0);
            return true;
        }
        if ln == LN_PALETTEINDEX && argc == 1 {
            let idx = lv_integer(r, args[0]).clamp(0, 255) as usize;
            let pal = if !(*d).movie.is_null() {
                dg_stage_palette(d)
            } else {
                core::ptr::null()
            };
            let rgb = if !pal.is_null() {
                (*pal.add(idx)) & 0x00ff_ffff
            } else {
                0
            };
            *out = crate::lingo::color_value(r, lv_make(LV_COLOR, rgb as i32));
            return true;
        }
        if matches!(ln, LN_POSTNETTEXT | LN_GETNETTEXT) && argc >= 1 {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_NETDONE && argc <= 1 {
            *out = lv_num(1.0);
            return true;
        }
        if ln == LN_NETERROR && argc <= 1 {
            *out = lv_num(4146.0);
            return true;
        }
        if ln == LN_NETTEXTRESULT && argc <= 1 {
            *out = lv_text(r, c"".as_ptr(), false);
            return true;
        }
        if ln == LN_GOTONETPAGE && argc >= 1 {
            return true;
        }
        if ln == LN_GETPREFERENCES && argc == 0 {
            *out = lv_num(0.0);
            return true;
        }
        if ln == LN_GETSECTION && argc >= 1 {
            *out = lv_text(r, c"".as_ptr(), false);
            return true;
        }
        if ln == LN_SETSECTION && argc >= 2 {
            *out = lv_num(0.0);
            return true;
        }
        if ln == LN_INFLATE && argc == 3 && lv_type(args[0]) == LV_LIST {
            let dx = lv_number(r, args[1]);
            let dy = lv_number(r, args[2]);
            *out = lv_rect(
                r,
                lv_number(r, lv_at(r, args[0], 1)) - dx,
                lv_number(r, lv_at(r, args[0], 2)) - dy,
                lv_number(r, lv_at(r, args[0], 3)) + dx,
                lv_number(r, lv_at(r, args[0], 4)) + dy,
            );
            return true;
        }
        if dg_p_d85(&(*d).profile) || dg_p_d10(&(*d).profile) {
            if matches!(ln, LN_POINTTOWORD | LN_POINTTOCHAR | LN_POINTTOLINE)
                && argc == 2
                && lv_type(args[0]) == LV_SPRITE
            {
                let channel = lv_id(args[0]) as u32;
                let mut index = d85_sprite_char(d, channel, args[1]);
                if ln == LN_POINTTOLINE {
                    if channel == 0 || channel >= DG_SPRITES || lv_type(args[1]) != LV_LIST {
                        *out = lv_num(-1.0);
                        return true;
                    }
                    let m = dg_member(d, (*d).sprites[channel as usize].value.member);
                    if m.is_null() || ((*m).type_ != 3 && (*m).type_ != 7) {
                        *out = lv_num(-1.0);
                        return true;
                    }
                    let text = cstr_bytes(d85_member_text(d, m));
                    if index < 0 {
                        if let Some(text_char_at) = (*d).platform.text_char_at {
                            let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
                            dg_sprite_bounds(
                                d,
                                &(*d).sprites[channel as usize],
                                &mut l,
                                &mut t,
                                &mut rr,
                                &mut b,
                            );
                            let px = lv_integer(r, lv_at(r, args[1], 1)) - l;
                            let py = lv_integer(r, lv_at(r, args[1], 2)) - t;
                            if px >= 0 && px < rr - l && py >= 0 && py < b - t {
                                index = text_char_at((*d).context, (*m).id, channel, 0, py);
                            }
                        }
                    }
                    if index >= 0 {
                        let at = d85_char_byte(text, index);
                        let mut line_num = 1i32;
                        for &b in &text[..at] {
                            if b == b'\r' {
                                line_num += 1;
                            }
                        }
                        *out = lv_num(f64::from(line_num));
                        return true;
                    }
                    let (mut l, mut t, mut rr, mut b) = (0, 0, 0, 0);
                    dg_sprite_bounds(
                        d,
                        &(*d).sprites[channel as usize],
                        &mut l,
                        &mut t,
                        &mut rr,
                        &mut b,
                    );
                    let px = lv_integer(r, lv_at(r, args[1], 1)) - l;
                    let py = lv_integer(r, lv_at(r, args[1], 2)) - t;
                    if px < 0 || px >= rr - l || py < 0 || py >= b - t {
                        *out = lv_num(-1.0);
                        return true;
                    }
                    let mut pitch = lv_integer(
                        r,
                        lv_get(
                            r,
                            core::ptr::null_mut(),
                            c"lineHeight".as_ptr(),
                            lv_make(LV_MEMBER, (*m).id as i32),
                        ),
                    );
                    if pitch <= 0 {
                        pitch = 14;
                    }
                    let mut scroll = 0i32;
                    for i in 0..(*d).field_count as usize {
                        if (*d).field_members[i] == (*m).id {
                            scroll = (*d).field_scroll[i];
                        }
                    }
                    let mut total_lines = 1i32;
                    for &ch in text {
                        if ch == b'\r' {
                            total_lines += 1;
                        }
                    }
                    let line_num = (py + scroll.max(0)) / pitch + 1;
                    *out = lv_num(f64::from(
                        if line_num >= 1 && line_num <= total_lines {
                            line_num
                        } else {
                            -1
                        },
                    ));
                    return true;
                }
                if index < 0 {
                    *out = lv_num(-1.0);
                    return true;
                }
                if ln == LN_POINTTOCHAR {
                    *out = lv_num(f64::from(index + 1));
                    return true;
                }
                let text = cstr_bytes(d85_member_text(
                    d,
                    dg_member(d, (*d).sprites[channel as usize].value.member),
                ));
                let at = d85_char_byte(text, index);
                if at >= text.len() || is_c_space(text[at]) {
                    *out = lv_num(-1.0);
                    return true;
                }
                let mut words = 0i32;
                let mut in_word = false;
                for &b in &text[..=at] {
                    let space = is_c_space(b);
                    if !space && !in_word {
                        words += 1;
                    }
                    in_word = !space;
                }
                *out = lv_num(f64::from(words));
                return true;
            }
            if ln == LN_MAPSTAGETOMEMBER
                && argc == 2
                && matches!(lv_type(args[0]), LV_SPRITE | LV_NUMBER)
                && lv_type(args[1]) == LV_LIST
                && lv_count(r, args[1]) >= 2
            {
                let ch_signed = if lv_type(args[0]) == LV_SPRITE {
                    lv_id(args[0])
                } else {
                    lv_integer(r, args[0])
                };
                let channel = if ch_signed > 0 { ch_signed as u32 } else { 0 };
                if channel == 0 || channel >= dg_p_sprite_limit(&(*d).profile) {
                    *out = 0;
                    return true;
                }
                let s = &(*d).sprites[channel as usize];
                let m = dg_member(d, s.value.member);
                let im = if !m.is_null() {
                    dg_member_image(d, (*m).id)
                } else {
                    core::ptr::null()
                };
                let mw = if !im.is_null() {
                    (*im).width
                } else if !m.is_null() {
                    u32::from((*m).width)
                } else {
                    0
                };
                let mh = if !im.is_null() {
                    (*im).height
                } else if !m.is_null() {
                    u32::from((*m).height)
                } else {
                    0
                };
                if s.value.type_ == 0 || mw == 0 || mh == 0 {
                    *out = 0;
                    return true;
                }
                let mut q = [0.0f32; 8];
                let (mut u, mut v) = (0.0f32, 0.0f32);
                dg_sprite_quad(d, s, q.as_mut_ptr());
                let sx = lv_number(r, lv_at(r, args[1], 1)) as f32 + 0.5;
                let sy = lv_number(r, lv_at(r, args[1], 2)) as f32 + 0.5;
                if !dg_quad_uv(q.as_ptr(), sx, sy, &mut u, &mut v) {
                    *out = 0;
                    return true;
                }
                if s.custom_quad {
                    if s.flip_h {
                        u = 1.0 - u;
                    }
                    if s.flip_v {
                        v = 1.0 - v;
                    }
                }
                let mx = ((u * mw as f32).floor() as i32).clamp(0, (mw as i32) - 1);
                let my = ((v * mh as f32).floor() as i32).clamp(0, (mh as i32) - 1);
                *out = lv_point(r, f64::from(mx), f64::from(my));
                return true;
            }
            if ln == LN_SETMOUSE && argc == 2 {
                (*d).mouse_x = lv_integer(r, args[0]);
                (*d).mouse_y = lv_integer(r, args[1]);
                (*d).mouse_hit_valid = false;
                return true;
            }
            if ln == LN_LINEPOSTOLOCV
                && argc == 2
                && matches!(lv_type(args[0]), LV_MEMBER | LV_FIELD)
            {
                let target_line = i64::from(lv_integer(r, args[1]));
                if target_line <= 1 {
                    *out = lv_num(0.0);
                    return true;
                }
                let mid = lv_id(args[0]) as u32;
                let m = dg_member(d, mid);
                if !m.is_null() {
                    if let Some(tp) = (*d).platform.text_position {
                        let text = cstr_bytes(d85_member_text(d, m));
                        let mut line = 1i64;
                        let mut byte_pos = 0usize;
                        while byte_pos < text.len() && line < target_line {
                            if text[byte_pos] == b'\r' {
                                line += 1;
                            }
                            byte_pos += 1;
                        }
                        let char_pos = d85_byte_char(text, byte_pos) + 1;
                        let (mut x, mut y) = (0, 0);
                        if tp((*d).context, mid, char_pos, &mut x, &mut y) {
                            *out = lv_num(f64::from(y));
                            return true;
                        }
                    }
                }
                let mut pitch = lv_integer(
                    r,
                    lv_get(r, core::ptr::null_mut(), c"lineHeight".as_ptr(), args[0]),
                );
                if pitch <= 0 {
                    pitch = 14;
                }
                *out = lv_num(f64::from(((target_line - 1) * i64::from(pitch)) as i32));
                return true;
            }
            if ln == LN_LOCVTOLINEPOS
                && argc == 2
                && matches!(lv_type(args[0]), LV_MEMBER | LV_FIELD)
            {
                let y_px = i64::from(lv_integer(r, args[1]));
                if y_px <= 0 {
                    *out = lv_num(1.0);
                    return true;
                }
                let mut pitch = lv_integer(
                    r,
                    lv_get(r, core::ptr::null_mut(), c"lineHeight".as_ptr(), args[0]),
                );
                if pitch <= 0 {
                    pitch = 14;
                }
                *out = lv_num(f64::from((y_px / i64::from(pitch)) as i32 + 1));
                return true;
            }
            if ln == LN_LINEHEIGHT
                && argc == 2
                && matches!(lv_type(args[0]), LV_MEMBER | LV_FIELD)
            {
                *out = lv_get(r, core::ptr::null_mut(), c"lineHeight".as_ptr(), args[0]);
                return true;
            }
            if ln == LN_LOCTOCHARPOS
                && argc == 2
                && matches!(lv_type(args[0]), LV_MEMBER | LV_FIELD)
                && lv_type(args[1]) == LV_LIST
            {
                let index = if let Some(tca) = (*d).platform.text_char_at {
                    tca(
                        (*d).context,
                        lv_id(args[0]) as u32,
                        0,
                        lv_integer(r, lv_at(r, args[1], 1)),
                        lv_integer(r, lv_at(r, args[1], 2)),
                    )
                } else {
                    -1
                };
                *out = lv_num(f64::from(index + 1));
                return true;
            }
            if ln == LN_PRINTFROM && (1..=3).contains(&argc) {
                if let Some(trace) = (*d).platform.trace {
                    trace((*d).context, c"PRINT_FROM".as_ptr());
                }
                return true;
            }
            if ln == LN_MOVE
                && argc == 2
                && matches!(lv_type(args[0]), LV_MEMBER | LV_FIELD)
                && matches!(lv_type(args[1]), LV_MEMBER | LV_FIELD)
            {
                let src_id = lv_id(args[0]) as u32;
                if src_id != lv_id(args[1]) as u32
                    && dg_imaging_call(d, c"duplicate".as_ptr(), 2, args.as_ptr(), out)
                    && !(*r).failed
                    && !super::d6::erase_member(d, src_id)
                {
                    dg_error(d, c"move cast member".as_ptr(), c"cannot erase source".as_ptr());
                }
                return true;
            }
            if ln == LN_CHUNKFORECOLOR && argc == 4 {
                let m = if matches!(lv_type(args[0]), LV_MEMBER | LV_FIELD) {
                    dg_member(d, lv_id(args[0]) as u32)
                } else {
                    core::ptr::null()
                };
                if m.is_null() {
                    *out = lv_num(0.0);
                    return true;
                }
                let text_ptr = d85_member_text(d, m);
                let text = cstr_bytes(text_ptr);
                let mut start = 0usize;
                let mut end = 0usize;
                let source = lv_text(r, text_ptr, false);
                if !lv_chunk_range(
                    r,
                    lv_cstr(r, args[1]),
                    source,
                    args[2],
                    args[3],
                    &mut start,
                    &mut end,
                ) {
                    *out = lv_num(0.0);
                    return true;
                }
                let mut rgb = if !(*m).text_style.is_null() {
                    (*(*m).text_style).color
                } else {
                    0
                };
                let extra = dg_text_extra(d, (*m).id);
                let index = d85_byte_char(text, start);
                if !extra.is_null() {
                    for i in 0..usize::from((*extra).run_count) {
                        let run = &*(*extra).runs.add(i);
                        if run.offset <= index as u32 {
                            rgb = run.rgb;
                        } else {
                            break;
                        }
                    }
                }
                *out = lv_num(f64::from(d85_nearest_index(d, rgb) as i32));
                return true;
            }
        }
        if ln == LN_SLEEP && argc == 1 {
            return true;
        }
        if ln == LN_BADELETEFILE && argc == 1 {
            let path = lv_cstr(r, args[0]);
            let pb = cstr_bytes(path);
            if d10_ends_ci(pb, b".dxr") || d10_ends_ci(pb, b".dir") || d10_ends_ci(pb, b".cxt") {
                *out = lv_num(1.0);
                return true;
            }
            let ok = (*d)
                .platform
                .write_file
                .is_some_and(|wf| wf((*d).context, d10_path_base(path), c"".as_ptr(), 0));
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            return true;
        }
        if ln == LN_BAFILEEXISTS && argc == 1 {
            let path = lv_cstr(r, args[0]);
            let pb = cstr_bytes(path);
            if d10_ends_ci(pb, b".dxr") || d10_ends_ci(pb, b".dir") || d10_ends_ci(pb, b".cxt") {
                *out = lv_num(1.0);
                return true;
            }
            if let Some(fe) = (*d).platform.file_exists {
                *out = lv_num(if fe((*d).context, d10_path_base(path)) {
                    1.0
                } else {
                    0.0
                });
                return true;
            }
            let mut ini_data = vec![0u8; 16384];
            let mut length = 0u32;
            let ok = (*d).platform.read_file.is_some_and(|rf| {
                rf(
                    (*d).context,
                    d10_path_base(path),
                    ini_data.as_mut_ptr() as *mut c_char,
                    ini_data.len() as u32,
                    &mut length,
                )
            }) && length != 0;
            *out = lv_num(if ok { 1.0 } else { 0.0 });
            return true;
        }
        if matches!(
            ln,
            LN_BACREATEFOLDER
                | LN_BAFOLDEREXISTS
                | LN_BAFOLDEREXIST
                | LN_BASETFILEPERMISSIONS
                | LN_BAFLUSHINI
                | LN_BAADMINISTRATOR
                | LN_BAPLACECURSOR
                | LN_BARESTRICTCURSOR
                | LN_BAFREECURSOR
                | LN_BAWINHANDLE
                | LN_BASETDISPLAY
                | LN_BASETDISPLAYEX
                | LN_BASETMULTIDISPLAY
                | LN_BAACTIVEWINDOW
                | LN_BAWRITEREGSTRING
                | LN_BADELETEFOLDER
                | LN_DOSREGISTER
                | LN_DOSSETDISPLAY
                | LN_MT_CHANGERES
        ) {
            *out = lv_num(1.0);
            return true;
        }
        if matches!(
            ln,
            LN_BAFINDWINDOW
                | LN_BAFILEATTRIBUTES
                | LN_BAPRINTFILE
                | LN_BASHELL
                | LN_BAXCOPY
                | LN_BAXDELETE
                | LN_ACTIVEXCONTROLQUERY
        ) {
            *out = lv_num(0.0);
            return true;
        }
        if ln == LN_DOSGETDISPLAY || ln == LN_MT_GETDISPLAYSETTINGS {
            let sw = if (*d).profile.stage_width != 0 {
                f64::from((*d).profile.stage_width)
            } else {
                800.0
            };
            let sh = if (*d).profile.stage_height != 0 {
                f64::from((*d).profile.stage_height)
            } else {
                600.0
            };
            let mode = if ln == LN_DOSGETDISPLAY {
                [lv_num(sw), lv_num(sh), lv_num(32.0), lv_num(60.0)]
            } else {
                [lv_num(sw), lv_num(sh), lv_num(60.0), lv_num(32.0)]
            };
            *out = lv_list(r, 4, mode.as_ptr(), false);
            return true;
        }
        if ln == LN_DOSGETDISPLAYMODE && argc >= 1 {
            if lv_integer(r, args[0]) == 1 {
                let sw = if (*d).profile.stage_width != 0 {
                    f64::from((*d).profile.stage_width)
                } else {
                    800.0
                };
                let sh = if (*d).profile.stage_height != 0 {
                    f64::from((*d).profile.stage_height)
                } else {
                    600.0
                };
                let mode = [lv_num(sw), lv_num(sh), lv_num(32.0), lv_num(60.0)];
                *out = lv_list(r, 4, mode.as_ptr(), false);
            } else {
                *out = lv_list(r, 0, core::ptr::null(), false);
            }
            return true;
        }
        if ln == LN_BACPUINFO && argc == 1 {
            let item = cstr_bytes(lv_cstr(r, args[0]));
            *out = if item.eq_ignore_ascii_case(b"speed") {
                lv_num(1000.0)
            } else {
                lv_text(r, c"Pentium".as_ptr(), false)
            };
            return true;
        }
        if matches!(ln, LN_BAFOLDERLIST | LN_BAFILELIST) {
            *out = lv_list(r, 0, core::ptr::null(), false);
            return true;
        }
        if ln == LN_BAGETVOLUME {
            *out = lv_num(100.0);
            return true;
        }
        if ln == LN_BAVERSION {
            *out = lv_text(r, c"winxp".as_ptr(), false);
            return true;
        }
        if ln == LN_BAWINDOWINFO {
            *out = lv_text(r, c"normal".as_ptr(), false);
            return true;
        }
        if ln == LN_BADISKINFO {
            *out = lv_text(r, c"fixed".as_ptr(), false);
            return true;
        }
        if ln == LN_BASYSFOLDER {
            *out = lv_text(r, c"C:\\".as_ptr(), false);
            return true;
        }
        if ln == LN_BAPROMPT {
            *out = lv_text(r, c"".as_ptr(), false);
            return true;
        }
        if ln == LN_BAMSGBOX {
            *out = lv_text(r, c"Yes".as_ptr(), false);
            return true;
        }
        if ln == LN_BAREADREGSTRING && argc >= 3 {
            *out = args[2];
            return true;
        }
        if ln == LN_BAMULTIDISPLAYINFO && argc == 2 {
            let item = cstr_bytes(lv_cstr(r, args[1]));
            let answer = if item.eq_ignore_ascii_case(b"width") {
                c"800".as_ptr()
            } else if item.eq_ignore_ascii_case(b"height") {
                c"600".as_ptr()
            } else if item.eq_ignore_ascii_case(b"depth") {
                c"32".as_ptr()
            } else if item.eq_ignore_ascii_case(b"refresh") {
                c"60".as_ptr()
            } else {
                c"".as_ptr()
            };
            *out = lv_text(r, answer, false);
            return true;
        }
        if ln == LN_BAOPENFILE && argc >= 1 {
            if let Some(trace) = (*d).platform.trace {
                let mut text = [0 as c_char; 128];
                write_c_parts(
                    &mut text,
                    &[b"OPEN_FILE_PENDING ", cstr_bytes(lv_cstr(r, args[0]))],
                );
                trace((*d).context, text.as_ptr());
            }
            *out = lv_num(0.0);
            return true;
        }
        if cstr_bytes(name).starts_with(b"fx_") && argc >= 1 {
            if ln == LN_FX_VOLUMESTOLIST {
                *out = lv_list(r, 0, core::ptr::null(), false);
                return true;
            }
            if matches!(ln, LN_FX_VOLUMEISCDROM | LN_FX_VOLUMEISREMOVABLE) {
                *out = lv_num(0.0);
                return true;
            }
            if ln == LN_FX_VOLUMEGETFREEBYTES {
                *out = lv_num(f64::from(4 * 1024 * 1024));
                return true;
            }
            if ln == LN_FX_FILEEXISTS && argc >= 2 {
                let path = lv_cstr(r, args[1]);
                let base = cstr_bytes(d10_path_base(path));
                if let (Some(dot), Some(find_movie)) =
                    (base.iter().rposition(|&b| b == b'.'), (*d).platform.find_movie)
                {
                    let ext = &base[dot..];
                    if (ext.eq_ignore_ascii_case(b".dir")
                        || ext.eq_ignore_ascii_case(b".dxr")
                        || ext.eq_ignore_ascii_case(b".dcr")
                        || ext.eq_ignore_ascii_case(b".cst")
                        || ext.eq_ignore_ascii_case(b".cxt"))
                        && dot > 0
                        && dot < 64
                    {
                        let mut stem = [0 as c_char; 64];
                        write_c_buf(&mut stem, &base[..dot]);
                        if !find_movie((*d).context, stem.as_ptr(), 0).is_null() {
                            *out = lv_num(1.0);
                            return true;
                        }
                    }
                }
                if let Some(fe) = (*d).platform.file_exists {
                    *out = lv_num(if fe((*d).context, path) { 1.0 } else { 0.0 });
                    return true;
                }
            }
            if matches!(
                ln,
                LN_FX_FILEEXISTS
                    | LN_FX_FOLDEREXISTS
                    | LN_FX_FOLDERCREATE
                    | LN_FX_FILESETWRITESTATE
                    | LN_FX_FILEGETWRITESTATE
            ) {
                *out = lv_num(1.0);
                return true;
            }
            if ln == LN_FX_FILEDELETE {
                let ok = argc >= 2
                    && (*d).platform.write_file.is_some_and(|wf| {
                        wf(
                            (*d).context,
                            d10_path_base(lv_cstr(r, args[1])),
                            c"".as_ptr(),
                            0,
                        )
                    });
                *out = lv_num(if ok { 1.0 } else { 0.0 });
                return true;
            }
            if ln == LN_FX_FOLDERGETSPECIALPATH {
                *out = lv_text(r, c"C:\\".as_ptr(), false);
                return true;
            }
            if matches!(
                ln,
                LN_FX_FILESAVEASDIALOG | LN_FX_FILEOPENDIALOG | LN_FX_ERRORSTRING
            ) {
                *out = lv_text(r, c"".as_ptr(), false);
                return true;
            }
            if ln == LN_FX_ERRORNUMBER {
                *out = lv_num(0.0);
                return true;
            }
        }
        if matches!(ln, LN_REWIND | LN_PLAY) && argc == 1 && lv_type(args[0]) == LV_SPRITE {
            let n = lv_id(args[0]) as u32;
            if ln == LN_REWIND && n < DG_SPRITES {
                let s = &mut (*d).sprites[n as usize] as *mut dg_sprite_t;
                (*s).film_frame = 0;
                dg_flash_seek_sprite(d, s, dg_member(d, (*s).value.member));
                dg_sprite_changed(d, n);
            }
            if n < DG_SPRITES && ln == LN_PLAY {
                (*d).sprites[n as usize].film_paused = false;
                dg_flash_play(d, n, true);
            }
            return true;
        }
        if matches!(ln, LN_GOTOANDSTOP | LN_GOTOANDPLAY)
            && argc == 2
            && lv_type(args[0]) == LV_SPRITE
        {
            let n = lv_id(args[0]) as u32;
            if n < DG_SPRITES {
                (*d).sprites[n as usize].film_paused = ln == LN_GOTOANDSTOP;
            }
            return d10_call(d, c"sprite_go".as_ptr(), 2, a, out);
        }
        if ln == LN_JS_INT2HEX && argc == 1 {
            let value = i64::from(lv_integer(r, args[0]));
            let s = if value < 0 {
                format!("-{:x}", -value)
            } else {
                format!("{value:x}")
            };
            let mut text = [0 as c_char; 24];
            write_c_buf(&mut text, s.as_bytes());
            *out = lv_text(r, text.as_ptr(), false);
            return true;
        }
        if ln == LN_JS_CLEARGARBAGE && argc == 0 {
            return true;
        }
        if ln == LN_UNDECOMPILED_BYTECODE && argc == 1 {
            dg_script_error(d, c"undecompiled bytecode".as_ptr(), lv_cstr(r, args[0]));
            return true;
        }
        if argc >= 1 && lv_type(args[0]) == LV_WINDOW {
            let mut ignored: lv_t = 0;
            if d10_get(d, name, args[0], &mut ignored) {
                *out = ignored;
                return true;
            }
        }
        false
    }
}
