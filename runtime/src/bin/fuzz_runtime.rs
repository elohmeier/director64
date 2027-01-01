//! Coverage-guided / corpus binary harness for the Director64 package loader
//! and image decoder using synthetic seeds only, never retail media (ports
//! `tools/validation/fuzz-runtime.c`).

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use core::ffi::{c_char, c_int};
    use core::mem::MaybeUninit;
    use std::io::Read;
    use std::path::Path;
    use std::process::ExitCode;

    use director64_runtime::c_abi::{
        DG_PACKAGE_ABI_BYTES, dg_package_free, dg_package_load, dg_package_t, wc_decode_v,
    };

    pub fn fuzz_one_input(data: &[u8]) {
        if data.is_empty() || data.len() > 1024 * 1024 {
            return;
        }
        let first = data[0];
        let rest = &data[1..];
        if (first & 1) != 0 {
            const ABI: [u8; DG_PACKAGE_ABI_BYTES as usize] = [
                1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
            ];
            let mut package = MaybeUninit::<dg_package_t>::zeroed();
            let mut error = [0 as c_char; 256];
            let empty = [0u8; 1];
            let ptr = if rest.is_empty() {
                empty.as_ptr()
            } else {
                rest.as_ptr()
            };
            unsafe {
                dg_package_load(
                    package.as_mut_ptr(),
                    ptr,
                    rest.len(),
                    ABI.as_ptr(),
                    error.as_mut_ptr(),
                    error.len(),
                );
                dg_package_free(package.as_mut_ptr());
            }
        } else if rest.len() >= 32 {
            let width = (u32::from(rest[8]) << 8) | u32::from(rest[9]);
            let height = (u32::from(rest[10]) << 8) | u32::from(rest[11]);
            if width == 0 || height == 0 || width > 256 || height > 256 {
                return;
            }
            let mut pixels = vec![0u32; (width as usize) * (height as usize)];
            let mut follow = false;
            unsafe {
                wc_decode_v(
                    false,
                    false,
                    false,
                    rest.as_ptr(),
                    rest.len() as u32,
                    width,
                    height,
                    u32::from(rest[12] % 42),
                    pixels.as_mut_ptr(),
                    &mut follow,
                );
            }
        }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, length: usize) -> c_int {
        if !data.is_null() && length > 0 {
            let slice = unsafe { core::slice::from_raw_parts(data, length) };
            fuzz_one_input(slice);
        }
        0
    }

    fn run_path(path: &Path) -> Result<(), String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() {
            let mut entries: Vec<_> = std::fs::read_dir(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                run_path(&entry.path())?;
            }
        } else {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            fuzz_one_input(&bytes);
        }
        Ok(())
    }

    // Compare the loader's rendered pixels to generated opaque RGBA source
    // values. Keep the seed reproducible across machines and both profiles.
    fn generated_images(seconds: u64) {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut seed = 0xD641u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        let mut cases = 0;
        while cases < 128 || start.elapsed() < Duration::from_secs(seconds) {
            let w = 1 + (next() >> 24) % 31;
            let h = 1 + (next() >> 24) % 31;
            let len = 32 + 4 * w * h;
            let mut image = vec![0u8; len as usize];
            image[..4].copy_from_slice(b"FDI2");
            image[4..8].copy_from_slice(&len.to_be_bytes());
            image[8..10].copy_from_slice(&(w as u16).to_be_bytes());
            image[10..12].copy_from_slice(&(h as u16).to_be_bytes());
            let mut pixels = vec![0u32; (w * h) as usize];
            for px in image[32..].chunks_exact_mut(4) {
                px.copy_from_slice(&(next() | 0xff000000).to_le_bytes());
            }
            for modern in [false, true] {
                assert!(unsafe {
                    wc_decode_v(modern, false, modern, image.as_ptr(), len, w, h, 0,
                        pixels.as_mut_ptr(), core::ptr::null_mut())
                }, "case {cases}");
                for (i, px) in image[32..].chunks_exact(4).enumerate() {
                    assert_eq!(pixels[i].to_le_bytes(), px, "case {cases} pixel {i}");
                }
            }
            cases += 1;
        }
        println!("{cases} generated RGBA images checked in both profiles");
    }

    pub fn run() -> ExitCode {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.is_empty() {
            let mut buf = Vec::new();
            if let Err(err) = std::io::stdin().read_to_end(&mut buf) {
                eprintln!("fuzz-runtime: stdin: {err}");
                return ExitCode::from(1);
            }
            fuzz_one_input(&buf);
            return ExitCode::SUCCESS;
        }
        if let Ok(seconds) = std::env::var("FUZZ_SECONDS") {
            generated_images(seconds.parse().expect("FUZZ_SECONDS must be an unsigned integer"));
        }
        for arg in args {
            if let Err(err) = run_path(Path::new(&arg)) {
                eprintln!("fuzz-runtime: {err}");
                return ExitCode::from(1);
            }
        }
        ExitCode::SUCCESS
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    native::run()
}
