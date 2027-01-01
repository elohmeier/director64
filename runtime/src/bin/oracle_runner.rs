//! Execute a compiled synthetic Lingo oracle package against the unified
//! Director runtime and export the FileIO result written by the probe (ports
//! `tools/reference/oracle_runner.c`).
//!
//! Usage: oracle_runner <package.d64p> <result_filename> <output_path>

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    use core::ffi::{CStr, c_char, c_uint, c_void};
    use core::mem::MaybeUninit;
    use core::ptr;
    use std::io::Write;
    use std::process::ExitCode;

    use director64_runtime::c_abi::{
        dg_enter, dg_init_profile, dg_member_t, dg_package_free, dg_package_load, dg_package_t,
        dg_platform_t, dg_runtime_t, dg_tick, lv_runtime_t, lv_start, lv_use_symbols,
    };

    const VFS_SLOTS: usize = 16;
    const VFS_NAME_LEN: usize = 128;

    struct VfsFile {
        used: bool,
        name: [u8; VFS_NAME_LEN],
        data: Vec<u8>,
    }

    impl VfsFile {
        fn new() -> Self {
            Self {
                used: false,
                name: [0u8; VFS_NAME_LEN],
                data: Vec::new(),
            }
        }

        fn name_bytes(&self) -> &[u8] {
            let end = self
                .name
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(self.name.len());
            &self.name[..end]
        }
    }

    struct OracleCtx {
        files: [VfsFile; VFS_SLOTS],
        channel_busy: [bool; 8],
        channel_looping: [bool; 8],
        channel_stream: [[u8; VFS_NAME_LEN]; 8],
    }

    impl OracleCtx {
        fn new() -> Self {
            Self {
                files: core::array::from_fn(|_| VfsFile::new()),
                channel_busy: [false; 8],
                channel_looping: [false; 8],
                channel_stream: [[0u8; VFS_NAME_LEN]; 8],
            }
        }
    }

    fn base_name(path: &[u8]) -> &[u8] {
        let mut start = 0usize;
        for (i, &b) in path.iter().enumerate() {
            if b == b'\\' || b == b'/' || b == b':' {
                start = i + 1;
            }
        }
        &path[start..]
    }

    fn cstr_bytes<'a>(p: *const c_char) -> &'a [u8] {
        if p.is_null() {
            &[]
        } else {
            unsafe { CStr::from_ptr(p).to_bytes() }
        }
    }

    fn vfs_find_index(ctx: &OracleCtx, name: &[u8]) -> Option<usize> {
        let key = base_name(name);
        ctx.files
            .iter()
            .position(|slot| slot.used && slot.name_bytes().eq_ignore_ascii_case(key))
    }

    unsafe extern "C" fn vfs_write(
        raw: *mut c_void,
        name: *const c_char,
        data: *const c_char,
        len: c_uint,
    ) -> bool {
        let ctx = unsafe { &mut *(raw as *mut OracleCtx) };
        let key = base_name(cstr_bytes(name));
        if key.is_empty() || key.len() >= VFS_NAME_LEN {
            return false;
        }
        let idx = match vfs_find_index(ctx, key) {
            Some(idx) => idx,
            None => match ctx.files.iter().position(|slot| !slot.used) {
                Some(idx) => {
                    let slot = &mut ctx.files[idx];
                    slot.used = true;
                    slot.name.fill(0);
                    slot.name[..key.len()].copy_from_slice(key);
                    idx
                }
                None => return false,
            },
        };
        let len = len as usize;
        let slot = &mut ctx.files[idx];
        slot.data.clear();
        if len > 0 {
            if data.is_null() {
                return false;
            }
            let src = unsafe { core::slice::from_raw_parts(data as *const u8, len) };
            slot.data.extend_from_slice(src);
        }
        true
    }

    unsafe extern "C" fn vfs_read(
        raw: *mut c_void,
        name: *const c_char,
        out: *mut c_char,
        cap: c_uint,
        len: *mut c_uint,
    ) -> bool {
        let ctx = unsafe { &*(raw as *const OracleCtx) };
        let Some(idx) = vfs_find_index(ctx, cstr_bytes(name)) else {
            return false;
        };
        let slot = &ctx.files[idx];
        let n = slot.data.len().min(cap as usize);
        if n > 0 && !out.is_null() {
            unsafe {
                ptr::copy_nonoverlapping(slot.data.as_ptr(), out as *mut u8, n);
            }
        }
        if !len.is_null() {
            unsafe {
                *len = n as c_uint;
            }
        }
        true
    }

    unsafe extern "C" fn vfs_exists(raw: *mut c_void, name: *const c_char) -> bool {
        let ctx = unsafe { &*(raw as *const OracleCtx) };
        vfs_find_index(ctx, cstr_bytes(name)).is_some()
    }

    unsafe extern "C" fn vfs_remove(raw: *mut c_void, name: *const c_char) -> bool {
        let ctx = unsafe { &mut *(raw as *mut OracleCtx) };
        let Some(idx) = vfs_find_index(ctx, cstr_bytes(name)) else {
            return false;
        };
        let slot = &mut ctx.files[idx];
        slot.used = false;
        slot.name.fill(0);
        slot.data.clear();
        true
    }

    unsafe extern "C" fn oracle_sound_busy(raw: *mut c_void, channel: c_uint) -> bool {
        let ctx = unsafe { &*(raw as *const OracleCtx) };
        if channel < 8 {
            ctx.channel_busy[channel as usize]
        } else {
            false
        }
    }

    unsafe extern "C" fn oracle_sound(
        raw: *mut c_void,
        channel: c_uint,
        member: *const dg_member_t,
    ) {
        let ctx = unsafe { &mut *(raw as *mut OracleCtx) };
        if channel < 8 {
            ctx.channel_busy[channel as usize] = !member.is_null();
            ctx.channel_looping[channel as usize] =
                !member.is_null() && unsafe { (*member).looping != 0 };
        }
    }

    // Director passes zero-based service channels. Breaking a loop leaves
    // playback busy until the tail completes. This fixture has no PCM clock.
    unsafe extern "C" fn oracle_break_loop(raw: *mut c_void, channel: c_uint) {
        let ctx = unsafe { &mut *(raw as *mut OracleCtx) };
        if let Some(looping) = ctx.channel_looping.get_mut(channel as usize) {
            *looping = false;
        }
    }

    unsafe extern "C" fn oracle_play_file(
        raw: *mut c_void,
        channel: c_uint,
        stream: *const c_char,
    ) {
        let ctx = unsafe { &mut *(raw as *mut OracleCtx) };
        if channel >= 8 {
            return;
        }
        let idx = channel as usize;
        ctx.channel_looping[idx] = false;
        let bytes = cstr_bytes(stream);
        if bytes.is_empty() {
            ctx.channel_busy[idx] = false;
            ctx.channel_stream[idx][0] = 0;
            return;
        }
        ctx.channel_busy[idx] = true;
        let copy_len = bytes.len().min(VFS_NAME_LEN - 1);
        ctx.channel_stream[idx][..copy_len].copy_from_slice(&bytes[..copy_len]);
        ctx.channel_stream[idx][copy_len] = 0;
    }

    unsafe extern "C" fn oracle_stream_name(
        raw: *mut c_void,
        path: *const c_char,
    ) -> *const c_char {
        let ctx = unsafe { &*(raw as *const OracleCtx) };
        match vfs_find_index(ctx, cstr_bytes(path)) {
            Some(idx) => ctx.files[idx].name.as_ptr() as *const c_char,
            None => ptr::null(),
        }
    }

    fn alloc_zeroed_box<T>() -> Box<T> {
        let layout = std::alloc::Layout::new::<T>();
        let ptr = unsafe { std::alloc::alloc_zeroed(layout) as *mut T };
        if ptr.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        unsafe { Box::from_raw(ptr) }
    }

    fn c_buf_string(buf: &[c_char]) -> String {
        let bytes: Vec<u8> = buf
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as u8)
            .collect();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    struct PackageGuard(dg_package_t);
    impl Drop for PackageGuard {
        fn drop(&mut self) {
            unsafe {
                dg_package_free(&mut self.0);
            }
        }
    }

    let args: Vec<String> = std::env::args().collect();
    if args.len() != 4 {
        eprintln!(
            "usage: {} <package.d64p> <result_filename> <output_path>",
            args[0]
        );
        return ExitCode::from(2);
    }

    let bytes = match std::fs::read(&args[1]) {
        Ok(b) => b,
        Err(_) => {
            eprintln!("cannot open package: {}", args[1]);
            return ExitCode::from(2);
        }
    };
    if bytes.len() <= 32 {
        eprintln!("invalid package length");
        return ExitCode::from(2);
    }

    let mut package_raw = MaybeUninit::<dg_package_t>::zeroed();
    let mut error = [0 as c_char; 256];
    let loaded = unsafe {
        dg_package_load(
            package_raw.as_mut_ptr(),
            bytes.as_ptr(),
            bytes.len(),
            bytes.as_ptr().add(12),
            error.as_mut_ptr(),
            error.len(),
        )
    };
    if !loaded {
        eprintln!("package load failed: {}", c_buf_string(&error));
        return ExitCode::from(1);
    }
    let package = PackageGuard(unsafe { package_raw.assume_init() });
    unsafe {
        lv_use_symbols(package.0.symbols);
    }

    let mut director = alloc_zeroed_box::<dg_runtime_t>();
    let mut values = alloc_zeroed_box::<lv_runtime_t>();
    let mut ctx = Box::new(OracleCtx::new());

    let mut platform = unsafe { MaybeUninit::<dg_platform_t>::zeroed().assume_init() };
    platform.read_file = Some(vfs_read);
    platform.write_file = Some(vfs_write);
    platform.file_exists = Some(vfs_exists);
    platform.remove_file = Some(vfs_remove);
    platform.sound_busy = Some(oracle_sound_busy);
    platform.sound = Some(oracle_sound);
    platform.sound_break_loop = Some(oracle_break_loop);
    platform.play_file = Some(oracle_play_file);
    platform.stream_name = Some(oracle_stream_name);

    unsafe {
        dg_init_profile(
            director.as_mut(),
            values.as_mut(),
            package.0.profile,
            platform,
            (&mut *ctx as *mut OracleCtx).cast(),
            package.0.globals,
            package.0.global_count,
            1,
        );
    }

    if package.0.movie_count == 0 || package.0.registry.is_null() {
        eprintln!("dg_enter failed: unknown");
        return ExitCode::from(1);
    }
    let movie0 = unsafe { *package.0.registry };
    if movie0.is_null() || !unsafe { dg_enter(director.as_mut(), movie0, 1, ptr::null(), 0) } {
        let msg = c_buf_string(&values.error);
        eprintln!(
            "dg_enter failed: {}",
            if msg.is_empty() { "unknown" } else { &msg }
        );
        return ExitCode::from(1);
    }

    let code = unsafe { (*movie0).code };
    let mut started = unsafe {
        lv_start(
            values.as_mut(),
            code,
            c"startup".as_ptr(),
            0,
            0,
            ptr::null(),
        )
    };
    if !started {
        started = unsafe {
            lv_start(
                values.as_mut(),
                code,
                c"startmovie".as_ptr(),
                0,
                0,
                ptr::null(),
            )
        };
    }
    if !started {
        eprintln!("probe has no startup or startmovie handler");
        return ExitCode::from(1);
    }

    for _tick in 0..10_000u32 {
        if !unsafe { dg_tick(director.as_mut(), 0, 0, false, 1_000_000) } {
            let msg = c_buf_string(&values.error);
            eprintln!(
                "runtime error: {}",
                if msg.is_empty() { "tick failed" } else { &msg }
            );
            return ExitCode::from(1);
        }
        if values.failed {
            eprintln!("lingo error: {}", c_buf_string(&values.error));
            return ExitCode::from(1);
        }
        if values.script_error_count > 0 {
            eprintln!("script error: {}", c_buf_string(&values.last_script_error));
            return ExitCode::from(1);
        }
        if values.depth == 0 && !values.yielded
            && vfs_find_index(&ctx, args[2].as_bytes()).is_some_and(|i| {
                let marker = b"DIRECTOR64_PROBE_COMPLETE";
                ctx.files[i].data.windows(marker.len()).any(|x| x == marker)
            })
        {
            break;
        }
    }
    if values.depth != 0 {
        eprintln!("probe did not finish within tick budget");
        return ExitCode::from(1);
    }

    let Some(result_idx) = vfs_find_index(&ctx, args[2].as_bytes()) else {
        eprintln!("probe did not write result file: {}", args[2]);
        return ExitCode::from(2);
    };
    let result_data = &ctx.files[result_idx].data;
    let marker = b"DIRECTOR64_PROBE_COMPLETE";
    if !result_data.windows(marker.len()).any(|x| x == marker) {
        eprintln!("probe did not complete within tick budget");
        return ExitCode::from(2);
    }
    let mut out = match std::fs::File::create(&args[3]) {
        Ok(f) => f,
        Err(_) => {
            eprintln!("cannot open output file: {}", args[3]);
            return ExitCode::from(2);
        }
    };
    if !result_data.is_empty() && out.write_all(result_data).is_err() {
        eprintln!("failed writing output");
        return ExitCode::from(2);
    }

    drop(bytes);
    ExitCode::SUCCESS
}
