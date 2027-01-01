//! Native headless Mesa OpenGL ES 3.0 vs CPU parity runner for any built game.
//!
//! Port of `tools/director/gles_parity.c`. Loads a built web site directory
//! (`game.d64p` + `assets/{images,streams,data}`) directly with the real
//! Android GLES3 compositor (`director64_android::gl_renderer`) running on
//! headless Mesa EGL and compares rendered frames pixel-for-pixel against a
//! pure-CPU reference compositor driven by the exact same live engine state.

#[cfg(not(all(not(target_os = "android"), feature = "gl-headless")))]
fn main() {
    eprintln!("gles_parity requires --features gl-headless on host");
    std::process::exit(2);
}

#[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
fn main() -> std::process::ExitCode {
    runner::run()
}

#[cfg(all(not(target_os = "android"), feature = "gl-headless"))]
mod runner {
    use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
    use core::mem::{offset_of, size_of, zeroed};
    use core::ptr;
    use core::slice;
    use std::ffi::OsStr;
    use std::fs;
    use std::io::{self, BufRead, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use director64_android::gl_renderer::{
        d64_gl_create, d64_gl_destroy, d64_gl_gpu, d64_gl_prepare_headless, d64_gl_present_readback,
    };
    use director64_android::json::{JSON_ARRAY, JSON_OBJECT, JSON_STRING, JsonDoc};
    use director64_runtime::c_abi::{
        dg_runtime_t, dg_text_format_t, wc_gpu_cursor_t, wc_gpu_rendered, wc_init_stage,
        wc_release, wc_render, wc_t, wc_text_style_t, web_host_t,
    };
    use director64_runtime::c_helpers::dg_p_modern;
    use director64_runtime::packed_asset::d64_unpack_asset;
    use director64_runtime::profile::active_profile;
    use director64_runtime::web_runtime::{
        d64_boot_rpc, d64_frame, d64_load_package, d64_movie, d64_package_error, d64_pixels,
        d64_probe_render, d64_render, d64_rpc, d64_set_gpu, d64_shutdown, d64_stage_height,
        d64_stage_width, d64_ticks, web_runtime_host, d64_user_cancel, d64_user_request_id,
    };

    struct HostPackEntry {
        name: Vec<u8>,
        offset: u32,
        length: u32,
        extra: u32,
    }

    #[derive(Default)]
    struct HostPack {
        entries: Vec<HostPackEntry>,
        blob: Vec<u8>,
    }

    impl HostPack {
        fn open(site_dir: &Path, kind: &str, load_blob: bool) -> Option<Self> {
            let json_path = site_dir.join("assets").join(format!("{kind}.json"));
            let raw = fs::read(json_path).ok()?;
            let doc = JsonDoc::parse(&raw)?;
            if doc.count() == 0 || doc.token(0)?.r#type != JSON_OBJECT {
                return None;
            }
            let obj = match doc.get(0, "entries") {
                Some(tok) if doc.token(tok).is_some_and(|t| t.r#type == JSON_OBJECT) => tok,
                _ => 0,
            };
            let end = doc.next(obj);
            let pairs = (doc.token(obj)?.size / 2) as usize;
            let mut entries = Vec::with_capacity(pairs);
            let mut i = obj + 1;
            while i < end {
                let val = i + 1;
                let key_tok = doc.token(i)?;
                let val_tok = doc.token(val)?;
                if key_tok.r#type != JSON_STRING
                    || val >= end
                    || val_tok.r#type != JSON_ARRAY
                    || !(2..=3).contains(&val_tok.size)
                {
                    return None;
                }
                let mut name = Vec::new();
                if !doc.string_bytes(i, &mut name) {
                    return None;
                }
                if kind == "streams" {
                    name.make_ascii_lowercase();
                    if val_tok.size != 3 {
                        return None;
                    }
                }
                let offset = doc.uint32(doc.item(val, 0)?)?;
                let length = doc.uint32(doc.item(val, 1)?)?;
                let extra = if val_tok.size == 2 {
                    0
                } else {
                    doc.uint32(doc.item(val, 2)?)?
                };
                entries.push(HostPackEntry {
                    name,
                    offset,
                    length,
                    extra,
                });
                i = doc.next(val);
            }
            entries.sort_by(|a, b| a.name.cmp(&b.name));
            let blob = if load_blob {
                let bin_path = site_dir.join("assets").join(format!("{kind}.bin"));
                fs::read(bin_path).ok()?
            } else {
                Vec::new()
            };
            Some(Self { entries, blob })
        }

        fn find(&self, name: &[u8]) -> Option<&HostPackEntry> {
            self.entries
                .binary_search_by(|e| e.name.as_slice().cmp(name))
                .ok()
                .map(|idx| &self.entries[idx])
        }
    }

    struct ParityHost {
        images: HostPack,
        streams: HostPack,
        data: HostPack,
    }

    unsafe extern "C" fn parity_asset_view(
        ctx: *mut c_void,
        name: *const c_char,
        length: *mut u32,
    ) -> *const u8 {
        if ctx.is_null() || name.is_null() {
            return ptr::null();
        }
        unsafe {
            let h = &*(ctx as *const ParityHost);
            let name_bytes = CStr::from_ptr(name).to_bytes();
            let Some(e) = h.images.find(name_bytes) else {
                return ptr::null();
            };
            let start = e.offset as usize;
            let len = e.length as usize;
            let Some(end) = start.checked_add(len) else {
                return ptr::null();
            };
            if h.images.blob.is_empty() || end > h.images.blob.len() {
                return ptr::null();
            }
            let data = &h.images.blob[start..end];
            if data.len() >= 8 && &data[..4] == b"D64Z" {
                return ptr::null();
            }
            if !length.is_null() {
                *length = e.length;
            }
            data.as_ptr()
        }
    }

    unsafe extern "C" fn parity_asset_read(
        ctx: *mut c_void,
        name: *const c_char,
        out: *mut u8,
        cap: u32,
    ) -> u32 {
        if ctx.is_null() || name.is_null() {
            return 0;
        }
        unsafe {
            let h = &*(ctx as *const ParityHost);
            let name_bytes = CStr::from_ptr(name).to_bytes();
            let Some(e) = h.images.find(name_bytes) else {
                return 0;
            };
            let start = e.offset as usize;
            let len = e.length as usize;
            let Some(end) = start.checked_add(len) else {
                return 0;
            };
            if h.images.blob.is_empty() || end > h.images.blob.len() {
                return 0;
            }
            let data = &h.images.blob[start..end];
            if data.len() < 8 || &data[..4] != b"D64Z" {
                if !out.is_null() && cap >= e.length {
                    ptr::copy_nonoverlapping(data.as_ptr(), out, len);
                }
                return e.length;
            }
            let plain_len = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
            if out.is_null() {
                return plain_len;
            }
            d64_unpack_asset(data.as_ptr(), e.length, out, cap)
        }
    }

    unsafe extern "C" fn parity_stream(
        ctx: *mut c_void,
        _channel: c_uint,
        name: *const c_char,
    ) -> u32 {
        if ctx.is_null() || name.is_null() {
            return 0;
        }
        unsafe {
            let h = &*(ctx as *const ParityHost);
            let name_bytes = CStr::from_ptr(name).to_bytes();
            h.streams.find(&name_bytes.to_ascii_lowercase()).map_or(0, |e| e.extra)
        }
    }

    unsafe extern "C" fn parity_text(
        _ctx: *mut c_void,
        utf8: *const c_char,
        width: c_int,
        height: c_int,
        style: *const wc_text_style_t,
        cov: *mut u8,
    ) -> bool {
        if cov.is_null() || width <= 0 || height <= 0 {
            return false;
        }
        unsafe {
            let w = width as usize;
            let h = height as usize;
            ptr::write_bytes(cov, 0, w * h);
            if utf8.is_null() {
                return true;
            }
            let mut adv = if !style.is_null() && (*style).size > 4 {
                ((*style).size * 3 / 5) as i32
            } else {
                8
            };
            let mut lh = if !style.is_null() && (*style).line_height > 4 {
                (*style).line_height
            } else {
                adv + 4
            };
            if adv < 4 {
                adv = 4;
            }
            if lh < 6 {
                lh = 6;
            }
            let mut cx: i32 = 1;
            let mut cy: i32 = 1;
            let bytes = CStr::from_ptr(utf8).to_bytes();
            for &ch in bytes {
                if ch == b'\r' || ch == b'\n' {
                    cx = 1;
                    cy += lh;
                    continue;
                }
                if ch > 32 {
                    let gw = adv - 1;
                    let gh = lh - 2;
                    if cx + gw > width {
                        cx = 1;
                        cy += lh;
                    }
                    if cy >= height {
                        break;
                    }
                    let hval = u32::from(ch).wrapping_mul(2654435761u32);
                    let mut gy = 0;
                    while gy < gh && cy + gy < height {
                        let mut gx = 0;
                        while gx < gw && cx + gx < width {
                            let edge = gx == 0 || gy == 0 || gx + 1 == gw || gy + 1 == gh;
                            let shift = ((gx + gy * 3) as u32) & 31;
                            let bit = ((hval >> shift) & 1) != 0;
                            if edge || bit {
                                *cov.add(((cy + gy) as usize) * w + ((cx + gx) as usize)) =
                                    if edge { 180 } else { 255 };
                            }
                            gx += 1;
                        }
                        gy += 1;
                    }
                }
                cx += adv;
            }
            true
        }
    }

    unsafe extern "C" fn parity_layout(
        _ctx: *mut c_void,
        utf8: *const c_char,
        width: c_int,
        _height: c_int,
        style: *const wc_text_style_t,
        boxes: *mut i16,
        max_chars: c_int,
    ) -> c_int {
        if utf8.is_null() || boxes.is_null() || max_chars <= 0 {
            return 0;
        }
        unsafe {
            // The Node probe uses nominal advances and (x, y, width, height)
            // boxes, including zero-sized entries for line separators.
            let (advance, line) = if style.is_null() {
                (7, 13)
            } else {
                let size = f64::from((*style).size);
                let height = (*style).line_height;
                (((size * 0.55).round() as i32).max(1),
                 if height > 0 { height } else { (size * 1.2).round() as i32 })
            };
            let text = CStr::from_ptr(utf8).to_string_lossy();
            let chars: Vec<_> = text.chars().collect();
            let count = chars.len().min(max_chars as usize);
            let mut x = 0;
            let mut y = 0;
            for (i, &ch) in chars.iter().take(count).enumerate() {
                let row = boxes.add(4 * i);
                if matches!(ch, '\r' | '\n') {
                    ptr::write_bytes(row, 0, 4);
                    if ch != '\n' || i == 0 || chars[i - 1] != '\r' {
                        x = 0;
                        y += line;
                    }
                    continue;
                }
                if ch != ' ' && x > 0 && !style.is_null() && i > 0 && chars[i - 1] == ' ' {
                    let word = chars[i..].iter().take_while(|&&c| !matches!(c, ' ' | '\r' | '\n')).count();
                    if x + word as i32 * advance > width {
                        x = 0;
                        y += line;
                    }
                }
                *row = x as i16;
                *row.add(1) = y as i16;
                *row.add(2) = advance as i16;
                *row.add(3) = line as i16;
                x += advance;
            }
            count as i32
        }
    }

    #[test]
    fn nominal_boxes_are_extents() {
        let mut boxes = [0i16; 8];
        let count = unsafe {
            parity_layout(ptr::null_mut(), c"AB".as_ptr(), 100, 13, ptr::null(), boxes.as_mut_ptr(), 2)
        };
        assert_eq!(count, 2);
        assert_eq!(boxes, [0, 0, 7, 13, 7, 0, 7, 13]);
    }

    unsafe extern "C" fn parity_rich_text(
        ctx: *mut c_void,
        utf8: *const c_char,
        width: c_int,
        height: c_int,
        formats: *const dg_text_format_t,
        count: c_uint,
        rgba: *mut u32,
    ) -> bool {
        if rgba.is_null() || width <= 0 || height <= 0 {
            return false;
        }
        unsafe {
            let n = (width as usize) * (height as usize);
            ptr::write_bytes(rgba, 0, n);
            if utf8.is_null() {
                return true;
            }
            let has_fmt = !formats.is_null() && count > 0;
            let rgb = if has_fmt { (*formats).rgb } else { 0 };
            let r = (rgb >> 16) & 255;
            let g = (rgb >> 8) & 255;
            let b = rgb & 255;
            let st = wc_text_style_t {
                font: 0,
                size: if has_fmt && (*formats).size != 0 {
                    u32::from((*formats).size)
                } else {
                    12
                },
                align: 0,
                ascent: 0,
                line_height: if has_fmt && (*formats).line_height > 0 {
                    i32::from((*formats).line_height as u16)
                } else {
                    14
                },
                face: 0,
            };
            let mut cov = vec![0u8; n];
            let ok = parity_text(ctx, utf8, width, height, &st, cov.as_mut_ptr());
            if ok {
                for (i, &a) in cov.iter().enumerate() {
                    *rgba.add(i) = if a != 0 {
                        r | (g << 8) | (b << 16) | (u32::from(a) << 24)
                    } else {
                        0
                    };
                }
            }
            ok
        }
    }

    unsafe extern "C" fn parity_rich_layout(
        ctx: *mut c_void,
        utf8: *const c_char,
        width: c_int,
        height: c_int,
        formats: *const dg_text_format_t,
        count: c_uint,
        boxes: *mut i16,
        max_chars: c_int,
    ) -> c_int {
        unsafe {
            let has_fmt = !formats.is_null() && count > 0;
            let st = wc_text_style_t {
                font: 0,
                size: if has_fmt && (*formats).size != 0 {
                    u32::from((*formats).size)
                } else {
                    12
                },
                align: 0,
                ascent: 0,
                line_height: if has_fmt && (*formats).line_height > 0 {
                    i32::from((*formats).line_height as u16)
                } else {
                    14
                },
                face: 0,
            };
            parity_layout(ctx, utf8, width, height, &st, boxes, max_chars)
        }
    }

    unsafe extern "C" fn parity_data(
        ctx: *mut c_void,
        name: *const c_char,
        out: *mut u8,
        cap: u32,
    ) -> i32 {
        if ctx.is_null() || name.is_null() {
            return -1;
        }
        unsafe {
            let h = &*(ctx as *const ParityHost);
            let Some(entry) = h.data.find(CStr::from_ptr(name).to_bytes()) else {
                return -1;
            };
            let Some(bytes) = h.data.blob.get(entry.offset as usize..)
                .and_then(|tail| tail.get(..entry.length as usize)) else {
                return -1;
            };
            let compressed = bytes.starts_with(b"D64Z") && bytes.len() >= 8;
            let size = if compressed {
                u32::from_be_bytes(bytes[4..8].try_into().unwrap())
            } else {
                entry.length
            };
            if size > i32::MAX as u32 {
                return -1;
            }
            if !out.is_null() && cap >= size {
                if compressed {
                    if d64_unpack_asset(bytes.as_ptr(), entry.length, out, cap) != size {
                        return -1;
                    }
                } else {
                    ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
                }
            }
            size as i32
        }
    }

    #[test]
    fn host_reads_packed_data_and_stream_durations() {
        let xml = b"<settings/>";
        let mut blob = b"D64Z".to_vec();
        blob.extend_from_slice(&(xml.len() as u32).to_be_bytes());
        blob.extend(miniz_oxide::deflate::compress_to_vec(xml, 6));
        let folder = std::env::temp_dir().join(format!("d64-parity-{}", std::process::id()));
        let assets = folder.join("assets");
        fs::create_dir_all(&assets).unwrap();
        fs::write(assets.join("data.json"), format!(r#"{{"file.xml":[1,{}]}}"#, blob.len())).unwrap();
        blob.insert(0, 0);
        fs::write(assets.join("data.bin"), blob).unwrap();
        fs::write(assets.join("streams.json"), br#"{"Speech":[0,32,2718]}"#).unwrap();
        let mut host = ParityHost {
            images: HostPack::default(),
            data: HostPack::open(&folder, "data", true).unwrap(),
            streams: HostPack::open(&folder, "streams", false).unwrap(),
        };
        fs::remove_dir_all(folder).unwrap();
        let ctx = ptr::from_mut(&mut host).cast();
        let mut out = [0; 32];
        unsafe {
            assert_eq!(parity_data(ctx, c"missing".as_ptr(), ptr::null_mut(), 0), -1);
            assert_eq!(parity_data(ctx, c"file.xml".as_ptr(), ptr::null_mut(), 0), xml.len() as i32);
            assert_eq!(parity_data(ctx, c"file.xml".as_ptr(), out.as_mut_ptr(), 32), xml.len() as i32);
            assert_eq!(&out[..xml.len()], xml);
            assert_eq!(parity_stream(ctx, 0, c"SPEECH".as_ptr()), 2718);
        }
    }

    unsafe extern "C" fn parity_trace(_ctx: *mut c_void, text: *const c_char) {
        if !text.is_null() {
            let s = unsafe { CStr::from_ptr(text) }.to_string_lossy();
            eprintln!("NATIVE_TRACE {s}");
        }
    }

    struct DiffStats {
        mismatched: u32,
        max_diff: u32,
        min_x: i32,
        min_y: i32,
        max_x: i32,
        max_y: i32,
        first_x: u32,
        first_y: u32,
        first_cpu: u32,
        first_gpu: u32,
    }

    fn compare_rgba(cpu: &[u32], gpu: &[u32], w: u32, h: u32, tol: u32) -> DiffStats {
        let mut s = DiffStats {
            mismatched: 0,
            max_diff: 0,
            min_x: w as i32,
            min_y: h as i32,
            max_x: -1,
            max_y: -1,
            first_x: 0,
            first_y: 0,
            first_cpu: 0,
            first_gpu: 0,
        };
        let wu = w as usize;
        for y in 0..h {
            let row = (y as usize) * wu;
            for x in 0..w {
                let idx = row + (x as usize);
                let cp = cpu[idx];
                let gp = gpu[idx];
                let dr = ((cp & 255) as i32 - (gp & 255) as i32).unsigned_abs();
                let dg = (((cp >> 8) & 255) as i32 - ((gp >> 8) & 255) as i32).unsigned_abs();
                let db = (((cp >> 16) & 255) as i32 - ((gp >> 16) & 255) as i32).unsigned_abs();
                let mx = dr.max(dg).max(db);
                if mx > s.max_diff {
                    s.max_diff = mx;
                }
                if mx > tol {
                    if s.mismatched == 0 {
                        s.first_x = x;
                        s.first_y = y;
                        s.first_cpu = cp;
                        s.first_gpu = gp;
                    }
                    let xi = x as i32;
                    let yi = y as i32;
                    if xi < s.min_x {
                        s.min_x = xi;
                    }
                    if yi < s.min_y {
                        s.min_y = yi;
                    }
                    if xi > s.max_x {
                        s.max_x = xi;
                    }
                    if yi > s.max_y {
                        s.max_y = yi;
                    }
                    s.mismatched += 1;
                }
            }
        }
        if s.mismatched == 0 {
            s.min_x = 0;
            s.min_y = 0;
            s.max_x = 0;
            s.max_y = 0;
        } else {
            s.max_x += 1;
            s.max_y += 1;
        }
        s
    }

    fn write_rgba_file(path: &Path, pixels: &[u32]) {
        let bytes = unsafe {
            slice::from_raw_parts(
                pixels.as_ptr().cast::<u8>(),
                core::mem::size_of_val(pixels),
            )
        };
        let _ = fs::write(path, bytes);
    }

    fn parse_seed(arg: &OsStr) -> u32 {
        let bytes = arg.as_bytes();
        let mut i = 0;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val: u64 = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            val = val.wrapping_mul(10).wrapping_add(u64::from(bytes[i] - b'0'));
            i += 1;
        }
        val as u32
    }

    fn parse_parity_args(rest: &[u8]) -> (u32, i32, i32, i32, Option<&[u8]>) {
        let mut tol: u32 = 1;
        let mut px: i32 = 0;
        let mut py: i32 = 0;
        let mut shown: i32 = 0;
        let mut out_prefix: Option<&[u8]> = None;

        let mut parts = rest
            .split(|b| matches!(*b, b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c))
            .filter(|s| !s.is_empty());

        if let Some(v) = parts
            .next()
            .and_then(|s| core::str::from_utf8(s).ok())
            .and_then(|s| s.parse::<u32>().ok())
        {
            tol = v;
            if let Some(v) = parts
                .next()
                .and_then(|s| core::str::from_utf8(s).ok())
                .and_then(|s| s.parse::<i32>().ok())
            {
                px = v;
                if let Some(v) = parts
                    .next()
                    .and_then(|s| core::str::from_utf8(s).ok())
                    .and_then(|s| s.parse::<i32>().ok())
                {
                    py = v;
                    if let Some(v) = parts
                        .next()
                        .and_then(|s| core::str::from_utf8(s).ok())
                        .and_then(|s| s.parse::<i32>().ok())
                    {
                        shown = v;
                        if let Some(p) = parts.next() {
                            out_prefix = Some(p);
                        }
                    }
                }
            }
        }
        (tol, px, py, shown, out_prefix)
    }

    unsafe fn write_skipped_parity(
        out: &mut impl Write,
        gpu_rendered: bool,
        reason: &str,
    ) -> io::Result<()> {
        let movie = unsafe { CStr::from_ptr(d64_movie()) }.to_bytes();
        let frame = unsafe { d64_frame() };
        let tick = unsafe { d64_ticks() };
        out.write_all(b"{\"movie\":\"")?;
        out.write_all(movie)?;
        write!(
            out,
            "\",\"frame\":{frame},\"tick\":{tick},\"gpu_rendered\":{},\
            \"skipped_reason\":\"{reason}\",\
            \"scene_mismatched\":0,\"scene_max_diff\":0,\
            \"scene_rect\":[0,0,0,0],\
            \"first_xy\":[0,0],\"first_cpu\":\"0x00000000\",\"first_gpu\":\"0x00000000\",\
            \"present_mismatched\":0,\"present_max_diff\":0}}\n",
            if gpu_rendered { "true" } else { "false" }
        )?;
        out.flush()
    }

    pub fn run() -> ExitCode {
        let args: Vec<_> = std::env::args_os().collect();
        if args.len() < 2 {
            eprintln!("usage: gles_parity <web_site_dir> [seed]");
            return ExitCode::from(2);
        }
        if let Ok(date) = std::env::var("DIRECTOR64_PROBE_DATE")
            && !director64_runtime::director::calendar::set_probe_date(&date)
        {
            eprintln!("invalid DIRECTOR64_PROBE_DATE: {date}");
            return ExitCode::from(2);
        }
        let site_dir = PathBuf::from(&args[1]);
        let boot_seed = if args.len() >= 3 {
            parse_seed(&args[2])
        } else {
            1u32
        };

        let Some(images) = HostPack::open(&site_dir, "images", true) else {
            eprintln!(
                "failed to load {}/assets/images.{{json,bin}}",
                site_dir.display()
            );
            return ExitCode::from(1);
        };
        let optional_pack = |kind: &str, load| {
            if site_dir.join("assets").join(format!("{kind}.json")).is_file() {
                HostPack::open(&site_dir, kind, load)
            } else {
                Some(HostPack::default())
            }
        };
        let (Some(streams), Some(data)) = (optional_pack("streams", false), optional_pack("data", true)) else {
            eprintln!("invalid data or streams pack");
            return ExitCode::from(1);
        };
        let mut ph = Box::new(ParityHost { images, streams, data });

        let pkg_path = site_dir.join("game.d64p");
        let Ok(pkg_data) = fs::read(&pkg_path) else {
            eprintln!("failed to read {}", pkg_path.display());
            return ExitCode::from(1);
        };

        unsafe {
            if d64_load_package(pkg_data.as_ptr(), pkg_data.len()) == 0 {
                let err = CStr::from_ptr(d64_package_error()).to_string_lossy();
                eprintln!("d64_load_package failed: {err}");
                return ExitCode::from(1);
            }

            let mut host: web_host_t = zeroed();
            host.asset = Some(parity_asset_read);
            host.asset_view = Some(parity_asset_view);
            host.text = Some(parity_text);
            host.layout = Some(parity_layout);
            host.rich_text = Some(parity_rich_text);
            host.rich_layout = Some(parity_rich_layout);
            host.stream = Some(parity_stream);
            host.data = Some(parity_data);
            host.trace = Some(parity_trace);
            host.ctx = (&mut *ph as *mut ParityHost).cast::<c_void>();
            web_runtime_host(host);

            let sw = d64_stage_width();
            let sh = d64_stage_height();
            let gl = d64_gl_create(64 * 1024 * 1024);
            if gl.is_null() || !d64_gl_prepare_headless(gl, sw, sh) {
                eprintln!("headless Mesa EGL/GLES3 init failed");
                if !gl.is_null() {
                    d64_gl_destroy(gl);
                }
                d64_shutdown();
                return ExitCode::from(1);
            }
            d64_set_gpu(d64_gl_gpu(gl));
            d64_probe_render(1);

            let boot_out = d64_boot_rpc(boot_seed);
            let comp = (d64_pixels() as *mut u8).sub(offset_of!(wc_t, pixels)) as *mut wc_t;
            let cpu_ref = libc::calloc(1, size_of::<wc_t>()) as *mut wc_t;
            if cpu_ref.is_null() {
                eprintln!("out of memory");
                d64_shutdown();
                d64_gl_destroy(gl);
                return ExitCode::from(1);
            }
            wc_init_stage(cpu_ref, (*comp).host, active_profile().image_budget, sw, sh);

            let stage_pixels = (sw as usize) * (sh as usize);
            let mut gpu_scene = vec![0u32; stage_pixels];
            let mut gpu_present = vec![0u32; stage_pixels];

            let stdout = io::stdout();
            let mut out = stdout.lock();
            if !boot_out.is_null() {
                let _ = out.write_all(CStr::from_ptr(boot_out).to_bytes());
            }
            let _ = out.flush();

            let stdin = io::stdin();
            let mut reader = stdin.lock();
            let mut raw_line = Vec::with_capacity(1024);

            loop {
                raw_line.clear();
                match reader.read_until(b'\n', &mut raw_line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                while matches!(raw_line.last(), Some(b'\n' | b'\r')) {
                    raw_line.pop();
                }
                if raw_line.is_empty() {
                    continue;
                }
                if raw_line == b"quit" {
                    break;
                }
                if raw_line == b"parity" || raw_line.starts_with(b"parity ") {
                    let (tol, px, py, shown, out_prefix) = parse_parity_args(&raw_line[6..]);

                    let mut dir = (*comp).owner as *mut dg_runtime_t;
                    if !dir.is_null() {
                        let modern = dg_p_modern(&(*dir).profile);
                        let hold_prepare = modern
                            && (*dir).phase == 0
                            && (*comp).drawn
                            && ptr::eq((*comp).owner, dir)
                            && !(*dir).transition_active
                            && !(*(*dir).values).failed
                            && ((*dir).transition_pending
                                || (*dir).event_cursor > 0
                                || (*(*dir).values).depth > 0);
                        if hold_prepare || (*dir).transition_active {
                            let reason = if (*dir).transition_active {
                                "transition_active"
                            } else {
                                "hold_prepare"
                            };
                            let _ = write_skipped_parity(&mut out, wc_gpu_rendered(comp), reason);
                            continue;
                        }
                        wc_render(comp, dir, px, py, shown != 0, 0);
                        wc_render(cpu_ref, dir, px, py, shown != 0, 0);
                    } else {
                        let _ = d64_render(px, py, shown);
                        dir = (*comp).owner as *mut dg_runtime_t;
                        if !dir.is_null() {
                            if (*dir).transition_active {
                                let _ = write_skipped_parity(
                                    &mut out,
                                    wc_gpu_rendered(comp),
                                    "transition_active",
                                );
                                continue;
                            }
                            wc_render(cpu_ref, dir, px, py, shown != 0, 0);
                        }
                    }

                    if !dir.is_null() && (*(*dir).values).failed {
                        let error = CStr::from_ptr((*(*dir).values).error.as_ptr());
                        eprintln!("parity render failed: {}", error.to_string_lossy());
                        return ExitCode::FAILURE;
                    }
                    let gpu_ren = wc_gpu_rendered(comp);
                    let fallback = if gpu_ren {
                        ""
                    } else if dir.is_null() {
                        "no_stage"
                    } else if !director64_runtime::c_abi::dg_stage_image(dir).is_null() {
                        "stage_image"
                    } else if (*comp).cache_disabled {
                        "disabled_cache"
                    } else if (*comp).gpu.begin_scene.is_none() {
                        "gpu_unavailable"
                    } else if (*dir).native_dialog && !(*dir).suspended_stage.is_null()
                        && !director64_runtime::c_abi::dg_stage_image((*dir).suspended_stage.cast()).is_null()
                    {
                        "suspended_stage_image"
                    } else {
                        "scene_unavailable"
                    };
                    let g = d64_gl_gpu(gl);
                    if gpu_ren {
                        if !g.readback_rect.is_some_and(|readback| {
                            readback(g.ctx, gpu_scene.as_mut_ptr(), sw, 0, 0, sw as c_int, sh as c_int)
                        }) {
                            eprintln!("parity scene readback failed");
                            return ExitCode::FAILURE;
                        }
                    } else {
                        ptr::copy_nonoverlapping(
                            ptr::addr_of!((*comp).scene).cast::<u32>(),
                            gpu_scene.as_mut_ptr(),
                            stage_pixels,
                        );
                    }
                    let cur: *const wc_gpu_cursor_t = if shown != 0 && (*comp).gpu_cursor.active {
                        ptr::addr_of!((*comp).gpu_cursor)
                    } else {
                        ptr::null()
                    };
                    if !d64_gl_present_readback(
                        gl,
                        gpu_ren,
                        ptr::addr_of!((*comp).pixels).cast::<u32>(),
                        ptr::null(),
                        cur,
                        gpu_present.as_mut_ptr(),
                    ) {
                        eprintln!("parity presentation readback failed");
                        return ExitCode::FAILURE;
                    }

                    let cpu_scene = slice::from_raw_parts(
                        ptr::addr_of!((*cpu_ref).scene).cast::<u32>(),
                        stage_pixels,
                    );
                    let cpu_pixels = slice::from_raw_parts(
                        ptr::addr_of!((*cpu_ref).pixels).cast::<u32>(),
                        stage_pixels,
                    );
                    let sd = compare_rgba(cpu_scene, &gpu_scene, sw, sh, tol);
                    let pd = compare_rgba(cpu_pixels, &gpu_present, sw, sh, tol);
                    if let Some(prefix) = out_prefix
                        && (sd.mismatched != 0 || pd.mismatched != 0)
                    {
                        let mut cpu_p = prefix.to_vec();
                        cpu_p.extend_from_slice(b"_cpu.rgba");
                        write_rgba_file(
                            Path::new(OsStr::from_bytes(&cpu_p)),
                            if sd.mismatched != 0 {
                                cpu_scene
                            } else {
                                cpu_pixels
                            },
                        );
                        let mut gpu_p = prefix.to_vec();
                        gpu_p.extend_from_slice(b"_gpu.rgba");
                        write_rgba_file(
                            Path::new(OsStr::from_bytes(&gpu_p)),
                            if sd.mismatched != 0 {
                                &gpu_scene
                            } else {
                                &gpu_present
                            },
                        );
                    }

                    let movie = CStr::from_ptr(d64_movie()).to_bytes();
                    let frame = d64_frame();
                    let tick = d64_ticks();
                    let _ = out.write_all(b"{\"movie\":\"");
                    let _ = out.write_all(movie);
                    let _ = write!(
                        out,
                        "\",\"frame\":{frame},\"tick\":{tick},\"gpu_rendered\":{},\
                        \"fallback_reason\":\"{fallback}\",\"scene_mismatched\":{},\"scene_max_diff\":{},\
                        \"scene_rect\":[{},{},{},{}],\
                        \"first_xy\":[{},{}],\"first_cpu\":\"0x{:08x}\",\"first_gpu\":\"0x{:08x}\",\
                        \"present_mismatched\":{},\"present_max_diff\":{}}}\n",
                        if gpu_ren { "true" } else { "false" },
                        sd.mismatched,
                        sd.max_diff,
                        sd.min_x,
                        sd.min_y,
                        sd.max_x,
                        sd.max_y,
                        sd.first_x,
                        sd.first_y,
                        sd.first_cpu,
                        sd.first_gpu,
                        pd.mismatched,
                        pd.max_diff,
                    );
                    let _ = out.flush();
                    continue;
                }

                if raw_line == b"document cancel" {
                    if d64_user_cancel(d64_user_request_id()) == 0 {
                        eprintln!("no pending document");
                        return ExitCode::FAILURE;
                    }
                    raw_line = b"step 1 0 0 0".to_vec();
                }
                // Truncate at first embedded NUL if any, matching C fgets/d64_rpc.
                if let Some(pos) = raw_line.iter().position(|&b| b == 0) {
                    raw_line.truncate(pos);
                }
                raw_line.push(0);
                let resp = d64_rpc(raw_line.as_ptr().cast::<c_char>());
                if resp.is_null() || *resp == 0 {
                    let _ = out.write_all(b"{\"error\":\"unknown command\"}\n");
                } else {
                    let _ = out.write_all(CStr::from_ptr(resp).to_bytes());
                }
                let _ = out.flush();
            }

            wc_release(cpu_ref);
            libc::free(cpu_ref.cast());
            d64_shutdown();
            d64_gl_destroy(gl);
        }

        drop(ph);
        drop(pkg_data);
        ExitCode::SUCCESS
    }
}
