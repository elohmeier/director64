//! Executable spec-vs-runtime contract test.
//!
//! Parses `runtime/spec/api.toml` directly and invokes every allowed `the.get`,
//! `the.set`, `receiver.*.get`, and `receiver.*.set` property against real
//! `dg_runtime_t` instances across all catalogued Director profiles.
//!
//! Any entry that `api.toml` claims is supported on a profile MUST NOT trigger
//! an unimplemented-property runtime failure on that profile.

use core::ffi::{CStr, c_char, c_void};
use std::ffi::CString;

use crate::c_abi::{
    LV_CASTLIB, LV_COLOR, LV_IMAGE, LV_MEMBER, LV_SCRIPT, LV_SOUND, LV_SPRITE, LV_TIMEOUT,
    LV_WINDOW, LV_XTRA, dg_cast_t, dg_delta_t, dg_enter, dg_frame_t, dg_images_dispose,
    dg_imaging_new, dg_init_profile, dg_member_t, dg_movie_t, dg_platform_t, dg_profile_t,
    dg_runtime_t, dg_vector_shape_t, lv_get, lv_list, lv_movie_t, lv_num, lv_point, lv_rect,
    lv_runtime_t, lv_set, lv_symbol, lv_t, lv_text,
};
use crate::c_helpers::lv_make;

const API_TOML: &str = include_str!("../spec/api.toml");

struct ProfileSpec {
    label: &'static str,
    version: u16,
    extended: bool,
    full_engine: bool,
    d85: bool,
}

const PROFILES: &[ProfileSpec] = &[
    ProfileSpec { label: "D5", version: 500, extended: false, full_engine: false, d85: false },
    ProfileSpec { label: "D6-plain", version: 600, extended: false, full_engine: false, d85: false },
    ProfileSpec { label: "D6-ext", version: 600, extended: true, full_engine: false, d85: false },
    ProfileSpec { label: "D7", version: 700, extended: true, full_engine: false, d85: false },
    ProfileSpec { label: "D8", version: 800, extended: false, full_engine: false, d85: false },
    ProfileSpec { label: "D8.5", version: 850, extended: true, full_engine: false, d85: true },
    ProfileSpec { label: "D10", version: 1000, extended: true, full_engine: false, d85: false },
    ProfileSpec { label: "D6-full", version: 600, extended: true, full_engine: true, d85: false },
    ProfileSpec { label: "D7-full", version: 700, extended: true, full_engine: true, d85: false },
    ProfileSpec { label: "D8-full", version: 800, extended: true, full_engine: true, d85: false },
];

fn gate_allows(gate: &str, p: &ProfileSpec) -> bool {
    let d5 = p.version == 500;
    let d8 = p.version == 800;
    let d85 = p.version == 850;
    let d10 = p.version >= 850 || p.full_engine;
    let modern = !(p.version == 600 && !p.extended);
    match gate {
        "any" => true,
        "modern" => modern,
        "d7_or_extended" => p.extended || p.version >= 700 || p.full_engine,
        "extended" => p.extended || d10,
        "extended_or_d5" => p.extended || d10 || d5,
        "d8_or_d10" => d8 || d10,
        "d10" => d10,
        "d10_or_d5" => d10 || d5,
        "d85_only" => d85,
        other => panic!("unknown gate in api.toml: {other}"),
    }
}

struct ParsedSpec {
    the_get: Vec<(String, String)>,
    the_set: Vec<(String, String)>,
    recv_get: Vec<(String, String, String)>,
    recv_set: Vec<(String, String, String)>,
}

fn parse_api_toml(src: &str) -> ParsedSpec {
    let mut out = ParsedSpec {
        the_get: Vec::new(),
        the_set: Vec::new(),
        recv_get: Vec::new(),
        recv_set: Vec::new(),
    };
    let mut section = String::new();
    for raw_line in src.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((lhs, rhs)) = line.split_once('=') else {
            continue;
        };
        let key = lhs.trim().trim_matches('"').to_ascii_lowercase();
        let val = rhs.trim();
        if !val.starts_with('"') || !val.ends_with('"') || val.len() < 2 {
            continue;
        }
        let gate = val[1..val.len() - 1].to_string();
        if section == "the.get" {
            out.the_get.push((key, gate));
        } else if section == "the.set" {
            out.the_set.push((key, gate));
        } else if let Some(rest) = section.strip_prefix("receiver.") {
            if let Some(kind) = rest.strip_suffix(".get") {
                out.recv_get.push((kind.to_string(), key, gate));
            } else if let Some(kind) = rest.strip_suffix(".set") {
                out.recv_set.push((kind.to_string(), key, gate));
            }
        }
    }
    out
}

unsafe extern "C" fn stub_date(_ctx: *mut c_void) -> *const c_char {
    c"Sunday, December 24, 2000".as_ptr()
}

static TRACE_VOID_PROP: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

unsafe extern "C" fn trace_watch(_ctx: *mut c_void, msg: *const c_char) {
    if !msg.is_null() {
        let s = unsafe { CStr::from_ptr(msg) }.to_string_lossy();
        if s.contains("VOID_PROPERTY_READ") || s.contains("VOID_PROPERTY_WRITE") {
            TRACE_VOID_PROP.store(true, core::sync::atomic::Ordering::Relaxed);
        }
    }
}

unsafe fn sample_value(
    r: *mut lv_runtime_t,
    kind: &str,
    prop: &str,
    member_val: lv_t,
    image_val: lv_t,
    color_val: lv_t,
) -> lv_t {
    unsafe {
        let rect_val = lv_rect(r, 0.0, 0.0, 100.0, 100.0);
        let point_val = lv_point(r, 10.0, 20.0);
        let quad_elems = [
            lv_point(r, 0.0, 0.0),
            lv_point(r, 10.0, 0.0),
            lv_point(r, 10.0, 10.0),
            lv_point(r, 0.0, 10.0),
        ];
        let quad_val = lv_list(r, 4, quad_elems.as_ptr(), false);
        let empty_list = lv_list(r, 0, core::ptr::null(), false);
        let str_val = lv_text(r, c"test".as_ptr(), false);

        match (kind, prop) {
            (_, "rect" | "sourcerect" | "drawrect") => rect_val,
            (_, "loc" | "regpoint") => point_val,
            (_, "quad") => quad_val,
            (_, "color" | "bgcolor" | "backcolor" | "forecolor" | "strokecolor" | "fillcolor") => {
                if prop == "color" || prop == "bgcolor" {
                    color_val
                } else {
                    lv_num(0.0)
                }
            }
            (_, "colortype") => lv_symbol(r, c"rgb".as_ptr()),
            (_, "shapetype") => lv_symbol(r, c"rect".as_ptr()),
            (_, "alignment") => lv_symbol(r, c"left".as_ptr()),
            (_, "fontstyle") => lv_list(r, 0, core::ptr::null(), false),
            (_, "member" | "castnum" | "membernum") => member_val,
            (_, "image" | "picture") => image_val,
            (_, "actorlist" | "timeoutlist" | "windowlist" | "selection") => empty_list,
            (_, "cursor") => lv_num(0.0),
            (_, "itemdelimiter") => lv_text(r, c",".as_ptr(), false),
            (
                _,
                "text" | "name" | "title" | "font" | "rtf" | "filename" | "filepath"
                | "keydownscript" | "keyupscript" | "mousedownscript" | "mouseupscript"
                | "timeoutscript" | "sounddevice" | "scripttext" | "char" | "word" | "line",
            ) => str_val,
            ("member", "palette") => lv_num(-1.0),
            ("member", "paletteref") => lv_symbol(r, c"systemWin".as_ptr()),
            ("member", "boxtype") => lv_symbol(r, c"adjust".as_ptr()),
            ("timeout", "target") => lv_num(0.0),
            ("the", "alerthook") => lv_num(0.0),
            ("the", "searchpaths") => empty_list,
            ("the", "floatprecision") => lv_num(4.0),
            ("the", "volume" | "soundlevel") => lv_num(7.0),
            ("the", "randomseed") => lv_num(1.0),
            ("sprite", "blend") => lv_num(100.0),
            ("sprite", "ink") => lv_num(8.0),
            ("sprite", "scriptinstancelist") => empty_list,
            (
                "sprite",
                "visible" | "puppet" | "trails" | "moveablesprite" | "editable"
                | "pausedatstart",
            ) => lv_num(1.0),
            ("sprite", "movierate" | "frame") => lv_num(1.0),
            ("sound", "volume") => lv_num(255.0),
            _ => lv_num(1.0),
        }
    }
}

fn error_is_unimplemented(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    low.contains("unimplemented")
        || low.contains("unsupported")
        || low.contains("unknown property")
}

#[test]
fn api_spec_profile_gates_match_rust_runtime() {
    let spec = parse_api_toml(API_TOML);
    assert!(spec.the_get.len() > 20, "failed to parse the.get from api.toml");
    assert!(spec.recv_get.len() > 50, "failed to parse receiver.*.get from api.toml");

    let mut mismatches: Vec<String> = Vec::new();

    unsafe {
        let mut cast: dg_cast_t = core::mem::zeroed();
        cast.name = c"Internal".as_ptr();
        cast.file = 1;
        cast.cast = 1;
        let casts = [cast];

        let mut m1: dg_member_t = core::mem::zeroed();
        m1.id = (1 << 21) | (1 << 16) | 1;
        m1.number = 1;
        m1.cast = 1;
        m1.type_ = 1; // bitmap
        m1.width = 16;
        m1.height = 16;
        m1.name = c"bmp1".as_ptr();
        m1.text = c"".as_ptr();
        m1.asset = c"".as_ptr();
        m1.shape = 1;
        m1.pattern = 1;
        m1.filled = 1;
        m1.line_width = 1;

        let mut m2: dg_member_t = core::mem::zeroed();
        m2.id = (1 << 21) | (1 << 16) | 2;
        m2.number = 2;
        m2.cast = 1;
        m2.type_ = 3; // field
        m2.width = 64;
        m2.height = 20;
        m2.name = c"fld2".as_ptr();
        m2.text = c"hello".as_ptr();
        m2.asset = c"".as_ptr();
        m2.editable = true;

        let mut m3: dg_member_t = core::mem::zeroed();
        m3.id = (1 << 21) | (1 << 16) | 3;
        m3.number = 3;
        m3.cast = 1;
        m3.type_ = 1; // flash
        m3.source_xtra = 1;
        m3.width = 32;
        m3.height = 32;
        m3.name = c"swf3".as_ptr();
        m3.text = c"".as_ptr();
        m3.asset = c"".as_ptr();
        m3.flash_rate = 12;

        let vec_shape: dg_vector_shape_t = core::mem::zeroed();
        let mut m4: dg_member_t = core::mem::zeroed();
        m4.id = (1 << 21) | (1 << 16) | 4;
        m4.number = 4;
        m4.cast = 1;
        m4.type_ = 15; // vector shape
        m4.source_xtra = 2;
        m4.width = 32;
        m4.height = 32;
        m4.name = c"vec4".as_ptr();
        m4.text = c"".as_ptr();
        m4.asset = c"".as_ptr();
        m4.vector_shape = &vec_shape;

        let mut m5: dg_member_t = core::mem::zeroed();
        m5.id = (1 << 21) | (1 << 16) | 5;
        m5.number = 5;
        m5.cast = 1;
        m5.type_ = 10; // video
        m5.width = 160;
        m5.height = 120;
        m5.name = c"vid5".as_ptr();
        m5.text = c"".as_ptr();
        m5.asset = c"".as_ptr();

        let mut m6: dg_member_t = core::mem::zeroed();
        m6.id = (1 << 21) | (1 << 16) | 6;
        m6.number = 6;
        m6.cast = 1;
        m6.type_ = 6; // sound
        m6.samples = 22050;
        m6.rate = 22050;
        m6.name = c"snd6".as_ptr();
        m6.text = c"".as_ptr();
        m6.asset = c"".as_ptr();

        let mut m7: dg_member_t = core::mem::zeroed();
        m7.id = (1 << 21) | (1 << 16) | 7;
        m7.number = 7;
        m7.cast = 1;
        m7.type_ = 6; // SWA linked sound
        m7.source_xtra = 6;
        m7.samples = 22050;
        m7.rate = 22050;
        m7.name = c"swa7".as_ptr();
        m7.text = c"".as_ptr();
        m7.asset = c"track.swa".as_ptr();

        let mut m8: dg_member_t = core::mem::zeroed();
        m8.id = (1 << 21) | (1 << 16) | 8;
        m8.number = 8;
        m8.cast = 1;
        m8.type_ = 7; // button
        m8.width = 40;
        m8.height = 20;
        m8.name = c"btn8".as_ptr();
        m8.text = c"OK".as_ptr();
        m8.asset = c"".as_ptr();

        let members = [m1, m2, m3, m4, m5, m6, m7, m8];

        let mut delta1: dg_delta_t = core::mem::zeroed();
        delta1.channel = 15;
        delta1.mask = 0xffff;
        delta1.value.member = m1.id;
        delta1.value.type_ = 1;
        delta1.value.x = 10;
        delta1.value.y = 20;
        delta1.value.width = 16;
        delta1.value.height = 16;
        delta1.value.ink = 8;
        delta1.value.blend = 100;

        let mut delta2: dg_delta_t = core::mem::zeroed();
        delta2.channel = 16;
        delta2.mask = 0xffff;
        delta2.value.member = m3.id; // Flash sprite
        delta2.value.type_ = 1;
        delta2.value.x = 10;
        delta2.value.y = 20;
        delta2.value.width = 32;
        delta2.value.height = 32;
        delta2.value.ink = 8;
        delta2.value.blend = 100;

        let deltas = [delta1, delta2];

        let frames = [dg_frame_t { first: 0, count: 2 }];

        let mut code: lv_movie_t = core::mem::zeroed();
        code.name = c"CONTRACT.DXR".as_ptr();

        let mut movie: dg_movie_t = core::mem::zeroed();
        movie.code = &code;
        movie.id = 1;
        movie.tempo = 15;
        movie.cast_count = 1;
        movie.casts = casts.as_ptr();
        movie.member_count = 8;
        movie.members = members.as_ptr();
        movie.frame_count = 1;
        movie.frames = frames.as_ptr();
        movie.deltas = deltas.as_ptr();

        for p in PROFILES {
            let mut d = Box::<dg_runtime_t>::new(core::mem::zeroed());
            let mut r = Box::<lv_runtime_t>::new(core::mem::zeroed());
            let mut plat: dg_platform_t = core::mem::zeroed();
            plat.long_date = Some(stub_date);
            plat.trace = Some(trace_watch);
            let mut prof: dg_profile_t = core::mem::zeroed();
            prof.version = p.version;
            prof.extended_d6 = p.extended;
            prof.full_engine = p.full_engine;
            prof.d85 = p.d85;
            dg_init_profile(
                &mut *d,
                &mut *r,
                prof,
                plat,
                core::ptr::null_mut(),
                core::ptr::null(),
                0,
                7,
            );
            if !dg_enter(&mut *d, &movie, 1, core::ptr::null(), 0) {
                let err = CStr::from_ptr(r.error.as_ptr()).to_string_lossy();
                panic!("dg_enter failed on {}: {err}", p.label);
            }

            d.timeouts[0].active = true;
            d.timeouts[0].period = 100;
            let bmp_member = lv_make(LV_MEMBER, m1.id as i32);
            let fld_member = lv_make(LV_MEMBER, m2.id as i32);
            let swf_member = lv_make(LV_MEMBER, m3.id as i32);
            let vec_member = lv_make(LV_MEMBER, m4.id as i32);
            let vid_member = lv_make(LV_MEMBER, m5.id as i32);
            let snd_member = lv_make(LV_MEMBER, m6.id as i32);
            let swa_member = lv_make(LV_MEMBER, m7.id as i32);
            let btn_member = lv_make(LV_MEMBER, m8.id as i32);
            let sprite_val = lv_make(LV_SPRITE, 10);
            let flash_sprite_val = lv_make(LV_SPRITE, 11);
            let color_val = lv_make(LV_COLOR, 0x112233);
            let sound_val = lv_make(LV_SOUND, 1);
            // Window 0 is the D6 stage. The first secondary window is 1.
            let window_val = lv_make(LV_WINDOW, 1);
            let timeout_val = lv_make(LV_TIMEOUT, 1);
            r.failed = false;
            let stage_val = if gate_allows("modern", p) {
                let stage = lv_get(&mut *r, core::ptr::null_mut(), c"stage".as_ptr(), 0);
                assert!(!r.failed && stage != 0, "missing stage on {}", p.label);
                Some(stage)
            } else {
                None
            };
            let castlib_val = lv_make(LV_CASTLIB, 1);
            let script_val = lv_make(LV_SCRIPT, m1.id as i32);
            let xtra_val = lv_make(LV_XTRA, 5); // Amplitude (has ampValue/resolution)
            let point_val = lv_point(&mut *r, 10.0, 20.0);
            let rect_val = lv_rect(&mut *r, 0.0, 0.0, 100.0, 100.0);
            let date_pairs = [
                lv_symbol(&mut *r, c"year".as_ptr()),
                lv_num(2026.0),
                lv_symbol(&mut *r, c"month".as_ptr()),
                lv_num(4.0),
                lv_symbol(&mut *r, c"day".as_ptr()),
                lv_num(15.0),
            ];
            let date_val = lv_list(&mut *r, 6, date_pairs.as_ptr(), true);
            let img_entry = dg_imaging_new(&mut *d, 8, 8, 32);
            let image_val = if !img_entry.is_null() {
                lv_make(LV_IMAGE, (*img_entry).id as i32)
            } else {
                lv_make(LV_IMAGE, 1)
            };

            if p.full_engine || p.version >= 850 {
                let focus = c"keyboardfocussprite".as_ptr();
                let f = core::ptr::null_mut();
                for channel in [10, -1] {
                    lv_set(&mut *r, f, focus, 0, lv_num(f64::from(channel)));
                    let value = lv_get(&mut *r, f, focus, 0);
                    assert!(!r.failed && value == lv_num(f64::from(channel)), "focus on {}", p.label);
                }
            }
            if p.version == 600 && p.full_engine {
                let f = core::ptr::null_mut();
                let stage_val = stage_val.unwrap();
                assert_eq!(stage_val, lv_make(LV_WINDOW, 0));
                lv_set(&mut *r, f, c"bgcolor".as_ptr(), stage_val, color_val);
                assert_eq!(lv_get(&mut *r, f, c"bgcolor".as_ptr(), stage_val), color_val);
                assert_eq!(d.stage_color, 0x112233);
                for name in [c"image", c"picture"] {
                    assert_eq!(lv_get(&mut *r, f, name.as_ptr(), stage_val), lv_make(LV_IMAGE, 0));
                }
                assert!(!r.failed);
            }

            // 1. Check the.get
            for (prop, gate) in &spec.the_get {
                if !gate_allows(gate, p) {
                    continue;
                }
                r.failed = false;
                r.error[0] = 0;
                TRACE_VOID_PROP.store(false, core::sync::atomic::Ordering::Relaxed);
                let cname = CString::new(prop.as_str()).unwrap();
                let _ = lv_get(&mut *r, core::ptr::null_mut(), cname.as_ptr(), 0);
                if TRACE_VOID_PROP.load(core::sync::atomic::Ordering::Relaxed) {
                    mismatches.push(format!(
                        "the.get.{prop} (gate={gate}) FAILED on {}: VOID_PROPERTY_READ",
                        p.label
                    ));
                } else if r.failed {
                    let msg = CStr::from_ptr(r.error.as_ptr()).to_string_lossy();
                    if error_is_unimplemented(&msg) {
                        mismatches.push(format!(
                            "the.get.{prop} (gate={gate}) FAILED on {}: {msg}",
                            p.label
                        ));
                    }
                }
            }

            // 2. Check the.set
            for (prop, gate) in &spec.the_set {
                if !gate_allows(gate, p) {
                    continue;
                }
                r.failed = false;
                r.error[0] = 0;
                TRACE_VOID_PROP.store(false, core::sync::atomic::Ordering::Relaxed);
                let cname = CString::new(prop.as_str()).unwrap();
                let v = sample_value(&mut *r, "the", prop, bmp_member, image_val, color_val);
                lv_set(&mut *r, core::ptr::null_mut(), cname.as_ptr(), 0, v);
                if TRACE_VOID_PROP.load(core::sync::atomic::Ordering::Relaxed) {
                    mismatches.push(format!(
                        "the.set.{prop} (gate={gate}) FAILED on {}: VOID_PROPERTY_WRITE",
                        p.label
                    ));
                } else if r.failed {
                    let msg = CStr::from_ptr(r.error.as_ptr()).to_string_lossy();
                    if error_is_unimplemented(&msg) {
                        mismatches.push(format!(
                            "the.set.{prop} (gate={gate}) FAILED on {}: {msg}",
                            p.label
                        ));
                    }
                }
            }

            let receiver_for = |kind: &str, prop: &str, is_set: bool| -> Option<lv_t> {
                match kind {
                    "member" => Some(if prop == "hilite" {
                        btn_member
                    } else if is_set && prop == "filename" {
                        snd_member
                    } else if matches!(
                        prop,
                        "state" | "percentplayed" | "percentstreamed" | "volume" | "filename"
                            | "linked"
                    ) {
                        swa_member
                    } else if is_set && matches!(prop, "width" | "height" | "rect") {
                        fld_member
                    } else if matches!(
                        prop,
                        "text" | "rtf" | "selection" | "lineheight" | "font" | "fontsize"
                            | "fontstyle" | "alignment" | "editable" | "boxtype" | "scrolltop"
                            | "hyperlinks" | "wordwrap" | "forecolor" | "backcolor" | "color"
                            | "bgcolor" | "border" | "margin" | "boxdropshadow" | "dropshadow"
                            | "charspacing" | "fixedlinespace" | "kerning" | "antialias"
                            | "antialiasthreshold" | "bottomspacing" | "pageheight"
                    ) {
                        fld_member
                    } else if matches!(
                        prop,
                        "static" | "playbackmode" | "pausedatstart" | "clickmode"
                            | "eventpassmode" | "obeyscorerotation" | "fixedrate" | "quality"
                            | "scalemode" | "flashrect" | "originpoint" | "framecount"
                    ) {
                        swf_member
                    } else if matches!(
                        prop,
                        "vertexlist" | "strokecolor" | "strokewidth" | "fillcolor" | "fillmode"
                            | "closed" | "curvature"
                    ) {
                        vec_member
                    } else if matches!(prop, "videowidth" | "videoheight" | "duration") {
                        vid_member
                    } else if matches!(prop, "cuepointnames" | "cuepointtimes") {
                        snd_member
                    } else {
                        bmp_member
                    }),
                    "sprite" => Some(if matches!(
                        prop,
                        "playbackmode" | "fixedrate" | "scalemode" | "originh" | "originv"
                            | "originmode" | "pausedatstart" | "framerate"
                    ) {
                        flash_sprite_val
                    } else {
                        sprite_val
                    }),
                    "image" => Some(image_val),
                    "color" => Some(color_val),
                    "sound" => Some(sound_val),
                    "window" => Some(window_val),
                    "timeout" => Some(timeout_val),
                    "stage" => stage_val,
                    "castlib" => Some(castlib_val),
                    "script" => Some(script_val),
                    "xtra" => Some(xtra_val),
                    "point" => Some(point_val),
                    "rect" => Some(rect_val),
                    "date" => Some(date_val),
                    _ => None,
                }
            };

            // 3. Check receiver.*.get
            for (kind, prop, gate) in &spec.recv_get {
                if !gate_allows(gate, p) {
                    continue;
                }
                let Some(recv) = receiver_for(kind, prop, false) else {
                    continue;
                };
                r.failed = false;
                r.error[0] = 0;
                let cname = CString::new(prop.as_str()).unwrap();
                let _ = lv_get(&mut *r, core::ptr::null_mut(), cname.as_ptr(), recv);
                if r.failed {
                    let msg = CStr::from_ptr(r.error.as_ptr()).to_string_lossy();
                    if error_is_unimplemented(&msg) {
                        mismatches.push(format!(
                            "receiver.{kind}.get.{prop} (gate={gate}) FAILED on {}: {msg}",
                            p.label
                        ));
                    }
                }
            }

            // 4. Check receiver.*.set
            for (kind, prop, gate) in &spec.recv_set {
                if !gate_allows(gate, p) {
                    continue;
                }
                let Some(recv) = receiver_for(kind, prop, true) else {
                    continue;
                };
                r.failed = false;
                r.error[0] = 0;
                let cname = CString::new(prop.as_str()).unwrap();
                let v = sample_value(&mut *r, kind, prop, bmp_member, image_val, color_val);
                lv_set(&mut *r, core::ptr::null_mut(), cname.as_ptr(), recv, v);
                if r.failed {
                    let msg = CStr::from_ptr(r.error.as_ptr()).to_string_lossy();
                    if error_is_unimplemented(&msg) {
                        mismatches.push(format!(
                            "receiver.{kind}.set.{prop} (gate={gate}) FAILED on {}: {msg}",
                            p.label
                        ));
                    }
                }
            }

            dg_images_dispose(&mut *d);
        }
    }

    assert!(
        mismatches.is_empty(),
        "api.toml vs Rust runtime mismatches ({}):\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

#[test]
fn wave2_runtime_fixes_and_xtras() {
    use crate::c_abi::{
        DG_USER_OPEN, DG_USER_SAVE, dg_label_t, dg_user_request, lv_at, lv_count, lv_cstr,
        lv_integer,
    };
    use crate::c_helpers::lv_numeric;

    unsafe {
        let mut cast: dg_cast_t = core::mem::zeroed();
        cast.name = c"Internal".as_ptr();
        cast.file = 1;
        cast.cast = 1;
        let casts = [cast];

        let mut m1: dg_member_t = core::mem::zeroed();
        m1.id = (1 << 21) | (1 << 16) | 1;
        m1.number = 1;
        m1.cast = 1;
        m1.type_ = 1; // bitmap
        m1.width = 16;
        m1.height = 16;
        m1.name = c"canvas".as_ptr();
        m1.text = c"".as_ptr();
        m1.asset = c"".as_ptr();

        let members = [m1];
        let labels = [
            dg_label_t { name: c"intro".as_ptr(), frame: 1 },
            dg_label_t { name: c"play".as_ptr(), frame: 5 },
        ];
        let mut delta: dg_delta_t = core::mem::zeroed();
        delta.channel = 15; // sprite 10 (score channel 15 - 5 = 10)
        delta.mask = 0xffff;
        delta.value.member = m1.id;
        delta.value.type_ = 1;
        delta.value.x = 10;
        delta.value.y = 20;
        delta.value.width = 16;
        delta.value.height = 16;
        delta.value.ink = 8;
        delta.value.blend = 100;
        let deltas = [delta];
        let frames = [dg_frame_t { first: 0, count: 1 }];
        let mut code: lv_movie_t = core::mem::zeroed();
        code.name = c"WAVE2.DXR".as_ptr();
        let mut movie: dg_movie_t = core::mem::zeroed();
        movie.code = &code;
        movie.id = 1;
        movie.tempo = 15;
        movie.cast_count = 1;
        movie.casts = casts.as_ptr();
        movie.member_count = 1;
        movie.members = members.as_ptr();
        movie.frame_count = 1;
        movie.frames = frames.as_ptr();
        movie.deltas = deltas.as_ptr();
        movie.label_count = 2;
        movie.labels = labels.as_ptr();

        let mut d = Box::<dg_runtime_t>::new(core::mem::zeroed());
        let mut r = Box::<lv_runtime_t>::new(core::mem::zeroed());
        let mut plat: dg_platform_t = core::mem::zeroed();
        plat.long_date = Some(stub_date);
        let mut prof: dg_profile_t = core::mem::zeroed();
        prof.version = 850;
        prof.extended_d6 = true;
        prof.d85 = true;
        prof.stage_width = 800;
        prof.stage_height = 600;
        dg_init_profile(
            &mut *d,
            &mut *r,
            prof,
            plat,
            core::ptr::null_mut(),
            core::ptr::null(),
            0,
            7,
        );
        assert!(dg_enter(&mut *d, &movie, 1, core::ptr::null(), 0));

        let rp: *mut lv_runtime_t = &mut *r;
        let call = (*rp).services.call.unwrap();
        let invoke = |name: &CStr, args: &[lv_t]| -> lv_t {
            (*rp).failed = false;
            (*rp).error[0] = 0;
            let mut out: lv_t = 0;
            let mut y = false;
            assert!(
                call(
                    rp,
                    name.as_ptr(),
                    args.len() as u32,
                    args.as_ptr(),
                    &mut out,
                    &mut y
                ),
                "call {:?} not handled",
                name
            );
            assert!(
                !(*rp).failed,
                "call {:?} failed: {}",
                name,
                CStr::from_ptr((*rp).error.as_ptr()).to_string_lossy()
            );
            out
        };

        // 1. bgAllKeys() KeyPoll Xtra: Mac arrow keys 123/126 -> Windows VK 37/38
        d.keys_down[123 >> 5] |= 1u32 << (123 & 31);
        d.keys_down[126 >> 5] |= 1u32 << (126 & 31);
        let keys = invoke(c"bgallkeys", &[]);
        assert_eq!(lv_count(&mut *r, keys), 2);
        assert_eq!(lv_integer(&mut *r, lv_at(&mut *r, keys, 1)), 37);
        assert_eq!(lv_integer(&mut *r, lv_at(&mut *r, keys, 2)), 38);
        let kp = invoke(c"xtra", &[lv_text(&mut *r, c"KeyPoll".as_ptr(), false)]);
        let kp_name = lv_get(&mut *r, core::ptr::null_mut(), c"name".as_ptr(), kp);
        assert_eq!(CStr::from_ptr(lv_cstr(&mut *r, kp_name)).to_bytes(), b"KeyPoll");

        let fx4_x = invoke(c"xtra", &[lv_text(&mut *r, c"FileXtra4".as_ptr(), false)]);
        let fx4 = invoke(c"new", &[fx4_x]);
        let fx4_name = lv_get(&mut *r, core::ptr::null_mut(), c"name".as_ptr(), fx4);
        assert_eq!(CStr::from_ptr(lv_cstr(&mut *r, fx4_name)).to_bytes(), b"FileXtra4");
        assert_eq!(lv_integer(&mut *r, invoke(c"fx_errornumber", &[fx4])), 0);
        assert_eq!(lv_integer(&mut *r, invoke(c"fx_folderexists", &[fx4, lv_text(&mut *r, c"C:\\".as_ptr(), false)])), 1);

        // 2. the marker
        d.frame = 3;
        let mk = lv_get(&mut *r, core::ptr::null_mut(), c"marker".as_ptr(), 0);
        assert_eq!(lv_integer(&mut *r, mk), 1);
        d.frame = 5;
        let mk2 = lv_get(&mut *r, core::ptr::null_mut(), c"marker".as_ptr(), 0);
        assert_eq!(lv_integer(&mut *r, mk2), 5);

        // 3. DirectOS / BuddyAPI / Display / ActiveX calls
        assert_eq!(lv_integer(&mut *r, invoke(c"dosregister", &[lv_text(&mut *r, c"KEY".as_ptr(), false)])), 1);
        let dm = invoke(c"dosgetdisplay", &[]);
        assert_eq!(lv_count(&mut *r, dm), 4);
        assert_eq!(lv_integer(&mut *r, lv_at(&mut *r, dm, 1)), 800);
        assert_eq!(lv_integer(&mut *r, lv_at(&mut *r, dm, 3)), 32);
        let m1_list = invoke(c"dosgetdisplaymode", &[lv_num(1.0)]);
        assert_eq!(lv_count(&mut *r, m1_list), 4);
        let m2_list = invoke(c"dosgetdisplaymode", &[lv_num(2.0)]);
        assert_eq!(lv_count(&mut *r, m2_list), 0);
        assert_eq!(lv_integer(&mut *r, invoke(c"dossetdisplay", &[lv_num(800.0), lv_num(600.0), lv_num(32.0), lv_num(60.0), lv_text(&mut *r, c"Test".as_ptr(), false)])), 1);
        assert_eq!(lv_integer(&mut *r, invoke(c"basetmultidisplay", &[lv_text(&mut *r, c"primary".as_ptr(), false), lv_num(800.0)])), 1);
        assert_eq!(lv_integer(&mut *r, invoke(c"mt_changeres", &[lv_num(800.0), lv_num(600.0), lv_num(60.0), lv_num(32.0), lv_num(1.0)])), 1);
        assert_eq!(lv_count(&mut *r, invoke(c"mt_getdisplaysettings", &[])), 4);
        assert_eq!(lv_integer(&mut *r, invoke(c"bawriteregstring", &[lv_text(&mut *r, c"k".as_ptr(), false)])), 1);
        assert_eq!(lv_integer(&mut *r, invoke(c"activexcontrolquery", &[lv_text(&mut *r, c"{guid}".as_ptr(), false)])), 0);

        // 4. Mui, SharpExport, DirectImage, PaintX, FileIO finder info, zoomBox
        let mui_x = invoke(c"xtra", &[lv_text(&mut *r, c"Mui".as_ptr(), false)]);
        let mui = invoke(c"new", &[mui_x]);
        let alert_props = lv_list(&mut *r, 0, core::ptr::null(), true);
        let _ = invoke(c"alert", &[mui, alert_props]);

        let sx_x = invoke(c"xtra", &[lv_text(&mut *r, c"SharpExport".as_ptr(), false)]);
        let sx = invoke(c"new", &[sx_x]);
        let bmp = lv_make(LV_MEMBER, m1.id as i32);
        let im = dg_imaging_new(&mut *d, 4, 4, 32);
        (*im).member = m1.id;
        crate::c_abi::dg_imaging_changed(&mut *d, im);
        assert_eq!(lv_integer(&mut *r, invoke(c"exportjpg", &[sx, bmp, lv_text(&mut *r, c"out.jpg".as_ptr(), false), lv_num(100.0)])), 0);

        let di_x = invoke(c"xtra", &[lv_text(&mut *r, c"DirectImage".as_ptr(), false)]);
        let di = invoke(c"new", &[di_x, lv_num(12345.0)]);
        assert_eq!(lv_integer(&mut *r, invoke(c"imageloadfrommember", &[di, bmp])), 0);
        assert_eq!(lv_integer(&mut *r, invoke(c"imagesavetofile", &[di, lv_text(&mut *r, c"out2.jpg".as_ptr(), false), lv_num(100.0)])), 0);
        assert_eq!(lv_integer(&mut *r, invoke(c"forget", &[di])), 0);

        let px_x = invoke(c"xtra", &[lv_text(&mut *r, c"PaintX".as_ptr(), false)]);
        let px = invoke(c"new", &[px_x]);
        let clip = lv_rect(&mut *r, 0.0, 0.0, 4.0, 4.0);
        let _ = invoke(c"setcliprect", &[px, clip]);
        d.mouse_x = 2;
        d.mouse_y = 2;
        let _ = invoke(c"paint", &[px, lv_num(2.0), lv_num(255.0), lv_num(0.0), lv_num(0.0), lv_num(0.0), lv_num(0.0)]);
        assert_eq!(*(*im).image.pixels.add(2 * 4 + 2), 0xffff_0000);
        let _ = invoke(c"zoombox", &[lv_num(10.0), lv_num(30.0)]);

        let fio_x = invoke(c"xtra", &[lv_text(&mut *r, c"FileIO".as_ptr(), false)]);
        let fio = invoke(c"new", &[fio_x]);
        let fi = invoke(c"getfinderinfo", &[fio]);
        assert_eq!(CStr::from_ptr(lv_cstr(&mut *r, fi)).to_bytes(), b"");
        let fn_empty = invoke(c"filename", &[fio]);
        assert_eq!(CStr::from_ptr(lv_cstr(&mut *r, fn_empty)).to_bytes(), b"");
        assert_eq!(lv_numeric(invoke(c"setfinderinfo", &[fio, lv_text(&mut *r, c"TEXT".as_ptr(), false)])), 0.0);

        // 5. baGetFileName("save", ...) requests DG_USER_SAVE with suggested name and title
        let empty = lv_text(&mut *r, c"".as_ptr(), false);
        let _ = invoke(
            c"bagetfilename",
            &[
                lv_text(&mut *r, c"save".as_ptr(), false),
                empty,
                lv_text(&mut *r, c"Bild.jpg".as_ptr(), false),
                lv_text(&mut *r, c"*.*".as_ptr(), false),
                lv_num(0.0),
                lv_text(&mut *r, c"Bild speichern".as_ptr(), false),
            ],
        );
        let req = dg_user_request();
        assert!(!req.is_null());
        assert_eq!((*req).kind, DG_USER_SAVE);
        assert_eq!(CStr::from_ptr((*req).name.as_ptr()).to_bytes(), b"Bild.jpg");
        assert_eq!(CStr::from_ptr((*req).title.as_ptr()).to_bytes(), b"Bild speichern");
        let _ = DG_USER_OPEN;

        dg_images_dispose(&mut *d);
    }
}

#[test]
fn fileio_call_beats_same_named_parent_script_handler() {
    use crate::c_abi::{
        LV_CONTINUE, LV_FILE, LV_RETURN, lv_flow_t, lv_frame_t, lv_handler_t, lv_instance,
        lv_invoke_expr, lv_run, lv_start_method,
    };

    static mut PARENT_RECURSED: bool = false;
    static mut FILE_VAL: lv_t = 0;

    unsafe extern "C" fn parent_readfile(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
        unsafe {
            if (*f).pc == 0 {
                // First entry from caller: invoke `readfile(myFile)` where arg0 is LV_FILE.
                (*f).pc = 1;
                if *(*f).locals.add(1) == FILE_VAL {
                    // Bug: we recursed into parent_readfile instead of dispatching to FileIO!
                    PARENT_RECURSED = true;
                    return LV_RETURN;
                }
                let args = [FILE_VAL];
                let flow = lv_invoke_expr(r, f, c"readfile".as_ptr(), 1, args.as_ptr());
                assert_eq!(flow, LV_CONTINUE);
                return LV_RETURN;
            }
            LV_RETURN
        }
    }

    unsafe {
        let mut cast: dg_cast_t = core::mem::zeroed();
        cast.name = c"Internal".as_ptr();
        cast.file = 1;
        cast.cast = 1;
        let casts = [cast];

        let mut h: lv_handler_t = core::mem::zeroed();
        h.name = c"readfile".as_ptr();
        h.member = 1;
        h.cast = c"Internal".as_ptr();
        h.kind = c"ParentScript".as_ptr();
        h.arguments = 2;
        h.locals = 2;
        h.step = Some(parent_readfile);
        let handlers = [h];

        let mut code: lv_movie_t = core::mem::zeroed();
        code.name = c"FILEIO_SHADOW.DXR".as_ptr();
        code.count = 1;
        code.handlers = handlers.as_ptr();

        let mut m1: dg_member_t = core::mem::zeroed();
        m1.id = (1 << 21) | (1 << 16) | 1;
        m1.number = 1;
        m1.cast = 1;
        m1.type_ = 11; // script
        m1.name = c"FileHelper".as_ptr();
        m1.text = c"".as_ptr();
        m1.asset = c"".as_ptr();
        let members = [m1];
        let frames = [dg_frame_t { first: 0, count: 0 }];

        let mut movie: dg_movie_t = core::mem::zeroed();
        movie.code = &code;
        movie.id = 1;
        movie.tempo = 15;
        movie.cast_count = 1;
        movie.casts = casts.as_ptr();
        movie.member_count = 1;
        movie.members = members.as_ptr();
        movie.frame_count = 1;
        movie.frames = frames.as_ptr();

        let mut d = Box::<dg_runtime_t>::new(core::mem::zeroed());
        let mut r = Box::<lv_runtime_t>::new(core::mem::zeroed());
        let plat: dg_platform_t = core::mem::zeroed();
        let mut prof: dg_profile_t = core::mem::zeroed();
        prof.version = 850;
        prof.extended_d6 = true;
        prof.d85 = true;
        dg_init_profile(
            &mut *d,
            &mut *r,
            prof,
            plat,
            core::ptr::null_mut(),
            core::ptr::null(),
            0,
            7,
        );
        assert!(dg_enter(&mut *d, &movie, 1, core::ptr::null(), 0));

        // Allocate a FileIO handle (LV_FILE) and invoke parent_readfile on an instance.
        d.files[0].used = true;
        FILE_VAL = lv_make(LV_FILE, 0);
        PARENT_RECURSED = false;

        let script_val = lv_make(LV_SCRIPT, m1.id as i32);
        let inst = lv_instance(&mut *r, script_val);
        let arg = lv_text(&mut *r, c"save.txt".as_ptr(), false);
        assert!(lv_start_method(&mut *r, inst, c"readfile".as_ptr(), 1, &arg));
        while r.depth > 0 && !r.failed {
            lv_run(&mut *r, 100);
        }
        assert!(!r.failed, "unexpected failure: {}", CStr::from_ptr(r.error.as_ptr()).to_string_lossy());
        assert!(!PARENT_RECURSED, "readFile(LV_FILE) must dispatch to FileIO, not recurse into ParentScript::readfile");
        dg_images_dispose(&mut *d);
    }
}

#[test]
fn d85_shared_cast_puppet_sound_survives_movie_switch() {
    use core::sync::atomic::{AtomicU32, Ordering};
    static STOPS_CH0: AtomicU32 = AtomicU32::new(0);
    static STOPS_CH1: AtomicU32 = AtomicU32::new(0);
    static BUSY_MASK: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C" fn on_sound(_ctx: *mut c_void, ch: u32, m: *const dg_member_t) {
        if m.is_null() {
            if ch == 0 {
                STOPS_CH0.fetch_add(1, Ordering::SeqCst);
            } else if ch == 1 {
                STOPS_CH1.fetch_add(1, Ordering::SeqCst);
            }
            BUSY_MASK.fetch_and(!(1 << ch), Ordering::SeqCst);
        } else {
            BUSY_MASK.fetch_or(1 << ch, Ordering::SeqCst);
        }
    }
    unsafe extern "C" fn on_busy(_ctx: *mut c_void, ch: u32) -> bool {
        (BUSY_MASK.load(Ordering::SeqCst) & (1 << ch)) != 0
    }

    unsafe {
        STOPS_CH0.store(0, Ordering::SeqCst);
        STOPS_CH1.store(0, Ordering::SeqCst);
        BUSY_MASK.store(0, Ordering::SeqCst);

        // Shared external sound cast (file id 2) + movie A (id 1) + movie B (id 3).
        let mut ext_cast: dg_cast_t = core::mem::zeroed();
        ext_cast.name = c"GlobSound".as_ptr();
        ext_cast.file = 2;
        ext_cast.cast = 1;
        let mut int_cast_a: dg_cast_t = core::mem::zeroed();
        int_cast_a.name = c"Internal".as_ptr();
        int_cast_a.file = 1;
        int_cast_a.cast = 1;
        let mut int_cast_b: dg_cast_t = core::mem::zeroed();
        int_cast_b.name = c"Internal".as_ptr();
        int_cast_b.file = 3;
        int_cast_b.cast = 1;
        let casts_a = [int_cast_a, ext_cast];
        let casts_b = [int_cast_b, ext_cast];

        let mut ext_sound: dg_member_t = core::mem::zeroed();
        ext_sound.id = (2 << 21) | (1 << 16) | 1;
        ext_sound.number = 1;
        ext_sound.cast = 1;
        ext_sound.type_ = 6;
        ext_sound.name = c"titel_abspann".as_ptr();
        ext_sound.asset = c"theme.ogg".as_ptr();
        ext_sound.rate = 22050;
        ext_sound.samples = 441000;
        let ext_members = [ext_sound];

        let mut int_sound: dg_member_t = core::mem::zeroed();
        int_sound.id = (1 << 21) | (1 << 16) | 1;
        int_sound.number = 1;
        int_sound.cast = 1;
        int_sound.type_ = 6;
        int_sound.name = c"local_sfx".as_ptr();
        int_sound.asset = c"local.ogg".as_ptr();
        int_sound.rate = 22050;
        int_sound.samples = 22050;
        let a_members = [int_sound];

        let frames = [dg_frame_t { first: 0, count: 0 }];
        let mut code_a: lv_movie_t = core::mem::zeroed();
        code_a.name = c"VORSPANN.DXR".as_ptr();
        let mut code_b: lv_movie_t = core::mem::zeroed();
        code_b.name = c"LOGIN.DXR".as_ptr();
        let mut code_ext: lv_movie_t = core::mem::zeroed();
        code_ext.name = c"GLOBSOUN.CXT".as_ptr();

        let mut shared_cast_movie: dg_movie_t = core::mem::zeroed();
        shared_cast_movie.code = &code_ext;
        shared_cast_movie.id = 2;
        shared_cast_movie.member_count = 1;
        shared_cast_movie.members = ext_members.as_ptr();

        let mut movie_a: dg_movie_t = core::mem::zeroed();
        movie_a.code = &code_a;
        movie_a.id = 1;
        movie_a.tempo = 15;
        movie_a.cast_count = 2;
        movie_a.casts = casts_a.as_ptr();
        movie_a.member_count = 1;
        movie_a.members = a_members.as_ptr();
        movie_a.frame_count = 1;
        movie_a.frames = frames.as_ptr();

        let mut movie_b: dg_movie_t = core::mem::zeroed();
        movie_b.code = &code_b;
        movie_b.id = 3;
        movie_b.tempo = 10;
        movie_b.cast_count = 2;
        movie_b.casts = casts_b.as_ptr();
        movie_b.frame_count = 1;
        movie_b.frames = frames.as_ptr();

        let shared_list = [&shared_cast_movie as *const dg_movie_t];

        let mut d = Box::<dg_runtime_t>::new(core::mem::zeroed());
        let mut r = Box::<lv_runtime_t>::new(core::mem::zeroed());
        let mut plat: dg_platform_t = core::mem::zeroed();
        plat.sound = Some(on_sound);
        plat.sound_busy = Some(on_busy);
        let mut prof: dg_profile_t = core::mem::zeroed();
        prof.version = 850;
        prof.extended_d6 = true;
        prof.d85 = true;
        dg_init_profile(&mut *d, &mut *r, prof, plat, core::ptr::null_mut(), core::ptr::null(), 0, 7);
        assert!(dg_enter(&mut *d, &movie_a, 1, shared_list.as_ptr(), 1));

        // Puppet ch 1 with shared external cast sound, ch 2 with internal movie_a sound.
        let mut out: lv_t = 0;
        let mut yld = false;
        let call = r.services.call.unwrap();
        let args0 = [lv_num(1.0), lv_text(&mut *r, c"titel_abspann".as_ptr(), false)];
        assert!(call(&mut *r, c"puppetsound".as_ptr(), 2, args0.as_ptr(), &mut out, &mut yld));
        let args1 = [lv_num(2.0), lv_text(&mut *r, c"local_sfx".as_ptr(), false)];
        assert!(call(&mut *r, c"puppetsound".as_ptr(), 2, args1.as_ptr(), &mut out, &mut yld));
        assert_eq!(d.sounds[0], ext_sound.id);
        assert_eq!(d.sounds[1], int_sound.id);

        // Switch to movie_b (which also links GLOBSOUN.CXT):
        // ch 1 (shared cast) MUST keep playing; ch 2 (movie_a internal cast) MUST stop!
        assert!(dg_enter(&mut *d, &movie_b, 1, shared_list.as_ptr(), 1));
        assert_eq!(STOPS_CH0.load(Ordering::SeqCst), 0, "shared external puppetSound must survive go to movie");
        assert_eq!(STOPS_CH1.load(Ordering::SeqCst), 1, "outgoing internal-cast sound must stop on go to movie");
        assert_eq!(d.sounds[0], ext_sound.id);
        assert!(d.sound_puppet[0]);
        assert_eq!(d.sounds[1], 0);
        assert!(!d.sound_puppet[1]);

        dg_images_dispose(&mut *d);
    }
}
