//! Exercise the production package loader before a converted package enters a
//! build artifact (replaces `tools/director/validate-package.c`).

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use core::ffi::{CStr, c_char};
    use core::mem::MaybeUninit;
    use std::path::Path;
    use std::process::ExitCode;

    use director64_runtime::c_abi::{
        DG_PACKAGE_ABI_BYTES, dg_package_free, dg_package_load, dg_package_t,
    };

    const ABI_BYTES: usize = DG_PACKAGE_ABI_BYTES as usize;

    fn hex_digit(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }

    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 || args[2].as_encoded_bytes().len() != ABI_BYTES * 2 {
        eprintln!("usage: validate-package GAME.d64p ABI_HEX");
        return ExitCode::from(2);
    }

    let abi_hex = args[2].as_encoded_bytes();
    let mut abi = [0u8; ABI_BYTES];
    for (i, slot) in abi.iter_mut().enumerate() {
        let Some(hi) = hex_digit(abi_hex[i * 2]) else {
            eprintln!("invalid package ABI hex");
            return ExitCode::from(2);
        };
        let Some(lo) = hex_digit(abi_hex[i * 2 + 1]) else {
            eprintln!("invalid package ABI hex");
            return ExitCode::from(2);
        };
        *slot = (hi << 4) | lo;
    }

    let path = Path::new(&args[1]);
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("{}: {err}", path.display());
            return ExitCode::from(2);
        }
    };
    let length = bytes.len();
    let empty = [0u8; 1];
    let data_ptr = if length == 0 {
        empty.as_ptr()
    } else {
        bytes.as_ptr()
    };

    let mut package = MaybeUninit::<dg_package_t>::zeroed();
    let mut error = [0 as c_char; 256];
    let valid = unsafe {
        dg_package_load(
            package.as_mut_ptr(),
            data_ptr,
            length,
            abi.as_ptr(),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    drop(bytes);

    if !valid {
        error[error.len() - 1] = 0;
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        eprintln!("package validation failed: {message}");
        return ExitCode::from(1);
    }

    let mut package = unsafe { package.assume_init() };
    println!(
        "{{\"movies\":{},\"globals\":{},\"bytes\":{}}}",
        package.movie_count, package.global_count, length
    );
    unsafe {
        dg_package_free(&mut package);
    }
    ExitCode::SUCCESS
}
