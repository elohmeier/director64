//! Modal user file dialogs, FileIO external file handles, BMP export, and PrintOMatic.
//!
//! Replaces `runtime/director/user_files.c`.

use core::ffi::c_char;
use std::sync::Mutex;

use crate::c_abi::{
    DG_USER_EXPORT, DG_USER_OPEN, DG_USER_PRINT, DG_USER_SAVE, LV_FILE, LV_LIST, LV_MEMBER,
    LV_RETURN, LV_XTRA, LV_YIELD, dg_image_entry_t, dg_imaging_changed, dg_imaging_copy,
    dg_imaging_member, dg_imaging_new, dg_imaging_read, dg_member, dg_member_t, dg_pixel_image_t,
    dg_runtime_t, dg_user_request_t, lv_at, lv_byte_count, lv_bytes, lv_count, lv_cstr, lv_fail,
    lv_flow_t, lv_frame_t, lv_handler_t, lv_integer, lv_movie_t, lv_num, lv_rect, lv_runtime_t,
    lv_script_fail, lv_start, lv_t, lv_text, lv_text_utf8, lv_truth,
};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ci, dg_id_cast, dg_p_d10, dg_p_modern, lv_id, lv_make, lv_type,
    write_c_buf,
};

const USER_FILE_SLOTS: usize = 8;
const USER_FILE_LIMIT: usize = 16 * 1024 * 1024;
const USER_MEMORY_LIMIT: u64 = 64 * 1024 * 1024;

struct UserFile {
    id: u32,
    refs: u32,
    width: u32,
    height: u32,
    data: Vec<u8>,
    pixels: Vec<u32>,
    exists: bool,
    writable: bool,
    name: [c_char; 128],
}

impl Default for UserFile {
    fn default() -> Self {
        Self {
            id: 0,
            refs: 0,
            width: 0,
            height: 0,
            data: Vec::new(),
            pixels: Vec::new(),
            exists: false,
            writable: false,
            name: [0; 128],
        }
    }
}

impl UserFile {
    fn clear(&mut self) {
        self.id = 0;
        self.refs = 0;
        self.width = 0;
        self.height = 0;
        self.data.clear();
        self.data.shrink_to_fit();
        self.pixels.clear();
        self.pixels.shrink_to_fit();
        self.exists = false;
        self.writable = false;
        self.name = [0; 128];
    }

    fn memory_bytes(&self) -> u64 {
        self.data.len() as u64 + u64::from(self.width) * u64::from(self.height) * 4
    }
}

struct UserState {
    files: [UserFile; USER_FILE_SLOTS],
    request: dg_user_request_t,
    owner: usize,
    serial: u32,
    done: bool,
    cancelled: bool,
    success: bool,
    path: [c_char; 192],
    filter: [c_char; 256],
    print_pixels: Vec<u32>,
    print_frame: [i32; 4],
    print_margin: [i32; 4],
    print_frames: [[i32; 4]; 8],
    print_frame_count: usize,
    print_cur_frame: usize,
    print_page: u32,
    print_cursor_x: i32,
    print_cursor_y: i32,
    print_line_spacing: i32,
    print_width: i32,
    print_height: i32,
    print_name: [c_char; 128],
    print_owner: usize,
    direct_image_member: u32,
    paint_clip: [i32; 4],
}

unsafe impl Send for UserState {}

impl UserState {
    const fn zeroed_req() -> dg_user_request_t {
        dg_user_request_t {
            id: 0,
            kind: 0,
            title: [0; 160],
            name: [0; 128],
            filter: [0; 256],
            data: core::ptr::null(),
            size: 0,
        }
    }

    fn new() -> Self {
        Self {
            files: core::array::from_fn(|_| UserFile::default()),
            request: Self::zeroed_req(),
            owner: 0,
            serial: 0,
            done: false,
            cancelled: false,
            success: false,
            path: [0; 192],
            filter: [0; 256],
            print_pixels: Vec::new(),
            print_frame: [0; 4],
            print_margin: [0; 4],
            print_frames: [[0; 4]; 8],
            print_frame_count: 0,
            print_cur_frame: 0,
            print_page: 1,
            print_cursor_x: 0,
            print_cursor_y: 0,
            print_line_spacing: 14,
            print_width: 595,
            print_height: 842,
            print_name: [0; 128],
            print_owner: 0,
            direct_image_member: 0,
            paint_clip: [0; 4],
        }
    }

    fn print_reset_layout(&mut self) {
        self.print_page = 1;
        self.print_frame_count = 0;
        self.print_cur_frame = 0;
        self.print_cursor_x = 0;
        self.print_cursor_y = 0;
        self.print_line_spacing = 14;
    }

    fn print_advance(&mut self, mut dy: i32) {
        if dy <= 0 {
            dy = if self.print_line_spacing > 0 {
                self.print_line_spacing
            } else {
                14
            };
        }
        self.print_cursor_y += dy;
        let f = if self.print_frame_count != 0 {
            self.print_frames[self.print_cur_frame]
        } else {
            self.print_frame
        };
        if f[3] > f[1] && self.print_cursor_y >= f[3] {
            if self.print_frame_count > 1 && self.print_cur_frame + 1 < self.print_frame_count {
                self.print_cur_frame += 1;
                self.print_cursor_x = self.print_frames[self.print_cur_frame][0];
                self.print_cursor_y = self.print_frames[self.print_cur_frame][1];
            } else {
                self.print_page += 1;
                self.print_cur_frame = 0;
                let first = if self.print_frame_count != 0 {
                    self.print_frames[0]
                } else {
                    self.print_frame
                };
                self.print_cursor_x = first[0];
                self.print_cursor_y = first[1];
            }
            if self.print_frame_count != 0 {
                self.print_frame = self.print_frames[self.print_cur_frame];
            }
        }
    }

    fn find_by_id(&self, id: u32) -> Option<usize> {
        self.files.iter().position(|f| f.id == id && id != 0)
    }

    fn find_by_path(&self, path: &[u8]) -> Option<usize> {
        const PREFIX: &[u8] = b"C:\\Director64Files\\";
        if path.len() <= PREFIX.len() || !path[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
            return None;
        }
        let mut i = PREFIX.len();
        let mut id: u32 = 0;
        let mut digits = 0usize;
        while i < path.len() && path[i].is_ascii_digit() {
            digits += 1;
            if digits > 9 || id > 100_000_000 {
                return None;
            }
            id = id * 10 + u32::from(path[i] - b'0');
            i += 1;
        }
        if digits == 0 || i >= path.len() || path[i] != b'\\' {
            return None;
        }
        i += 1;
        if i >= path.len() {
            return None;
        }
        for &b in &path[i..] {
            if b == b'\\' || b == b'/' || b == b':' || b < 32 {
                return None;
            }
        }
        self.find_by_id(id)
    }
}

static STATE: Mutex<Option<Box<UserState>>> = Mutex::new(None);
// Exposed snapshot for `dg_user_request()` returning a stable pointer.
struct SyncReq(core::cell::UnsafeCell<dg_user_request_t>);
unsafe impl Sync for SyncReq {}
static PUBLIC_REQUEST: SyncReq = SyncReq(core::cell::UnsafeCell::new(UserState::zeroed_req()));

fn with_state<R>(f: impl FnOnce(&mut UserState) -> R) -> R {
    let mut guard = STATE.lock().unwrap();
    let st = guard.get_or_insert_with(|| Box::new(UserState::new()));
    let res = f(st);
    unsafe {
        *PUBLIC_REQUEST.0.get() = st.request;
    }
    res
}

fn validate_user_name(dst: &mut [c_char; 128], filename: &[u8]) -> bool {
    if filename.is_empty() || filename.len() >= 128 || filename == b"." || filename == b".." {
        return false;
    }
    for &ch in filename {
        if ch < 32 || ch == b'/' || ch == b'\\' || ch == b':' || ch == 127 {
            return false;
        }
    }
    write_c_buf(dst, filename);
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn dg_user_reset() {
    with_state(|st| {
        for f in &mut st.files {
            f.clear();
        }
        st.request = UserState::zeroed_req();
        st.owner = 0;
        st.done = false;
        st.cancelled = false;
        st.success = false;
        st.path[0] = 0;
        st.filter[0] = 0;
        st.print_pixels.clear();
        st.print_pixels.shrink_to_fit();
        st.print_owner = 0;
    });
}

#[unsafe(no_mangle)]
pub extern "C" fn dg_user_request() -> *const dg_user_request_t {
    let active = with_state(|st| st.request.kind != 0);
    if active {
        PUBLIC_REQUEST.0.get() as *const dg_user_request_t
    } else {
        core::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_user_reply(
    id: u32,
    name: *const c_char,
    data: *const u8,
    size: u32,
    pixels: *const u32,
    width: u32,
    height: u32,
) -> bool {
    unsafe {
        let name_bytes = cstr_bytes(name);
        with_state(|st| {
            if id != st.request.id
                || st.done
                || (st.request.kind != DG_USER_OPEN && st.request.kind != DG_USER_SAVE)
            {
                return false;
            }
            let Some(idx) = st.find_by_id(id) else {
                return false;
            };
            let mut new_name = [0 as c_char; 128];
            if !validate_user_name(&mut new_name, name_bytes)
                || (size as usize) > USER_FILE_LIMIT
                || (size != 0 && data.is_null())
                || width > 4096
                || height > 4096
                || ((width != 0 || height != 0) && (width == 0 || height == 0 || pixels.is_null()))
                || u64::from(width) * u64::from(height) * 4 > 32 * 1024 * 1024
            {
                return false;
            }
            let mut bytes = u64::from(width) * u64::from(height) * 4 + u64::from(size);
            for (i, f) in st.files.iter().enumerate() {
                if i != idx {
                    bytes += f.memory_bytes();
                }
            }
            for i in 0..USER_FILE_SLOTS {
                if bytes <= USER_MEMORY_LIMIT {
                    break;
                }
                if i == idx || st.files[i].refs != 0 {
                    continue;
                }
                bytes -= st.files[i].memory_bytes();
                st.files[i].clear();
            }
            if bytes > USER_MEMORY_LIMIT {
                return false;
            }
            let new_data = if size != 0 {
                core::slice::from_raw_parts(data, size as usize).to_vec()
            } else {
                Vec::new()
            };
            let new_pixels = if width != 0 {
                core::slice::from_raw_parts(pixels, (width as usize) * (height as usize)).to_vec()
            } else {
                Vec::new()
            };
            let kind = st.request.kind;
            let f = &mut st.files[idx];
            f.name = new_name;
            f.data = new_data;
            f.pixels = new_pixels;
            f.width = width;
            f.height = height;
            f.exists = kind == DG_USER_OPEN;
            f.writable = kind == DG_USER_SAVE;
            let fname_str = String::from_utf8_lossy(name_bytes);
            let p = format!("C:\\Director64Files\\{id}\\{fname_str}");
            write_c_buf(&mut st.path, p.as_bytes());
            st.done = true;
            st.success = true;
            st.request.kind = 0;
            true
        })
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dg_user_cancel(id: u32) -> bool {
    with_state(|st| {
        if st.request.kind == 0 || id != st.request.id {
            return false;
        }
        st.cancelled = true;
        st.done = true;
        st.success = false;
        st.path[0] = 0;
        st.request.kind = 0;
        true
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn dg_user_complete(id: u32, success: bool) -> bool {
    with_state(|st| {
        if id != st.request.id
            || (st.request.kind != DG_USER_EXPORT && st.request.kind != DG_USER_PRINT)
        {
            return false;
        }
        st.done = true;
        st.success = success;
        st.request.kind = 0;
        true
    })
}

unsafe extern "C" fn user_wait_step(r: *mut lv_runtime_t, f: *mut lv_frame_t) -> lv_flow_t {
    unsafe {
        let (done, success, cancelled, path) = with_state(|st| {
            let res = (st.done, st.success, st.cancelled, st.path);
            if st.done {
                st.owner = 0;
            }
            res
        });
        if !done {
            return LV_YIELD;
        }
        let locals = core::slice::from_raw_parts((*f).locals, 3);
        let completion = lv_integer(r, locals[1]);
        let arg2 = lv_integer(r, locals[2]);
        if completion != 0 {
            (*r).result = lv_num(if success { 0.0 } else { -37.0 });
        } else if cancelled {
            (*r).result = if arg2 != 0 {
                lv_num(0.0)
            } else {
                lv_text(r, c"".as_ptr(), false)
            };
        } else {
            (*r).result = lv_text(r, path.as_ptr(), false);
        }
        let d = (*r).context as *mut dg_runtime_t;
        if dg_p_modern(&(*d).profile) && completion != 0 && arg2 > 1 {
            let index = (arg2 - 2) as usize;
            if index < 4 {
                (*d).files[index].status = if success { 0 } else { -37 };
            }
        }
        LV_RETURN
    }
}

struct SyncHandler(lv_handler_t);
unsafe impl Sync for SyncHandler {}
struct SyncMovie(lv_movie_t);
unsafe impl Sync for SyncMovie {}

static USER_WAIT_HANDLER: SyncHandler = SyncHandler(lv_handler_t {
    name: c"wait".as_ptr(),
    member: 0,
    cast: core::ptr::null(),
    kind: c"MovieScript".as_ptr(),
    arguments: 3,
    locals: 3,
    entry: 0,
    step: Some(user_wait_step),
    local_names: core::ptr::null(),
    property_count: 0,
    property_names: core::ptr::null(),
    code: core::ptr::null(),
    code_size: 0,
});

static USER_WAIT_MOVIE: SyncMovie = SyncMovie(lv_movie_t {
    name: c"<player file dialog>".as_ptr(),
    count: 1,
    handlers: &USER_WAIT_HANDLER.0,
    names: core::ptr::null(),
    doubles: core::ptr::null(),
    handler_order: core::ptr::null(),
    handler_buckets: core::ptr::null(),
    bucket_count: 0,
});

unsafe fn user_wait(d: *mut dg_runtime_t, completion: bool, numeric_cancel: bool) -> bool {
    unsafe {
        let req_id = with_state(|st| st.request.id);
        let args = [
            lv_num(f64::from(req_id)),
            lv_num(if completion { 1.0 } else { 0.0 }),
            lv_num(if numeric_cancel { 1.0 } else { 0.0 }),
        ];
        lv_start((*d).values, &USER_WAIT_MOVIE.0, c"wait".as_ptr(), 0, 3, args.as_ptr())
    }
}

unsafe fn user_new(
    d: *mut dg_runtime_t,
    kind: u32,
    title: &[u8],
    name: &[u8],
    filter: &[u8],
) -> Option<usize> {
    unsafe {
        let res = with_state(|st| {
            if st.request.kind != 0 || st.owner != 0 {
                return Err(c"a player file operation is already active".as_ptr());
            }
            let mut slot: Option<usize> = None;
            for i in 0..USER_FILE_SLOTS {
                if st.files[i].refs == 0
                    && (slot.is_none() || st.files[i].id < st.files[slot.unwrap()].id)
                {
                    slot = Some(i);
                }
            }
            let Some(idx) = slot else {
                return Err(c"player file handle capacity exceeded".as_ptr());
            };
            st.files[idx].clear();
            st.serial += 1;
            if st.serial >= 1_000_000_000 {
                st.serial = 1;
            }
            let id = st.serial;
            st.files[idx].id = id;
            st.request = UserState::zeroed_req();
            st.request.id = id;
            st.request.kind = kind;
            write_c_buf(&mut st.request.title, title);
            write_c_buf(&mut st.request.name, name);
            write_c_buf(&mut st.request.filter, filter);
            st.owner = d as usize;
            st.done = false;
            st.cancelled = false;
            st.success = false;
            st.path[0] = 0;
            Ok(idx)
        });
        match res {
            Ok(idx) => Some(idx),
            Err(msg) => {
                lv_fail((*d).values, msg);
                None
            }
        }
    }
}

fn user_export_in_state(st: &mut UserState, d: *mut dg_runtime_t, idx: usize, kind: u32, title: &[u8]) {
    st.request = UserState::zeroed_req();
    st.request.id = st.files[idx].id;
    st.request.kind = kind;
    st.request.data = if st.files[idx].data.is_empty() {
        core::ptr::null()
    } else {
        st.files[idx].data.as_ptr()
    };
    st.request.size = st.files[idx].data.len() as u32;
    write_c_buf(&mut st.request.title, title);
    let nb = unsafe { cstr_bytes(st.files[idx].name.as_ptr()) }.to_vec();
    write_c_buf(&mut st.request.name, &nb);
    st.owner = d as usize;
    st.done = false;
    st.cancelled = false;
    st.success = false;
}

unsafe fn user_file_io(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
    a: *const lv_t,
    out: *mut lv_t,
    yield_flag: *mut bool,
) -> bool {
    unsafe {
        let r = (*d).values;
        if argc == 0 {
            return false;
        }
        let args = core::slice::from_raw_parts(a, argc as usize);
        if lv_type(args[0]) != LV_FILE {
            return false;
        }
        let fid = lv_id(args[0]);
        if !(0..4).contains(&fid) {
            return false;
        }
        let fidx = fid as usize;
        let f = &mut (*d).files[fidx];
        if !f.used {
            return false;
        }
        if cstr_eq_ci(name, b"setfiltermask") {
            let mask = if argc > 1 { cstr_bytes(lv_cstr(r, args[1])) } else { b"" };
            with_state(|st| write_c_buf(&mut st.filter, mask));
            return true;
        }
        if cstr_eq_ci(name, b"displayopen") || cstr_eq_ci(name, b"displaysave") {
            let save = cstr_eq_ci(name, b"displaysave");
            let title = if save && argc > 1 {
                cstr_bytes(lv_cstr(r, args[1]))
            } else {
                b"Open file"
            };
            let suggest = if save && argc > 2 {
                cstr_bytes(lv_cstr(r, args[2]))
            } else {
                b""
            };
            let filt = with_state(|st| cstr_bytes(st.filter.as_ptr()).to_vec());
            if user_new(
                d,
                if save { DG_USER_SAVE } else { DG_USER_OPEN },
                title,
                suggest,
                &filt,
            )
            .is_some()
                && user_wait(d, false, true)
            {
                *yield_flag = true;
            }
            return true;
        }
        let create = cstr_eq_ci(name, b"createfile");
        let open = cstr_eq_ci(name, b"openfile");
        if create || open {
            let found = if argc > 1 {
                let pb = cstr_bytes(lv_cstr(r, args[1]));
                with_state(|st| st.find_by_path(pb))
            } else {
                None
            };
            if let Some(idx) = found {
                let is_write = create || argc < 3 || lv_integer(r, args[2]) != 1;
                let (file_id, exists, writable, size) = with_state(|st| {
                    if f.external {
                        if let Some(old) = st.find_by_id(f.file) {
                            st.files[old].refs = st.files[old].refs.saturating_sub(1);
                        }
                    }
                    let uf = &mut st.files[idx];
                    uf.refs += 1;
                    if create && uf.writable {
                        uf.data.clear();
                        uf.exists = true;
                    }
                    (uf.id, uf.exists, uf.writable, uf.data.len() as u32)
                });
                f.external = true;
                f.file = file_id;
                write_c_buf(&mut (*d).file_names[fidx], cstr_bytes(lv_cstr(r, args[1])));
                f.position = 0;
                f.dirty = false;
                f.write = is_write;
                f.opened = !create && exists;
                f.length = size;
                f.status = if exists && (!create || writable) { 0 } else { -37 };
                *out = lv_num(f64::from(f.status));
                return true;
            }
            if f.external {
                with_state(|st| {
                    if let Some(old) = st.find_by_id(f.file) {
                        st.files[old].refs = st.files[old].refs.saturating_sub(1);
                    }
                });
                f.external = false;
            }
        }
        if !f.external {
            return false;
        }
        let Some(idx) = with_state(|st| st.find_by_id(f.file)) else {
            lv_fail(r, c"expired player file handle".as_ptr());
            return true;
        };
        if cstr_eq_ci(name, b"closefile") || cstr_eq_ci(name, b"dispose") {
            let dirty = f.dirty;
            f.dirty = false;
            f.opened = false;
            f.external = false;
            if cstr_eq_ci(name, b"dispose") {
                f.used = false;
            }
            *out = lv_num(f64::from(f.status));
            let export_id = with_state(|st| {
                st.files[idx].refs = st.files[idx].refs.saturating_sub(1);
                if dirty && st.files[idx].writable {
                    user_export_in_state(st, d, idx, DG_USER_EXPORT, b"Save file");
                    Some(st.request.id)
                } else {
                    None
                }
            });
            if let Some(req_id) = export_id {
                let wargs = [
                    lv_num(f64::from(req_id)),
                    lv_num(1.0),
                    lv_num(f64::from(fid + 2)),
                ];
                if lv_start(r, &USER_WAIT_MOVIE.0, c"wait".as_ptr(), 0, 3, wargs.as_ptr()) {
                    *yield_flag = true;
                }
            }
            return true;
        }
        if cstr_eq_ci(name, b"status") {
            *out = lv_num(f64::from(f.status));
            return true;
        }
        if cstr_eq_ci(name, b"getlength") {
            let sz = with_state(|st| st.files[idx].data.len() as u32);
            *out = lv_num(f64::from(sz));
            return true;
        }
        if cstr_eq_ci(name, b"getposition") {
            *out = lv_num(f64::from(f.position));
            return true;
        }
        if cstr_eq_ci(name, b"setposition") {
            let pos = if argc > 1 { lv_integer(r, args[1]) } else { -1 };
            let sz = with_state(|st| st.files[idx].data.len());
            if pos < 0 || (pos as usize) > sz {
                f.status = -37;
            } else {
                f.position = pos as u32;
            }
            *out = lv_num(f64::from(f.status));
            return true;
        }
        if cstr_eq_ci(name, b"writestring") {
            let (s_ptr, n) = if argc > 1 {
                (lv_cstr(r, args[1]) as *const u8, lv_byte_count(r, args[1]) as usize)
            } else {
                (core::ptr::null(), 0)
            };
            let ok = with_state(|st| {
                if !st.files[idx].writable
                    || !f.opened
                    || !f.write
                    || n > USER_FILE_LIMIT.saturating_sub(f.position as usize)
                {
                    return false;
                }
                let end = (f.position as usize) + n;
                let mut used = end as u64;
                for (i, uf) in st.files.iter().enumerate() {
                    used += u64::from(uf.width) * u64::from(uf.height) * 4;
                    if i != idx {
                        used += uf.data.len() as u64;
                    }
                }
                if used > USER_MEMORY_LIMIT {
                    return false;
                }
                let uf = &mut st.files[idx];
                if end > uf.data.len() {
                    uf.data.resize(end, 0);
                }
                if n != 0 && !s_ptr.is_null() {
                    let src = core::slice::from_raw_parts(s_ptr, n);
                    uf.data[f.position as usize..end].copy_from_slice(src);
                }
                f.position = end as u32;
                f.length = uf.data.len() as u32;
                f.dirty = true;
                true
            });
            if !ok {
                f.status = -37;
                *out = lv_num(-37.0);
            } else {
                *out = lv_num(0.0);
            }
            return true;
        }
        if cstr_eq_ci(name, b"filename") {
            let nm = with_state(|st| st.files[idx].name);
            *out = lv_text(r, nm.as_ptr(), false);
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
        if cstr_eq_ci(name, b"readtoken") {
            let skip_s = if argc > 1 { cstr_bytes(lv_cstr(r, args[1])) } else { b"" };
            let break_s = if argc > 2 { cstr_bytes(lv_cstr(r, args[2])) } else { b"" };
            let tok = with_state(|st| {
                let data = &st.files[idx].data;
                if !f.opened || (f.position as usize) >= data.len() {
                    return None;
                }
                let mut pos = f.position as usize;
                while pos < data.len() && !skip_s.is_empty() && skip_s.contains(&data[pos]) {
                    pos += 1;
                }
                let begin = pos;
                while pos < data.len() && (break_s.is_empty() || !break_s.contains(&data[pos])) {
                    pos += 1;
                }
                if pos < data.len() && skip_s.is_empty() {
                    pos += 1;
                }
                f.position = pos as u32;
                Some(data[begin..pos].to_vec())
            });
            *out = match tok {
                None => lv_text(r, c"".as_ptr(), false),
                Some(buf) => lv_bytes(r, buf.as_ptr() as *const core::ffi::c_void, buf.len() as u32),
            };
            return true;
        }
        if cstr_eq_ci(name, b"readfile")
            || cstr_eq_ci(name, b"readline")
            || cstr_eq_ci(name, b"readword")
            || cstr_eq_ci(name, b"readchar")
        {
            let is_char = cstr_eq_ci(name, b"readchar");
            let is_file = cstr_eq_ci(name, b"readfile");
            let is_word = cstr_eq_ci(name, b"readword");
            let res = with_state(|st| {
                let uf = &st.files[idx];
                let begin = f.position as usize;
                let mut end = begin;
                if f.opened {
                    while end < uf.data.len() {
                        let c = uf.data[end];
                        if is_char {
                            end += 1;
                            break;
                        }
                        if !is_file && (c == b'\r' || c == b'\n' || (is_word && c == b' ')) {
                            break;
                        }
                        end += 1;
                    }
                }
                let n = end - begin;
                if n >= f.data.len() {
                    return Err(());
                }
                for k in 0..n {
                    f.data[k] = uf.data[begin + k] as c_char;
                }
                f.data[n] = 0;
                f.position = end as u32;
                if !is_char && !is_file && (f.position as usize) < uf.data.len() {
                    if uf.data[f.position as usize] == b'\r' {
                        f.position += 1;
                    }
                    if (f.position as usize) < uf.data.len()
                        && (uf.data[f.position as usize] == b'\n'
                            || uf.data[f.position as usize] == b' ')
                    {
                        f.position += 1;
                    }
                }
                let fname = cstr_bytes(uf.name.as_ptr());
                let car = fname.len() >= 4
                    && fname[fname.len() - 4..].eq_ignore_ascii_case(b".car");
                let has_nul = uf.data[begin..end].contains(&0);
                let as_text = car && uf.width == 0 && uf.height == 0 && !is_char && !has_nul;
                Ok((n, as_text))
            });
            match res {
                Err(()) => {
                    lv_script_fail(
                        r,
                        c"selected file text exceeds FileIO string capacity".as_ptr(),
                    );
                }
                Ok((n, as_text)) => {
                    *out = if as_text {
                        lv_text(r, f.data.as_ptr(), false)
                    } else {
                        lv_bytes(r, f.data.as_ptr() as *const core::ffi::c_void, n as u32)
                    };
                }
            }
            return true;
        }
        false
    }
}

fn user_bitmap_in_state(
    st: &mut UserState,
    idx: usize,
    pixels: &[u32],
    width: u32,
    height: u32,
) -> bool {
    let stride = (u64::from(width) * 3 + 3) & !3;
    let size = 54 + stride * u64::from(height);
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || size > USER_FILE_LIMIT as u64
    {
        return false;
    }
    let mut retained = size;
    for (i, f) in st.files.iter().enumerate() {
        retained += u64::from(f.width) * u64::from(f.height) * 4;
        if i != idx {
            retained += f.data.len() as u64;
        }
    }
    for i in 0..USER_FILE_SLOTS {
        if retained <= USER_MEMORY_LIMIT {
            break;
        }
        if i == idx || st.files[i].refs != 0 {
            continue;
        }
        retained -= st.files[i].memory_bytes();
        st.files[i].clear();
    }
    if retained > USER_MEMORY_LIMIT {
        return false;
    }
    let mut data = vec![0u8; size as usize];
    data[0] = b'B';
    data[1] = b'M';
    data[2..6].copy_from_slice(&(size as u32).to_le_bytes());
    data[10..14].copy_from_slice(&54u32.to_le_bytes());
    data[14..18].copy_from_slice(&40u32.to_le_bytes());
    data[18..22].copy_from_slice(&width.to_le_bytes());
    data[22..26].copy_from_slice(&height.to_le_bytes());
    data[26..28].copy_from_slice(&1u16.to_le_bytes());
    data[28..30].copy_from_slice(&24u16.to_le_bytes());
    data[34..38].copy_from_slice(&((stride * u64::from(height)) as u32).to_le_bytes());
    for y in 0..height as usize {
        for x in 0..width as usize {
            let p = pixels[y * (width as usize) + x];
            let alpha = p >> 24;
            let row = (height as usize - 1 - y) * (stride as usize);
            let off = 54 + row + 3 * x;
            for c in 0..3usize {
                let ch = (p >> (8 * c)) & 255;
                data[off + 2 - c] = ((ch * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
            }
        }
    }
    st.files[idx].data = data;
    st.files[idx].exists = true;
    true
}

unsafe fn document_values(d: *mut dg_runtime_t, value: lv_t, out: &mut [i32; 4]) -> bool {
    unsafe {
        let r = (*d).values;
        if lv_type(value) != LV_LIST || lv_count(r, value) != 4 {
            lv_script_fail(r, c"document rectangle required".as_ptr());
            return false;
        }
        for i in 0..4usize {
            let v = lv_integer(r, lv_at(r, value, (i + 1) as u32));
            if !(-65535..=65535).contains(&v) {
                lv_script_fail(r, c"document rectangle exceeds bounds".as_ptr());
                return false;
            }
            out[i] = v;
        }
        true
    }
}

unsafe fn user_rect(d: *mut dg_runtime_t, value: lv_t, out: &mut [i32; 4]) -> bool {
    unsafe {
        if !document_values(d, value, out) {
            return false;
        }
        if out[2] < out[0] || out[3] < out[1] {
            lv_script_fail((*d).values, c"invalid document rectangle".as_ptr());
            return false;
        }
        true
    }
}

unsafe fn user_print_blit(
    st: &mut UserState,
    image: &dg_pixel_image_t,
    src: [i32; 4],
    dst: [i32; 4],
) {
    let w = dst[2] - dst[0];
    let h = dst[3] - dst[1];
    if w <= 0 || h <= 0 || image.pixels.is_null() {
        return;
    }
    let first_x = dst[0].max(-st.print_margin[0]);
    let first_y = dst[1].max(-st.print_margin[1]);
    let last_x = dst[2].min(st.print_width - st.print_margin[0]);
    let last_y = dst[3].min(st.print_height - st.print_margin[1]);
    let img_px = unsafe {
        core::slice::from_raw_parts(image.pixels, (image.width as usize) * (image.height as usize))
    };
    for y in first_y..last_y {
        for x in first_x..last_x {
            let px = x + st.print_margin[0];
            let py = y + st.print_margin[1];
            let sx = src[0] + ((i64::from(x - dst[0]) * i64::from(src[2] - src[0])) / i64::from(w)) as i32;
            let sy = src[1] + ((i64::from(y - dst[1]) * i64::from(src[3] - src[1])) / i64::from(h)) as i32;
            if px < 0
                || py < 0
                || px >= st.print_width
                || py >= st.print_height
                || sx < 0
                || sy < 0
                || (sx as u32) >= image.width
                || (sy as u32) >= image.height
            {
                continue;
            }
            let p = img_px[(sy as usize) * (image.width as usize) + (sx as usize)];
            let dst_idx = (py as usize) * (st.print_width as usize) + (px as usize);
            let old = st.print_pixels[dst_idx];
            let alpha = p >> 24;
            let mut blend = 0xff00_0000u32;
            for c in 0..3u32 {
                let pc = (p >> (8 * c)) & 255;
                let oc = (old >> (8 * c)) & 255;
                blend |= ((pc * alpha + oc * (255 - alpha) + 127) / 255) << (8 * c);
            }
            st.print_pixels[dst_idx] = blend;
        }
    }
}

unsafe fn user_print_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
    a: *const lv_t,
    out: *mut lv_t,
    yield_flag: *mut bool,
) -> bool {
    unsafe {
        let r = (*d).values;
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if cstr_eq_ci(name, b"xtra")
            && argc == 1
            && (lv_type(args[0]) == crate::c_abi::LV_STRING
                || lv_type(args[0]) == crate::c_abi::LV_SYMBOL)
            && cstr_eq_ci(lv_cstr(r, args[0]), b"printomatic")
        {
            *out = lv_make(LV_XTRA, 6);
            return true;
        }
        if argc == 0 || lv_type(args[0]) != LV_XTRA || lv_id(args[0]) != 6 {
            return false;
        }
        if cstr_eq_ci(name, b"new") {
            let busy = with_state(|st| st.request.kind != 0 || st.owner != 0);
            if busy {
                lv_script_fail(r, c"a document operation is already active".as_ptr());
                return true;
            }
            with_state(|st| {
                st.print_pixels = vec![u32::MAX; 595 * 842];
                st.print_owner = d as usize;
                st.print_width = 595;
                st.print_height = 842;
                write_c_buf(&mut st.print_name, b"Document.bmp");
                st.print_margin = [0; 4];
                st.print_frame = [0, 0, 595, 842];
                st.print_reset_layout();
            });
            *out = args[0];
            return true;
        }
        if cstr_eq_ci(name, b"register") {
            *out = lv_num(0.0);
            return true;
        }
        if cstr_eq_ci(name, b"getversion") {
            *out = lv_text(r, c"Director64 portable printing".as_ptr(), false);
            return true;
        }
        let open_for_d = with_state(|st| !st.print_pixels.is_empty() && st.print_owner == d as usize);
        if !open_for_d {
            lv_script_fail(r, c"print document is not open".as_ptr());
            return true;
        }
        if cstr_eq_ci(name, b"reset") {
            with_state(|st| {
                st.print_width = 595;
                st.print_height = 842;
                st.print_margin = [0; 4];
                st.print_frame = [0, 0, 595, 842];
                st.print_reset_layout();
                st.print_pixels.fill(u32::MAX);
            });
            return true;
        }
        if cstr_eq_ci(name, b"getlandscapemode") {
            let v = with_state(|st| if st.print_width > st.print_height { 1.0 } else { 0.0 });
            *out = lv_num(v);
            return true;
        }
        if cstr_eq_ci(name, b"setlandscapemode") && argc == 2 {
            let landscape = lv_truth(r, args[1]);
            with_state(|st| {
                st.print_width = if landscape { 842 } else { 595 };
                st.print_height = if landscape { 595 } else { 842 };
                st.print_frame = [0, 0, st.print_width, st.print_height];
            });
            return true;
        }
        if cstr_eq_ci(name, b"setdocumentname") && argc == 2 {
            let utf8 = lv_text_utf8(r, args[1]);
            let nb = cstr_bytes(lv_cstr(r, utf8));
            let trimmed = &nb[..nb.len().min(120)];
            let mut full = Vec::with_capacity(trimmed.len() + 4);
            full.extend_from_slice(trimmed);
            full.extend_from_slice(b".bmp");
            with_state(|st| write_c_buf(&mut st.print_name, &full));
            return true;
        }
        if cstr_eq_ci(name, b"setprogressloc") {
            return true;
        }
        if cstr_eq_ci(name, b"dojobsetup") || cstr_eq_ci(name, b"dopagesetup") {
            *out = lv_num(1.0);
            return true;
        }
        if cstr_eq_ci(name, b"setprintablemargins") {
            with_state(|st| st.print_margin = [20, 20, 20, 20]);
            return true;
        }
        if cstr_eq_ci(name, b"setmargins") && argc == 2 {
            // PrintOMatic uses a rect to carry four independent distances
            // from the paper edges. Opposite margins have no ordering.
            let mut margins = [0i32; 4];
            if !document_values(d, args[1], &mut margins) {
                return false;
            }
            with_state(|st| st.print_margin = margins);
            return true;
        }
        if cstr_eq_ci(name, b"getmargins") {
            let m = with_state(|st| st.print_margin);
            *out = lv_rect(
                r,
                f64::from(m[0]),
                f64::from(m[1]),
                f64::from(m[2]),
                f64::from(m[3]),
            );
            return true;
        }
        if cstr_eq_ci(name, b"getpaperwidth") {
            let w = with_state(|st| st.print_width);
            *out = lv_num(f64::from(w));
            return true;
        }
        if cstr_eq_ci(name, b"getpaperheight") {
            let h = with_state(|st| st.print_height);
            *out = lv_num(f64::from(h));
            return true;
        }
        if cstr_eq_ci(name, b"settextfont")
            || cstr_eq_ci(name, b"settextsize")
            || cstr_eq_ci(name, b"settextstyle")
            || cstr_eq_ci(name, b"settextjust")
            || cstr_eq_ci(name, b"setlineweight")
        {
            return true;
        }
        if cstr_eq_ci(name, b"settextlinespacing") && argc >= 2 {
            let sp = lv_integer(r, args[1]);
            with_state(|st| {
                st.print_line_spacing = if (4..=400).contains(&sp) { sp } else { 14 };
            });
            return true;
        }
        if cstr_eq_ci(name, b"getinsertionpoint") {
            let (pg, cx, cy) = with_state(|st| (st.print_page, st.print_cursor_x, st.print_cursor_y));
            let mut pos = [0 as c_char; 64];
            let s = format!("{pg}, {cx}, {cy}");
            write_c_buf(&mut pos, s.as_bytes());
            *out = lv_text(r, pos.as_ptr(), false);
            return true;
        }
        if cstr_eq_ci(name, b"drawtext") && argc >= 3 {
            return true;
        }
        if cstr_eq_ci(name, b"newpage") {
            with_state(|st| {
                st.print_pixels.fill(u32::MAX);
                st.print_page += 1;
                st.print_frame_count = 0;
                st.print_cur_frame = 0;
                st.print_cursor_x = 0;
                st.print_cursor_y = 0;
            });
            return true;
        }
        if cstr_eq_ci(name, b"getpagewidth") {
            let pw = with_state(|st| st.print_width - st.print_margin[0] - st.print_margin[2]);
            *out = lv_num(f64::from(pw));
            return true;
        }
        if cstr_eq_ci(name, b"getpageheight") {
            let ph = with_state(|st| st.print_height - st.print_margin[1] - st.print_margin[3]);
            *out = lv_num(f64::from(ph));
            return true;
        }
        if cstr_eq_ci(name, b"newframe") && argc >= 2 {
            let mut rect = [0i32; 4];
            if !user_rect(d, args[1], &mut rect) {
                return true;
            }
            let linked = argc >= 3 && lv_truth(r, args[2]);
            with_state(|st| {
                if !linked || st.print_frame_count == 0 {
                    st.print_frame_count = 1;
                    st.print_cur_frame = 0;
                    st.print_frames[0] = rect;
                    st.print_frame = rect;
                    st.print_cursor_x = rect[0];
                    st.print_cursor_y = rect[1];
                } else if st.print_frame_count < 8 {
                    let c = st.print_frame_count;
                    st.print_frames[c] = rect;
                    st.print_frame_count += 1;
                }
            });
            return true;
        }
        if cstr_eq_ci(name, b"drawstagepicture") && argc == 3 {
            let mut dst = [0i32; 4];
            let mut src = [0i32; 4];
            if !user_rect(d, args[1], &mut dst) || !user_rect(d, args[2], &mut src) {
                return true;
            }
            let im = dg_imaging_read(d, 0);
            if !im.is_null() {
                with_state(|st| user_print_blit(st, &(*im).image, src, dst));
            }
            return true;
        }
        if cstr_eq_ci(name, b"drawpicture") && argc == 3 && lv_type(args[1]) == LV_MEMBER {
            let mut dst = [0i32; 4];
            if !user_rect(d, args[2], &mut dst) {
                return true;
            }
            let im = dg_imaging_read(d, lv_id(args[1]) as u32);
            if !im.is_null() {
                let src = [0, 0, (*im).image.width as i32, (*im).image.height as i32];
                with_state(|st| user_print_blit(st, &(*im).image, src, dst));
            }
            return true;
        }
        if cstr_eq_ci(name, b"append") && argc >= 2 {
            if lv_type(args[1]) == LV_MEMBER {
                let im = dg_imaging_read(d, lv_id(args[1]) as u32);
                if !im.is_null() {
                    with_state(|st| {
                        let mut dst = st.print_frame;
                        let avail_w = dst[2] - dst[0];
                        let avail_h = dst[3] - dst[1];
                        let w = (*im).image.width;
                        let h = (*im).image.height;
                        if w != 0 && h != 0 && avail_w > 0 && avail_h > 0 {
                            let scale = 1.0f64.min(
                                (f64::from(avail_w) / f64::from(w))
                                    .min(f64::from(avail_h) / f64::from(h)),
                            );
                            let draw_h = (f64::from(h) * scale) as i32;
                            dst[1] = st.print_cursor_y.max(dst[1]);
                            dst[2] = dst[0] + (f64::from(w) * scale) as i32;
                            dst[3] = dst[1] + draw_h;
                            user_print_blit(st, &(*im).image, [0, 0, w as i32, h as i32], dst);
                            st.print_advance(draw_h);
                        }
                    });
                }
                return true;
            }
            let utf8 = lv_text_utf8(r, args[1]);
            let text = cstr_bytes(lv_cstr(r, utf8));
            with_state(|st| {
                let mut lines = 0i32;
                let mut col = 0i32;
                let frame_w = st.print_frame[2] - st.print_frame[0];
                let cols_per_line = if frame_w > 24 { frame_w / 6 } else { 40 };
                let mut i = 0usize;
                while i < text.len() {
                    let b = text[i];
                    if b == b'\r' || b == b'\n' {
                        if b == b'\r' && i + 1 < text.len() && text[i + 1] == b'\n' {
                            i += 1;
                        }
                        lines += 1;
                        col = 0;
                    } else {
                        col += 1;
                        if col >= cols_per_line {
                            lines += 1;
                            col = 0;
                        }
                    }
                    i += 1;
                }
                if lines == 0 && !text.is_empty() {
                    lines = 1;
                }
                for _ in 0..lines {
                    let sp = st.print_line_spacing;
                    st.print_advance(sp);
                }
            });
            return true;
        }
        if cstr_eq_ci(name, b"drawline") && argc == 3 {
            if lv_count(r, args[1]) != 2 || lv_count(r, args[2]) != 2 {
                lv_script_fail(r, c"print line points required".as_ptr());
                return true;
            }
            let margin = with_state(|st| st.print_margin);
            let mut pts = [0i32; 4];
            for i in 0..4usize {
                let coord = lv_integer(r, lv_at(r, args[1 + i / 2], (1 + i % 2) as u32));
                if !(-65535..=65535).contains(&coord) {
                    lv_script_fail(r, c"print line exceeds bounds".as_ptr());
                    return true;
                }
                pts[i] = coord + margin[i % 2];
            }
            with_state(|st| {
                let (mut x, mut y, x1, y1) = (pts[0], pts[1], pts[2], pts[3]);
                let dx = (x1 - x).abs();
                let dy = -(y1 - y).abs();
                let sx = if x < x1 { 1 } else { -1 };
                let sy = if y < y1 { 1 } else { -1 };
                let mut err = dx + dy;
                loop {
                    if x >= 0 && y >= 0 && x < st.print_width && y < st.print_height {
                        let off = (y as usize) * (st.print_width as usize) + (x as usize);
                        st.print_pixels[off] = 0xff00_0000;
                    }
                    if x == x1 && y == y1 {
                        break;
                    }
                    let e = 2 * err;
                    if e >= dy {
                        err += dy;
                        x += sx;
                    }
                    if e <= dx {
                        err += dx;
                        y += sy;
                    }
                }
            });
            return true;
        }
        if cstr_eq_ci(name, b"print") || cstr_eq_ci(name, b"printpreview") {
            let pname = with_state(|st| cstr_bytes(st.print_name.as_ptr()).to_vec());
            let Some(idx) = user_new(d, DG_USER_PRINT, b"Print document", &pname, b"") else {
                return true;
            };
            let is_preview = cstr_eq_ci(name, b"printpreview");
            let step_res = with_state(|st| {
                let mut tmp = [0 as c_char; 128];
                if !validate_user_name(&mut tmp, &pname) {
                    return Err(true); // script_fail
                }
                st.files[idx].name = tmp;
                let w = st.print_width as u32;
                let h = st.print_height as u32;
                let px = core::mem::take(&mut st.print_pixels);
                let ok = user_bitmap_in_state(st, idx, &px, w, h);
                st.print_pixels = px;
                if !ok {
                    return Err(false); // hard fail
                }
                let title: &[u8] = if is_preview {
                    b"Print preview"
                } else {
                    b"Print document"
                };
                user_export_in_state(st, d, idx, DG_USER_PRINT, title);
                Ok(())
            });
            match step_res {
                Err(true) => lv_script_fail(r, c"invalid print document name".as_ptr()),
                Err(false) => lv_fail(r, c"print page encoding failed".as_ptr()),
                Ok(()) => {
                    if user_wait(d, true, false) {
                        *yield_flag = true;
                    }
                }
            }
            return true;
        }
        false
    }
}

unsafe fn user_imaging_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
    a: *const lv_t,
    out: *mut lv_t,
    yield_flag: *mut bool,
) -> bool {
    unsafe {
        let r = (*d).values;
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if cstr_eq_ci(name, b"importfileinto") && argc >= 2 && lv_type(args[0]) == LV_MEMBER {
            let pb = cstr_bytes(lv_cstr(r, args[1]));
            let img_data = with_state(|st| {
                let idx = st.find_by_path(pb)?;
                let uf = &st.files[idx];
                if uf.pixels.is_empty() {
                    return None;
                }
                Some((uf.width, uf.height, uf.pixels.clone()))
            });
            let Some((fw, fh, fpixels)) = img_data else {
                lv_script_fail(r, c"selected picture could not be decoded".as_ptr());
                return true;
            };
            let id = lv_id(args[0]) as u32;
            let original = dg_member(d, id);
            let mut m: *mut dg_member_t = core::ptr::null_mut();
            for i in 0..(*d).dynamic_count as usize {
                if (*d).dynamic_members[i].member.id == id {
                    m = &mut (*d).dynamic_members[i].member;
                }
            }
            if m.is_null() {
                if (*d).dynamic_count >= 32 {
                    lv_fail(r, c"imported cast capacity exceeded".as_ptr());
                    return true;
                }
                let index = (*d).dynamic_count as usize;
                (*d).dynamic_count += 1;
                m = &mut (*d).dynamic_members[index].member;
                if !original.is_null() {
                    *m = *original;
                } else {
                    core::ptr::write_bytes(m, 0, 1);
                    (*m).id = id;
                    (*m).number = (id & 65535) as u16;
                    (*m).cast = dg_id_cast(id) as u16;
                    (*m).name = c"".as_ptr();
                    (*m).text = c"".as_ptr();
                    (*m).asset = c"".as_ptr();
                }
            }
            let im: *mut dg_image_entry_t = dg_imaging_new(d, fw as i32, fh as i32, 32);
            if im.is_null() {
                return true;
            }
            core::ptr::copy_nonoverlapping(
                fpixels.as_ptr(),
                (*im).image.pixels,
                (fw as usize) * (fh as usize),
            );
            let old = dg_imaging_member(d, id);
            if !old.is_null() {
                (*old).member = 0;
            }
            (*im).member = id;
            (*im).image.use_alpha = true;
            dg_imaging_changed(d, im);
            (*m).type_ = 1;
            (*m).width = fw as u16;
            (*m).height = fh as u16;
            (*m).reg_x = (fw / 2) as i16;
            (*m).reg_y = (fh / 2) as i16;
            *out = args[0];
            return true;
        }
        if cstr_eq_ci(name, b"stagetomember") && argc >= 5 {
            let mut rect = [0i32; 4];
            for i in 0..4usize {
                rect[i] = lv_integer(r, args[i]);
            }
            let target_id = if lv_type(args[4]) == LV_MEMBER {
                lv_id(args[4]) as u32
            } else {
                let num = lv_integer(r, args[4]);
                if num <= 0 {
                    *out = lv_num(-1.0);
                    return true;
                }
                let file = if !(*d).movie.is_null() {
                    u32::from((*(*d).movie).id)
                } else {
                    1
                };
                (file << 21) | (1 << 16) | (num as u32 & 65535)
            };
            let stage = dg_imaging_read(d, 0);
            if stage.is_null() {
                *out = lv_num(-1.0);
                return true;
            }
            let im = dg_imaging_copy(d, stage, rect[0], rect[1], rect[2], rect[3]);
            if im.is_null() {
                *out = lv_num(-1.0);
                return true;
            }
            let fw = (*im).image.width;
            let fh = (*im).image.height;
            let original = dg_member(d, target_id);
            let mut m: *mut dg_member_t = core::ptr::null_mut();
            for i in 0..(*d).dynamic_count as usize {
                if (*d).dynamic_members[i].member.id == target_id {
                    m = &mut (*d).dynamic_members[i].member;
                }
            }
            if m.is_null() && (*d).dynamic_count < 32 {
                let index = (*d).dynamic_count as usize;
                (*d).dynamic_count += 1;
                m = &mut (*d).dynamic_members[index].member;
                if !original.is_null() {
                    *m = *original;
                } else {
                    core::ptr::write_bytes(m, 0, 1);
                    (*m).id = target_id;
                    (*m).number = (target_id & 65535) as u16;
                    (*m).cast = dg_id_cast(target_id) as u16;
                    (*m).name = c"".as_ptr();
                    (*m).text = c"".as_ptr();
                    (*m).asset = c"".as_ptr();
                }
            }
            let old = dg_imaging_member(d, target_id);
            if !old.is_null() {
                (*old).member = 0;
            }
            (*im).member = target_id;
            (*im).image.use_alpha = true;
            dg_imaging_changed(d, im);
            if !m.is_null() {
                (*m).type_ = 1;
                (*m).width = fw as u16;
                (*m).height = fh as u16;
                (*m).reg_x = (fw / 2) as i16;
                (*m).reg_y = (fh / 2) as i16;
            }
            *out = lv_num(0.0);
            return true;
        }
        if argc >= 1 && lv_type(args[0]) == LV_XTRA {
            let xid = lv_id(args[0]);
            if xid == 8 && (cstr_eq_ci(name, b"exportjpg") || cstr_eq_ci(name, b"exportpng")) && argc >= 3 {
                let mid = if lv_type(args[1]) == LV_MEMBER {
                    lv_id(args[1]) as u32
                } else {
                    0
                };
                let pb = cstr_bytes(lv_cstr(r, args[2]));
                let im = if mid != 0 { dg_imaging_read(d, mid) } else { core::ptr::null_mut() };
                if im.is_null() || (*im).image.pixels.is_null() {
                    *out = lv_num(-1.0);
                    return true;
                }
                let w = (*im).image.width;
                let h = (*im).image.height;
                let px = core::slice::from_raw_parts((*im).image.pixels, (w as usize) * (h as usize));
                let target_idx = with_state(|st| {
                    let idx = st.find_by_path(pb)?;
                    if st.files[idx].writable { Some(idx) } else { None }
                });
                if let Some(idx) = target_idx {
                    let ok = with_state(|st| {
                        if !user_bitmap_in_state(st, idx, px, w, h) {
                            return false;
                        }
                        user_export_in_state(st, d, idx, DG_USER_EXPORT, b"Save picture");
                        true
                    });
                    if !ok {
                        *out = lv_num(-1.0);
                        return true;
                    }
                    if user_wait(d, true, false) {
                        *yield_flag = true;
                    }
                    *out = lv_num(0.0);
                    return true;
                }
                if let Some(wf) = (*d).platform.write_file {
                    let mut tmp = UserFile::default();
                    let row_stride = ((w as usize) * 3 + 3) & !3;
                    let pixel_bytes = row_stride * (h as usize);
                    if pixel_bytes + 54 <= USER_FILE_LIMIT {
                        let mut bmp = Vec::with_capacity(54 + pixel_bytes);
                        let fsize = (54 + pixel_bytes) as u32;
                        bmp.extend_from_slice(b"BM");
                        bmp.extend_from_slice(&fsize.to_le_bytes());
                        bmp.extend_from_slice(&0u32.to_le_bytes());
                        bmp.extend_from_slice(&54u32.to_le_bytes());
                        bmp.extend_from_slice(&40u32.to_le_bytes());
                        bmp.extend_from_slice(&(w as i32).to_le_bytes());
                        bmp.extend_from_slice(&(h as i32).to_le_bytes());
                        bmp.extend_from_slice(&1u16.to_le_bytes());
                        bmp.extend_from_slice(&24u16.to_le_bytes());
                        bmp.extend_from_slice(&0u32.to_le_bytes());
                        bmp.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
                        bmp.extend_from_slice(&2835i32.to_le_bytes());
                        bmp.extend_from_slice(&2835i32.to_le_bytes());
                        bmp.extend_from_slice(&0u32.to_le_bytes());
                        bmp.extend_from_slice(&0u32.to_le_bytes());
                        for y in (0..h as usize).rev() {
                            for x in 0..w as usize {
                                let p = px[y * (w as usize) + x];
                                bmp.push((p & 0xff) as u8);
                                bmp.push(((p >> 8) & 0xff) as u8);
                                bmp.push(((p >> 16) & 0xff) as u8);
                            }
                            for _ in (w as usize) * 3..row_stride {
                                bmp.push(0);
                            }
                        }
                        tmp.data = bmp;
                        let ok = wf(
                            (*d).context,
                            lv_cstr(r, args[2]),
                            tmp.data.as_ptr() as *const c_char,
                            tmp.data.len() as u32,
                        );
                        *out = lv_num(if ok { 0.0 } else { -1.0 });
                        return true;
                    }
                }
                *out = lv_num(0.0);
                return true;
            }
            if xid == 9 {
                if cstr_eq_ci(name, b"imageloadfrommember") && argc >= 2 {
                    let mid = if lv_type(args[1]) == LV_MEMBER {
                        lv_id(args[1]) as u32
                    } else {
                        0
                    };
                    with_state(|st| st.direct_image_member = mid);
                    *out = lv_num(0.0);
                    return true;
                }
                if cstr_eq_ci(name, b"imagesavetofile") && argc >= 2 {
                    let mid = with_state(|st| st.direct_image_member);
                    let pb = cstr_bytes(lv_cstr(r, args[1]));
                    let im = if mid != 0 { dg_imaging_read(d, mid) } else { core::ptr::null_mut() };
                    if im.is_null() || (*im).image.pixels.is_null() {
                        *out = lv_num(-1.0);
                        return true;
                    }
                    let w = (*im).image.width;
                    let h = (*im).image.height;
                    let px = core::slice::from_raw_parts((*im).image.pixels, (w as usize) * (h as usize));
                    let target_idx = with_state(|st| {
                        let idx = st.find_by_path(pb)?;
                        if st.files[idx].writable { Some(idx) } else { None }
                    });
                    if let Some(idx) = target_idx {
                        let ok = with_state(|st| {
                            if !user_bitmap_in_state(st, idx, px, w, h) {
                                return false;
                            }
                            user_export_in_state(st, d, idx, DG_USER_EXPORT, b"Save picture");
                            true
                        });
                        if ok && user_wait(d, true, false) {
                            *yield_flag = true;
                        }
                    }
                    *out = lv_num(0.0);
                    return true;
                }
                if cstr_eq_ci(name, b"forget") {
                    with_state(|st| st.direct_image_member = 0);
                    *out = lv_num(0.0);
                    return true;
                }
            }
            if xid == 10 {
                if cstr_eq_ci(name, b"setcliprect") && argc >= 2 {
                    let mut clip = [0i32; 4];
                    if user_rect(d, args[1], &mut clip) {
                        with_state(|st| st.paint_clip = clip);
                    }
                    *out = lv_num(0.0);
                    return true;
                }
                if cstr_eq_ci(name, b"paint") && argc >= 5 {
                    let size = lv_integer(r, args[1]).clamp(1, 64);
                    let cr = lv_integer(r, args[2]).clamp(0, 255) as u32;
                    let cg = lv_integer(r, args[3]).clamp(0, 255) as u32;
                    let cb = lv_integer(r, args[4]).clamp(0, 255) as u32;
                    let argb = 0xff00_0000 | (cr << 16) | (cg << 8) | cb;
                    let clip = with_state(|st| st.paint_clip);
                    let mx = (*d).mouse_x;
                    let my = (*d).mouse_y;
                    let sp = &(*d).sprites[10];
                    if sp.value.member != 0 && clip[2] > clip[0] && clip[3] > clip[1] {
                        let im = dg_imaging_read(d, sp.value.member);
                        if !im.is_null() && !(*im).image.pixels.is_null() {
                            let w = (*im).image.width as i32;
                            let h = (*im).image.height as i32;
                            let cx = mx - clip[0];
                            let cy = my - clip[1];
                            let rad = (size / 2).max(1);
                            let r2 = rad * rad;
                            let px = core::slice::from_raw_parts_mut(
                                (*im).image.pixels,
                                (w as usize) * (h as usize),
                            );
                            for dy in -rad..=rad {
                                let py = cy + dy;
                                if py < 0 || py >= h {
                                    continue;
                                }
                                for dx in -rad..=rad {
                                    if dx * dx + dy * dy > r2 {
                                        continue;
                                    }
                                    let px_x = cx + dx;
                                    if px_x >= 0 && px_x < w {
                                        px[(py as usize) * (w as usize) + (px_x as usize)] = argb;
                                    }
                                }
                            }
                            dg_imaging_changed(d, im);
                        }
                    }
                    *out = lv_num(0.0);
                    return true;
                }
            }
        }
        if cstr_eq_ci(name, b"stagetofile") && argc >= 5 {
            let pb = cstr_bytes(lv_cstr(r, args[4]));
            let target_idx = with_state(|st| {
                let idx = st.find_by_path(pb)?;
                if st.files[idx].writable {
                    Some(idx)
                } else {
                    None
                }
            });
            let Some(idx) = target_idx else {
                lv_script_fail(
                    r,
                    c"picture export requires a selected destination".as_ptr(),
                );
                return true;
            };
            let mut rect = [0i32; 4];
            for i in 0..4usize {
                rect[i] = lv_integer(r, args[i]);
            }
            let stage = dg_imaging_read(d, 0);
            if stage.is_null() {
                return true;
            }
            let im = dg_imaging_copy(d, stage, rect[0], rect[1], rect[2], rect[3]);
            if im.is_null() {
                return true;
            }
            let w = (*im).image.width;
            let h = (*im).image.height;
            let px = if (*im).image.pixels.is_null() {
                &[][..]
            } else {
                core::slice::from_raw_parts((*im).image.pixels, (w as usize) * (h as usize))
            };
            let ok = with_state(|st| {
                if !user_bitmap_in_state(st, idx, px, w, h) {
                    return false;
                }
                user_export_in_state(st, d, idx, DG_USER_EXPORT, b"Save picture");
                true
            });
            if !ok {
                lv_script_fail(r, c"picture export exceeds image limits".as_ptr());
                return true;
            }
            if user_wait(d, true, false) {
                *yield_flag = true;
            }
            return true;
        }
        if (cstr_eq_ci(name, b"deletefile") || cstr_eq_ci(name, b"fx_deletefile")) && argc != 0 {
            let pb = cstr_bytes(lv_cstr(r, args[0]));
            if with_state(|st| st.find_by_path(pb).is_some()) {
                *out = lv_num(0.0);
                return true;
            }
        }
        false
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_user_files_call(
    d: *mut dg_runtime_t,
    name: *const c_char,
    argc: u32,
    a: *const lv_t,
    out: *mut lv_t,
    yield_flag: *mut bool,
) -> bool {
    unsafe {
        if dg_p_modern(&(*d).profile) && user_file_io(d, name, argc, a, out, yield_flag) {
            return true;
        }
        let args = if argc == 0 || a.is_null() {
            &[]
        } else {
            core::slice::from_raw_parts(a, argc as usize)
        };
        if dg_p_d10(&(*d).profile) {
            if (cstr_eq_ci(name, b"fileexists") || cstr_eq_ci(name, b"fx_fileexists"))
                && argc != 0
            {
                let base = if lv_type(args[0]) == LV_XTRA { 1 } else { 0 };
                if (argc as usize) > base {
                    let pb = cstr_bytes(lv_cstr((*d).values, args[base]));
                    let found = with_state(|st| st.find_by_path(pb).map(|i| st.files[i].exists));
                    if let Some(exists) = found {
                        let v = if cstr_eq_ci(name, b"fileexists") {
                            if exists { 0.0 } else { -1.0 }
                        } else if exists {
                            1.0
                        } else {
                            0.0
                        };
                        *out = lv_num(v);
                        return true;
                    }
                }
            }
            if user_print_call(d, name, argc, a, out, yield_flag)
                || user_imaging_call(d, name, argc, a, out, yield_flag)
            {
                return true;
            }
            if cstr_eq_ci(name, b"deletefile")
                || cstr_eq_ci(name, b"fx_deletefile")
                || cstr_eq_ci(name, b"renamefile")
                || cstr_eq_ci(name, b"fx_renamefile")
            {
                let base = if argc != 0 && lv_type(args[0]) == LV_XTRA { 1 } else { 0 };
                let rename = cstr_eq_ci(name, b"renamefile") || cstr_eq_ci(name, b"fx_renamefile");
                let need = base + if rename { 2 } else { 1 };
                let mut ok = false;
                if (argc as usize) >= need {
                    let path = lv_cstr((*d).values, args[base]);
                    if rename {
                        if let Some(f) = (*d).platform.rename_file {
                            ok = f((*d).context, path, lv_cstr((*d).values, args[base + 1]));
                        }
                    } else if let Some(f) = (*d).platform.remove_file {
                        ok = f((*d).context, path);
                    }
                }
                *out = lv_num(if ok { 0.0 } else { -1.0 });
                return true;
            }
        }
        if cstr_eq_ci(name, b"filesaveasdialog")
            || cstr_eq_ci(name, b"fx_filesaveasdialog")
            || cstr_eq_ci(name, b"fx_fileopendialog")
            || cstr_eq_ci(name, b"bagetfilename")
        {
            let base = if argc != 0 && lv_type(args[0]) == LV_XTRA { 1 } else { 0 };
            let is_ba = cstr_eq_ci(name, b"bagetfilename");
            let save = if is_ba {
                (argc as usize) > base && cstr_eq_ci(lv_cstr((*d).values, args[base]), b"save")
            } else {
                !cstr_eq_ci(name, b"fx_fileopendialog")
            };
            let title = if is_ba && (argc as usize) > base + 5 {
                cstr_bytes(lv_cstr((*d).values, args[base + 5]))
            } else if save && !is_ba && (argc as usize) > base + 2 {
                cstr_bytes(lv_cstr((*d).values, args[base + 2]))
            } else if save {
                b"Save file"
            } else {
                b"Open file"
            };
            let suggest = if is_ba && (argc as usize) > base + 2 {
                cstr_bytes(lv_cstr((*d).values, args[base + 2]))
            } else if save && !is_ba && (argc as usize) > base + 1 {
                cstr_bytes(lv_cstr((*d).values, args[base + 1]))
            } else {
                b""
            };
            let filt = with_state(|st| cstr_bytes(st.filter.as_ptr()).to_vec());
            if user_new(
                d,
                if save { DG_USER_SAVE } else { DG_USER_OPEN },
                title,
                suggest,
                &filt,
            )
            .is_some()
                && user_wait(d, false, false)
            {
                *yield_flag = true;
            }
            return true;
        }
        false
    }
}
