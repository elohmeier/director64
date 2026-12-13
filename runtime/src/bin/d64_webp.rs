//! The converter's image packer (`src/director64/convert.py`): stores an FDI
//! image as lossless WebP inside a `"D64W"` container, kept only when the
//! runtime's decoder gives back the exact stored bytes (ports
//! `tools/convert/webp_tool.c`).
//!
//!   d64-webp pack METHOD QUALITY   reads `IN<TAB>OUT` lines on stdin: writes
//!                                  `OUT` for each image that packs, no `OUT`
//!                                  for one that does not
//!   d64-webp unpack IN OUT         extracts a D64W image's stored bytes

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use std::io::BufRead;
    use std::process::ExitCode;

    use director64_runtime::c_alloc::c_free;
    use director64_runtime::compositor::webp::{
        bitmap_needs_tiles, bitmap_plane_pixels, bitmap_tile_index, dg_webp_fdi, dg_webp_packed,
    };
    use image_webp::{ColorType, WebPEncoder};

    #[inline]
    fn be32(p: &[u8]) -> u32 {
        u32::from_be_bytes([p[0], p[1], p[2], p[3]])
    }

    #[inline]
    fn be16(p: &[u8]) -> u32 {
        u32::from(u16::from_be_bytes([p[0], p[1]]))
    }

    fn d64w_encode(fdi: &[u8]) -> Option<Vec<u8>> {
        let length = u32::try_from(fdi.len()).ok()?;
        if length < 32 || be32(&fdi[4..8]) != length {
            return None;
        }
        let wide = &fdi[..4] == b"FDI2";
        let planes = &fdi[..4] == b"FDIA";
        if !wide && !planes && &fdi[..4] != b"FDI1" {
            return None;
        }
        let width = be16(&fdi[8..10]);
        let height = be16(&fdi[10..12]);
        if width == 0 || height == 0 || width > 16383 || height > 16383 {
            return None;
        }
        let tiled = bitmap_needs_tiles(width, height);
        let plane = bitmap_plane_pixels(width, height);
        let alpha_offset = if planes { be32(&fdi[20..24]) } else { 0 };
        let color_bytes = plane.checked_mul(if wide { 4 } else { 2 })?;
        if 32u64.checked_add(color_bytes)? > u64::from(length) {
            return None;
        }
        if planes && u64::from(alpha_offset).checked_add(plane)? > u64::from(length) {
            return None;
        }

        let rgba_len = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let mut rgba = vec![0u8; rgba_len];
        for y in 0..height {
            for x in 0..width {
                let dst = ((y as usize) * (width as usize) + (x as usize)) * 4;
                let slot = if tiled {
                    bitmap_tile_index(width, x, y) as usize
                } else {
                    (y as usize) * (width as usize) + (x as usize)
                };
                if wide {
                    let src = 32 + slot * 4;
                    rgba[dst..dst + 4].copy_from_slice(&fdi[src..src + 4]);
                    continue;
                }
                let word = be16(&fdi[32 + slot * 2..32 + slot * 2 + 2]);
                let r = (word >> 11) & 31;
                let g = (word >> 6) & 31;
                let b = (word >> 1) & 31;
                rgba[dst] = ((r << 3) | (r >> 2)) as u8;
                rgba[dst + 1] = ((g << 3) | (g >> 2)) as u8;
                rgba[dst + 2] = ((b << 3) | (b >> 2)) as u8;
                rgba[dst + 3] = if planes {
                    fdi[alpha_offset as usize + slot]
                } else if (word & 1) != 0 {
                    255
                } else {
                    0
                };
            }
        }

        let mut webp_bytes = Vec::new();
        WebPEncoder::new(&mut webp_bytes)
            .encode(&rgba, width, height, ColorType::Rgba8)
            .ok()?;

        let total = 40usize.checked_add(webp_bytes.len())?;
        let total_u32 = u32::try_from(total).ok()?;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"D64W");
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&fdi[..32]);
        out.extend_from_slice(&webp_bytes);

        let mut check_length: u32 = 0;
        let check = unsafe { dg_webp_fdi(out.as_ptr(), total_u32, &mut check_length) };
        if check.is_null() {
            return None;
        }
        let exact = check_length == length
            && unsafe { core::slice::from_raw_parts(check, check_length as usize) } == fdi;
        unsafe { c_free(check) };
        if exact { Some(out) } else { None }
    }

    let args: Vec<String> = std::env::args().collect();
    if args.len() == 4 && args[1] == "unpack" {
        let data = std::fs::read(&args[2]).ok();
        let unpacked = data.as_deref().and_then(|bytes| {
            let len = u32::try_from(bytes.len()).ok()?;
            if !unsafe { dg_webp_packed(bytes.as_ptr(), len) } {
                return None;
            }
            let mut out_len: u32 = 0;
            let ptr = unsafe { dg_webp_fdi(bytes.as_ptr(), len, &mut out_len) };
            if ptr.is_null() {
                return None;
            }
            let slice = unsafe { core::slice::from_raw_parts(ptr, out_len as usize) };
            let wrote = std::fs::write(&args[3], slice).is_ok();
            unsafe { c_free(ptr) };
            wrote.then_some(())
        });
        if unpacked.is_none() {
            eprintln!("d64-webp: {}: not a valid D64W image", args[2]);
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    if args.len() != 4 || args[1] != "pack" {
        eprintln!(
            "usage: d64-webp pack METHOD QUALITY < IN<TAB>OUT lines\n       d64-webp unpack IN OUT"
        );
        return ExitCode::from(2);
    }

    // METHOD and QUALITY are accepted for CLI compatibility with the C tool;
    // `image_webp::WebPEncoder` always encodes lossless VP8L.
    let (_method, _quality) = (&args[2], &args[3]);

    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return ExitCode::from(1),
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        let Some((in_path, out_path)) = trimmed.split_once('\t') else {
            eprintln!("d64-webp: expected IN<TAB>OUT");
            return ExitCode::from(2);
        };
        let Ok(fdi) = std::fs::read(in_path) else {
            eprintln!("d64-webp: {in_path}: cannot read");
            return ExitCode::from(1);
        };
        if let Some(packed) = d64w_encode(&fdi)
            && std::fs::write(out_path, &packed).is_err()
        {
            eprintln!("d64-webp: {out_path}: cannot write");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}
