//! Host CLI tool for inspecting staged Android asset packs.
//!
//! Replaces `tests/native/android_pack_tool.c` so `tests/test_android_packs.py`
//! can exercise the Rust pack loader directly (with zero C `libz` dependency).

#[cfg(target_os = "android")]
fn main() {
    panic!("android_pack_tool is a host-only test binary");
}

#[cfg(not(target_os = "android"))]
fn main() -> std::process::ExitCode {
    use core::ffi::{CStr, c_char, c_void};
    use core::ptr;
    use core::slice;
    use std::ffi::CString;
    use std::io::{self, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::process::ExitCode;

    use director64_android::packs::{
        HostAssetManager, host_open_assets, pack_close, pack_data, pack_find, pack_open, pack_read,
        pack_t, packs_use,
    };

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320u32 & mask);
            }
        }
        !crc
    }

    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    assert!(args.len() >= 3, "usage: android_pack_tool <assets-root> <kind> [entry...]");

    let mut manager = HostAssetManager::new(&args[1]).expect("valid assets root path");
    unsafe { packs_use(manager.as_mut_ptr()) };

    let kind_c = CString::new(args[2].as_bytes()).expect("valid pack kind");
    let mut pack = pack_t::empty();
    let mut error = [0 as c_char; 256];
    if !unsafe { pack_open(&mut pack, kind_c.as_ptr(), error.as_mut_ptr(), error.len()) } {
        assert_eq!(host_open_assets(), 0);
        let msg = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        eprintln!("{msg}");
        return ExitCode::from(2);
    }

    let stdout = io::stdout();
    let mut out = stdout.lock();
    write!(out, "{{\"count\":{},\"entries\":[", pack.count).unwrap();

    for (idx, arg) in args[3..].iter().enumerate() {
        let name_c = CString::new(arg.as_bytes()).expect("valid entry name");
        let entry_ptr = unsafe { pack_find(&pack, name_c.as_ptr()) };
        assert!(!entry_ptr.is_null(), "missing entry {:?}", arg);
        let entry = unsafe { &*entry_ptr };

        let len = entry.length as usize;
        let mut bytes = vec![0u8; len.max(1)];
        let read_n = unsafe {
            libc::pread(
                pack.fd,
                bytes.as_mut_ptr().cast::<c_void>(),
                len,
                (pack.base + entry.offset) as libc::off_t,
            )
        };
        assert_eq!(read_n, len as isize);

        let mapped = if len == 0 {
            &[][..]
        } else {
            let data_ptr = unsafe { pack_data(&pack, entry_ptr) };
            unsafe { slice::from_raw_parts(data_ptr, len) }
        };
        assert_eq!(&bytes[..len], mapped);

        let plain_len = unsafe { pack_read(&pack, name_c.as_ptr(), ptr::null_mut(), 0) };
        let mut plain = vec![0u8; (plain_len as usize).max(1)];
        let inflated = unsafe {
            pack_read(&pack, name_c.as_ptr(), plain.as_mut_ptr(), plain_len)
        };
        assert_eq!(inflated, plain_len);

        write!(
            out,
            "{}[{},{},{},{},{}]",
            if idx == 0 { "" } else { "," },
            entry.offset,
            entry.length,
            entry.extra,
            crc32(&bytes[..len]),
            plain_len
        )
        .unwrap();
    }

    assert!(unsafe { pack_find(&pack, c"missing synthetic asset".as_ptr()) }.is_null());
    writeln!(out, "]}}").unwrap();
    out.flush().unwrap();

    unsafe { pack_close(&mut pack) };
    assert!(host_open_assets() == 0 && pack.fd == -1);
    ExitCode::SUCCESS
}
