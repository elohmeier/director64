//! D64P binary package loader and bytecode/scene validator.
//!
//! Replaces `runtime/package/package.c` and its `.inc` sections (`flash.inc`,
//! `vectors.inc`, `transitions.inc`, `rich.inc`, `spacing.inc`, `text_boxes.inc`).

use core::ffi::{c_char, c_void};

use crate::c_abi::{
    DG_PACKAGE_ABI_BYTES, DG_PACKAGE_FORMAT, DG_SPRITES, LB_BINARY, LB_BIN_COUNT, LB_BRANCH,
    LB_CALL, LB_CALL_BUILTIN, LB_CALL_BUILTIN_EXPR, LB_CHUNK, LB_CHUNK_COUNT, LB_CHUNK_DELETE,
    LB_CHUNK_SET, LB_DBL, LB_DECLARE, LB_GET, LB_GLOBAL, LB_INDEX, LB_INVOKE, LB_INVOKE_EXPR,
    LB_INVOKE_LOCAL, LB_INVOKE_LOCAL_EXPR, LB_INVOKE_METHOD, LB_INVOKE_METHOD_EXPR, LB_JUMP,
    LB_LAST_CHUNK, LB_LINE, LB_LIST, LB_LIST_EXTEND, LB_LOCAL, LB_NAME_COUNT, LB_NUM8, LB_NUM32,
    LB_NUMD, LB_REFERENCE, LB_RESULT, LB_RETURN, LB_RETURN_VOID, LB_SELF, LB_SELF_SLOT, LB_SET,
    LB_SET_GLOBAL, LB_SET_INDEX, LB_SET_LOCAL, LB_SET_SELF, LB_SET_SELF_SLOT, LB_SET_THE, LB_SYM,
    LB_TEXT, LB_THE, LB_TRACE, LB_UNARY, LB_UN_COUNT, LB_VOID, LB_YIELD, LV_GLOBALS, LV_LOCALS,
    dg_behavior_t, dg_cast_t, dg_cue_t, dg_delta_t, dg_film_frame_t, dg_film_layer_t,
    dg_film_track_t, dg_flash_action_t, dg_flash_button_t, dg_flash_clip_t, dg_flash_envelope_t,
    dg_flash_export_t, dg_flash_field_t, dg_flash_helper_t, dg_flash_initializer_t,
    dg_flash_sound_event_t, dg_flash_sound_t, dg_frame_t, dg_label_t, dg_link_t,
    dg_member_index_t, dg_member_t, dg_movie_t, dg_package_t, dg_profile_t, dg_spec_t,
    dg_text_extra_t, dg_text_format_t, dg_text_run_t, dg_text_style_t, dg_vector_shape_t,
    lb_symbol_table_t, lv_handler_t, lv_movie_t, lv_name_t,
};
use crate::c_alloc::{c_calloc, c_free, c_malloc, c_realloc};
use crate::c_helpers::{
    cstr_bytes, cstr_eq_ptr, dg_id_file, dg_p_cap_text_box, dg_p_d5, dg_p_d10, dg_p_d85,
    dg_p_extended, dg_p_modern, dg_p_sprite_limit, write_c_buf,
};

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
    failed: bool,
    error: *mut c_char,
    error_size: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8], error: *mut c_char, error_size: usize) -> Self {
        Self {
            data,
            at: 0,
            failed: false,
            error,
            error_size,
        }
    }

    fn fail(&mut self, msg: &str) -> bool {
        if !self.failed && !self.error.is_null() && self.error_size != 0 {
            let buf = unsafe { core::slice::from_raw_parts_mut(self.error, self.error_size) };
            write_c_buf(buf, msg.as_bytes());
        }
        self.failed = true;
        false
    }

    fn need(&mut self, bytes: usize) -> bool {
        if self.failed {
            return false;
        }
        if bytes > self.data.len() - self.at {
            return self.fail(&format!("truncated at byte {}", self.at));
        }
        true
    }

    fn u8(&mut self) -> u8 {
        if !self.need(1) {
            return 0;
        }
        let v = self.data[self.at];
        self.at += 1;
        v
    }

    fn u16(&mut self) -> u16 {
        if !self.need(2) {
            return 0;
        }
        let v = u16::from_le_bytes([self.data[self.at], self.data[self.at + 1]]);
        self.at += 2;
        v
    }

    fn u32(&mut self) -> u32 {
        if !self.need(4) {
            return 0;
        }
        let p = &self.data[self.at..self.at + 4];
        self.at += 4;
        u32::from_le_bytes([p[0], p[1], p[2], p[3]])
    }

    fn f64(&mut self) -> f64 {
        if !self.need(8) {
            return 0.0;
        }
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&self.data[self.at..self.at + 8]);
        self.at += 8;
        f64::from_le_bytes(bytes)
    }

    fn count(&mut self, minimum: usize, limit: u32, what: &str) -> u32 {
        let n = self.u32();
        if self.failed {
            return 0;
        }
        if n > limit || (minimum != 0 && (n as usize) > (self.data.len() - self.at) / minimum) {
            self.fail(&format!("{what} count {n} exceeds the package"));
            return 0;
        }
        n
    }
}

struct Loader<'a> {
    package: *mut dg_package_t,
    reader: Reader<'a>,
    strings: *const c_char,
    strings_length: usize,
    code: *const u8,
    code_length: usize,
}

impl<'a> Loader<'a> {
    unsafe fn allocate<T>(&mut self, count: usize) -> *mut T {
        unsafe {
            let p = &mut *self.package;
            if self.reader.failed {
                return core::ptr::null_mut();
            }
            let count = count.max(1);
            let size = core::mem::size_of::<T>();
            if size != 0 && count > usize::MAX / size {
                self.reader.fail("table too large");
                return core::ptr::null_mut();
            }
            if p.block_count == p.block_capacity {
                let cap = if p.block_capacity != 0 {
                    p.block_capacity * 2
                } else {
                    256
                };
                let blocks = c_realloc(
                    p.blocks as *mut u8,
                    (cap as usize) * core::mem::size_of::<*mut c_void>(),
                ) as *mut *mut c_void;
                if blocks.is_null() {
                    self.reader.fail("out of memory");
                    return core::ptr::null_mut();
                }
                p.blocks = blocks;
                p.block_capacity = cap;
            }
            let block = c_calloc(count, size);
            if block.is_null() {
                self.reader.fail("out of memory");
                return core::ptr::null_mut();
            }
            *p.blocks.add(p.block_count as usize) = block as *mut c_void;
            p.block_count += 1;
            block as *mut T
        }
    }

    unsafe fn string(&mut self) -> *const c_char {
        unsafe {
            let offset = self.reader.u32() as usize;
            if self.reader.failed {
                return c"".as_ptr();
            }
            if offset >= self.strings_length {
                self.reader
                    .fail(&format!("string offset {offset} outside the pool"));
                return c"".as_ptr();
            }
            self.strings.add(offset)
        }
    }

    unsafe fn string_list(&mut self, n: usize) -> *const *const c_char {
        unsafe {
            let list = self.allocate::<*const c_char>(n);
            if list.is_null() {
                return core::ptr::null();
            }
            for i in 0..n {
                *list.add(i) = self.string();
            }
            list as *const *const c_char
        }
    }

    fn profile(&self) -> dg_profile_t {
        unsafe { (*self.package).profile }
    }
}

fn dg_film_track_read(
    track: &dg_film_track_t,
    offset: &mut u32,
    frame: &mut u16,
    state: &mut dg_spec_t,
) -> bool {
    const SIZES: [u32; 14] = [4, 2, 2, 2, 2, 2, 2, 2, 3, 2, 4, 4, 4, 4];
    if track.data.is_null() || *offset > track.size || track.size - *offset < 4 {
        return false;
    }
    let slice = unsafe {
        core::slice::from_raw_parts(track.data.add(*offset as usize), (track.size - *offset) as usize)
    };
    let mask = u16::from_le_bytes([slice[2], slice[3]]);
    if mask == 0 || (mask & 0xc000) != 0 {
        return false;
    }
    let mut bytes = 4u32;
    for i in 0..14usize {
        if (mask & (1u16 << i)) != 0 {
            bytes += SIZES[i];
        }
    }
    if bytes > track.size - *offset {
        return false;
    }
    *frame = u16::from_le_bytes([slice[0], slice[1]]);
    let mut at = 4usize;
    for i in 0..14usize {
        if (mask & (1u16 << i)) == 0 {
            continue;
        }
        let p = &slice[at..];
        match i {
            0 => state.member = u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            1 => state.x = i16::from_le_bytes([p[0], p[1]]),
            2 => state.y = i16::from_le_bytes([p[0], p[1]]),
            3 => state.width = i16::from_le_bytes([p[0], p[1]]),
            4 => state.height = i16::from_le_bytes([p[0], p[1]]),
            5 => {
                state.ink = p[0];
                state.blend = p[1];
            }
            6 => {
                state.type_ = p[0];
                state.flags = p[1];
            }
            7 => {
                state.fore = p[0];
                state.back = p[1];
            }
            8 => {
                state.thickness = p[0];
                state.stretch = p[1];
                state.trails = p[2];
            }
            9 => state.loc_z = i16::from_le_bytes([p[0], p[1]]),
            10 => state.fore_rgb = u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            11 => state.back_rgb = u32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            12 => state.rotation = i32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            13 => state.skew = i32::from_le_bytes([p[0], p[1], p[2], p[3]]),
            _ => {}
        }
        at += SIZES[i] as usize;
    }
    *offset += bytes;
    true
}

unsafe fn verify_code(
    r: &mut Reader<'_>,
    h: &lv_handler_t,
    movie: &lv_movie_t,
    names: u32,
    doubles: u32,
    globals: u32,
) -> bool {
    let size = h.code_size as usize;
    let code = unsafe { core::slice::from_raw_parts(h.code, size) };
    let mut boundary = vec![0u8; size];
    let mut targets = vec![0u16; size];
    let mut target_count: usize = 0;
    let mut ok = true;
    let mut pc: usize = 0;
    let mut last: u32 = 0;

    let be16 = |at: usize| -> u32 { (u32::from(code[at]) << 8) | u32::from(code[at + 1]) };

    while ok && pc < size {
        boundary[pc] = 1;
        let op = u32::from(code[pc]);
        pc += 1;
        last = op;
        let mut name = u32::MAX;
        let mut dbl = u32::MAX;
        let mut local = u32::MAX;
        let mut global = u32::MAX;
        let mut handler = u32::MAX;
        let mut jumps = 0usize;
        let mut jump = [0u32; 2];

        match op {
            LB_VOID | LB_INDEX | LB_RESULT | LB_TRACE | LB_SET_INDEX | LB_RETURN
            | LB_RETURN_VOID => {}
            LB_NUM8 | LB_LIST_EXTEND => {
                if pc + 1 > size { ok = false; } else { pc += 1; }
            }
            LB_NUM32 => {
                if pc + 4 > size { ok = false; } else { pc += 4; }
            }
            LB_LINE | LB_LIST => {
                if pc + 2 > size { ok = false; } else { pc += 2; }
            }
            LB_NUMD | LB_DBL => {
                if pc + 2 > size { ok = false; } else { dbl = be16(pc); pc += 2; }
            }
            LB_LOCAL | LB_SET_LOCAL => {
                if pc + 1 > size { ok = false; } else { local = u32::from(code[pc]); pc += 1; }
            }
            LB_GLOBAL | LB_SET_GLOBAL => {
                if pc + 2 > size { ok = false; } else { global = be16(pc); pc += 2; }
            }
            LB_UNARY => {
                if pc + 1 > size { ok = false; } else { ok = u32::from(code[pc]) < LB_UN_COUNT; pc += 1; }
            }
            LB_BINARY => {
                if pc + 1 > size { ok = false; } else { ok = u32::from(code[pc]) < LB_BIN_COUNT; pc += 1; }
            }
            LB_TEXT | LB_SYM | LB_SELF | LB_THE | LB_GET | LB_CHUNK | LB_CHUNK_COUNT
            | LB_CHUNK_SET | LB_CHUNK_DELETE | LB_LAST_CHUNK | LB_REFERENCE | LB_SET_SELF
            | LB_SET_THE | LB_SET | LB_DECLARE => {
                if pc + 2 > size { ok = false; } else { name = be16(pc); pc += 2; }
            }
            LB_CALL | LB_CALL_BUILTIN_EXPR | LB_SELF_SLOT | LB_SET_SELF_SLOT => {
                if pc + 3 > size { ok = false; } else { name = be16(pc); pc += 3; }
            }
            LB_JUMP | LB_YIELD => {
                if pc + 2 > size {
                    ok = false;
                } else {
                    jump[jumps] = be16(pc);
                    jumps += 1;
                    pc += 2;
                }
            }
            LB_BRANCH => {
                if pc + 4 > size {
                    ok = false;
                } else {
                    jump[0] = be16(pc);
                    jump[1] = be16(pc + 2);
                    jumps = 2;
                    pc += 4;
                }
            }
            LB_INVOKE | LB_INVOKE_METHOD | LB_INVOKE_EXPR | LB_INVOKE_METHOD_EXPR
            | LB_CALL_BUILTIN => {
                if pc + 5 > size {
                    ok = false;
                } else {
                    name = be16(pc);
                    jump[0] = be16(pc + 3);
                    jumps = 1;
                    pc += 5;
                }
            }
            LB_INVOKE_LOCAL | LB_INVOKE_LOCAL_EXPR => {
                if pc + 6 > size {
                    ok = false;
                } else {
                    handler = be16(pc);
                    jump[0] = be16(pc + 4);
                    jumps = 1;
                    pc += 6;
                }
            }
            _ => ok = false,
        }
        if !ok {
            break;
        }
        if (name != u32::MAX && name >= names)
            || (dbl != u32::MAX && dbl >= doubles)
            || (local != u32::MAX && local >= h.locals)
            || (global != u32::MAX && global >= globals)
            || (handler != u32::MAX && handler >= movie.count)
        {
            ok = false;
            break;
        }
        for &jtarget in &jump[..jumps] {
            if (jtarget as usize) >= size {
                ok = false;
                break;
            }
            targets[target_count % size] = jtarget as u16;
            target_count += 1;
        }
    }
    ok = ok && pc == size && last >= LB_JUMP && boundary[h.entry as usize] != 0;
    for i in 0..target_count.min(size) {
        if !ok {
            break;
        }
        ok = boundary[targets[i] as usize] != 0;
    }
    if ok {
        true
    } else {
        let hname = String::from_utf8_lossy(unsafe { cstr_bytes(h.name) });
        r.fail(&format!("handler {hname} has malformed bytecode"))
    }
}

unsafe fn load_handlers(
    l: &mut Loader<'_>,
    code: *mut lv_movie_t,
    globals: u32,
    pools: &mut [u32; 2],
) -> bool {
    unsafe {
        let handlers = l.reader.count(40, u32::from(u16::MAX), "handler") as usize;
        let entries = l.allocate::<lv_handler_t>(handlers);
        for i in 0..handlers {
            if entries.is_null() || l.reader.failed {
                break;
            }
            let h = &mut *entries.add(i);
            h.name = l.string();
            let member = l.reader.u32();
            if member > u32::from(u16::MAX) {
                return l.reader.fail(&format!("handler member {member}"));
            }
            h.member = member as u16;
            h.cast = l.string();
            h.kind = l.string();
            h.arguments = l.reader.u32();
            h.locals = l.reader.u32();
            h.entry = l.reader.u32();
            h.property_count = l.reader.u32();
            if h.locals > LV_LOCALS
                || h.arguments > LV_LOCALS
                || h.property_count > u32::from(u16::MAX)
            {
                let hn = String::from_utf8_lossy(cstr_bytes(h.name));
                return l.reader.fail(&format!("handler {hn} declares {} locals", h.locals));
            }
            h.local_names = l.string_list(h.locals as usize);
            h.property_names = l.string_list(h.property_count as usize);
            let offset = l.reader.u32() as usize;
            let size = l.reader.u32() as usize;
            if l.reader.failed {
                return false;
            }
            if size == 0 || offset > l.code_length || size > l.code_length - offset {
                let hn = String::from_utf8_lossy(cstr_bytes(h.name));
                return l.reader.fail(&format!("handler {hn} code outside the package"));
            }
            if (h.entry as usize) >= size {
                let hn = String::from_utf8_lossy(cstr_bytes(h.name));
                return l.reader.fail(&format!("handler {hn} entry outside its code"));
            }
            h.code = l.code.add(offset);
            h.code_size = size as u32;
        }
        (*code).count = handlers as u32;
        (*code).handlers = entries;
        let names = l.reader.count(8, u32::from(u16::MAX) + 1, "name") as usize;
        if names != 0 {
            let pool = l.allocate::<lv_name_t>(names);
            if !pool.is_null() {
                for i in 0..names {
                    let item = &mut *pool.add(i);
                    item.text = l.string();
                    item.name_id = l.reader.u16();
                    item.symbol_id = l.reader.u16();
                    if u32::from(item.name_id) > LB_NAME_COUNT {
                        return l.reader.fail(&format!(
                            "name id {} outside the runtime's vocabulary",
                            item.name_id
                        ));
                    }
                }
            }
            (*code).names = pool;
        }
        let doubles = l.reader.count(8, u32::from(u16::MAX) + 1, "double") as usize;
        if doubles != 0 {
            let pool = l.allocate::<f64>(doubles);
            if !pool.is_null() {
                for i in 0..doubles {
                    *pool.add(i) = l.reader.f64();
                }
            }
            (*code).doubles = pool;
        }
        pools[0] = names as u32;
        pools[1] = doubles as u32;
        let buckets = l.reader.u32() as usize;
        if handlers != 0 {
            if buckets == 0 || (buckets & (buckets - 1)) != 0 || buckets > 65536 {
                return l.reader.fail(&format!("handler bucket count {buckets}"));
            }
            let order = l.allocate::<u16>(handlers);
            let starts = l.allocate::<u16>(buckets + 1);
            if !order.is_null() {
                for i in 0..handlers {
                    let v = l.reader.u16();
                    *order.add(i) = v;
                    if usize::from(v) >= handlers {
                        return l.reader.fail("handler order outside the table");
                    }
                }
            }
            if !starts.is_null() {
                for i in 0..=buckets {
                    let v = l.reader.u16();
                    *starts.add(i) = v;
                    if usize::from(v) > handlers || (i != 0 && v < *starts.add(i - 1)) {
                        return l.reader.fail("handler bucket outside the table");
                    }
                }
                if *starts != 0 || usize::from(*starts.add(buckets)) != handlers {
                    return l.reader.fail("handler buckets do not cover the table");
                }
            }
            (*code).handler_order = order;
            (*code).handler_buckets = starts;
            (*code).bucket_count = buckets as u32;
        } else if buckets != 0 {
            return l.reader.fail("handler buckets without handlers");
        }
        for i in 0..handlers {
            if l.reader.failed {
                break;
            }
            verify_code(&mut l.reader, &*entries.add(i), &*code, names as u32, doubles as u32, globals);
        }
        !l.reader.failed
    }
}

unsafe fn load_styles(
    l: &mut Loader<'_>,
    out: &mut *mut dg_text_style_t,
    count_out: &mut usize,
) -> bool {
    unsafe {
        let prof = l.profile();
        let n = usize::from(l.reader.u16());
        if !l.reader.need(n * 17) {
            return false;
        }
        let styles = l.allocate::<dg_text_style_t>(n);
        for i in 0..n {
            if styles.is_null() || l.reader.failed {
                break;
            }
            let s = &mut *styles.add(i);
            s.font_name = l.string();
            s.font_id = l.reader.u8();
            s.size = l.reader.u8();
            s.align = l.reader.u8();
            s.ascent = l.reader.u16() as i16;
            s.descent = l.reader.u16() as i16;
            s.leading = l.reader.u16() as i16;
            s.line_height = l.reader.u16() as i16;
            s.color = l.reader.u32();
            if dg_p_extended(&prof) {
                let advances = l.reader.u16();
                if advances != 0xFFFF {
                    let adv = usize::from(advances);
                    if !l.reader.need(adv) {
                        return false;
                    }
                    let a = l.allocate::<u8>(adv);
                    if !a.is_null() && adv != 0 {
                        core::ptr::copy_nonoverlapping(l.reader.data.as_ptr().add(l.reader.at), a, adv);
                    }
                    l.reader.at += adv;
                    s.advances = a;
                    s.advance_count = u32::from(advances);
                    s.kerning_count = l.reader.u32();
                    let values = l.reader.count(2, u32::from(u16::MAX) * 3, "kerning value") as usize;
                    if !l.reader.failed && values < (s.kerning_count as usize) * 3 {
                        return l.reader.fail("kerning table shorter than its pair count");
                    }
                    let k = l.allocate::<i16>(values);
                    if !k.is_null() {
                        for v in 0..values {
                            *k.add(v) = l.reader.u16() as i16;
                        }
                    }
                    s.kerning = k;
                }
            }
        }
        *out = styles;
        *count_out = n;
        !l.reader.failed
    }
}

unsafe fn style_ref(
    r: &mut Reader<'_>,
    styles: *const dg_text_style_t,
    count: usize,
) -> *const dg_text_style_t {
    let index = usize::from(r.u16());
    if index == 0 {
        return core::ptr::null();
    }
    if index > count {
        r.fail(&format!("text style {index} outside the table"));
        return core::ptr::null();
    }
    unsafe { styles.add(index - 1) }
}

unsafe fn intern_behaviors(
    l: &mut Loader<'_>,
    owners: *mut u32,
    owner_count: &mut usize,
    deltas: *const dg_delta_t,
    read: &[dg_behavior_t],
    index: u32,
) -> *const dg_behavior_t {
    unsafe {
        let count = read.len();
        for o in 0..*owner_count {
            let s = &(*deltas.add(*owners.add(o) as usize)).value;
            if usize::from(s.behavior_count) == count {
                let mut same = true;
                for k in 0..count {
                    let b = &*s.behaviors.add(k);
                    if b.script != read[k].script || !cstr_eq_ptr(b.parameters, read[k].parameters) {
                        same = false;
                        break;
                    }
                }
                if same {
                    return s.behaviors;
                }
            }
        }
        let b = l.allocate::<dg_behavior_t>(count);
        if b.is_null() {
            return core::ptr::null();
        }
        core::ptr::copy_nonoverlapping(read.as_ptr(), b, count);
        *owners.add(*owner_count) = index;
        *owner_count += 1;
        b
    }
}

unsafe fn read_flash_actions(
    l: &mut Loader<'_>,
    out: *mut *const dg_flash_action_t,
    count_out: *mut u16,
    frames: u32,
) -> bool {
    unsafe {
        let count = usize::from(l.reader.u16());
        if !l.reader.need(count * 12) {
            return false;
        }
        let actions = if count != 0 {
            l.allocate::<dg_flash_action_t>(count)
        } else {
            core::ptr::null_mut()
        };
        *out = actions;
        *count_out = count as u16;
        if !actions.is_null() {
            for i in 0..count {
                let a = &mut *actions.add(i);
                a.frame = l.reader.u16();
                a.event = l.reader.u32();
                a.key = l.reader.u8();
                a.length = l.reader.u32();
                if u32::from(a.frame) > frames
                    || a.length == 0
                    || a.length > 1_048_576
                    || !l.reader.need(a.length as usize)
                {
                    return l.reader.fail("invalid Flash action metadata");
                }
                let code = l.allocate::<u8>(a.length as usize);
                if code.is_null() {
                    return false;
                }
                core::ptr::copy_nonoverlapping(
                    l.reader.data.as_ptr().add(l.reader.at),
                    code,
                    a.length as usize,
                );
                l.reader.at += a.length as usize;
                a.code = code;
                let bytes = core::slice::from_raw_parts(code, a.length as usize);
                let mut p = 0usize;
                while p < bytes.len() {
                    let op = bytes[p];
                    p += 1;
                    if op == 0 {
                        if p != bytes.len() {
                            return l.reader.fail("bytes after Flash ActionEnd");
                        }
                        break;
                    }
                    if op >= 128 {
                        if bytes.len() - p < 2 {
                            return l.reader.fail("truncated Flash action length");
                        }
                        let n = usize::from(u16::from_le_bytes([bytes[p], bytes[p + 1]]));
                        p += 2;
                        if n > bytes.len() - p {
                            return l.reader.fail("truncated Flash action bytes");
                        }
                        p += n;
                    }
                }
                if bytes[bytes.len() - 1] != 0 {
                    return l.reader.fail("Flash action has no terminator");
                }
            }
        }
        !l.reader.failed
    }
}

unsafe fn read_film_spec(l: &mut Loader<'_>, s: &mut dg_spec_t, movies: u32) -> bool {
    let prof = l.profile();
    s.member = l.reader.u32();
    s.script = l.reader.u32();
    s.x = l.reader.u16() as i16;
    s.y = l.reader.u16() as i16;
    s.width = l.reader.u16() as i16;
    s.height = l.reader.u16() as i16;
    s.ink = l.reader.u8();
    s.blend = l.reader.u8();
    s.type_ = l.reader.u8();
    s.flags = l.reader.u8();
    s.fore = l.reader.u8();
    s.back = l.reader.u8();
    s.thickness = l.reader.u8();
    s.stretch = l.reader.u8();
    s.trails = l.reader.u8();
    s.loc_z = l.reader.u16() as i16;
    s.tempo = l.reader.u16();
    s.delay = l.reader.u16();
    s.fore_rgb = l.reader.u32();
    s.back_rgb = l.reader.u32();
    s.rotation = l.reader.u32() as i32;
    s.skew = l.reader.u32() as i32;
    if dg_p_extended(&prof) && l.reader.u8() != 0 {
        return l.reader.fail("runtime film behavior dispatch is unsupported");
    }
    if s.script != 0 || dg_id_file(s.member) > movies || s.ink > 63 || s.blend > 100 {
        return l.reader.fail("invalid runtime film key state");
    }
    !l.reader.failed
}

unsafe fn read_film_layer(l: &mut Loader<'_>, layer: &mut dg_film_layer_t, movies: u32) -> bool {
    unsafe {
        let prof = l.profile();
        layer.channel = l.reader.u16();
        layer.film_frame = l.reader.u16();
        if layer.channel == 0 || u32::from(layer.channel) >= dg_p_sprite_limit(&prof) {
            return l.reader.fail("runtime film channel outside profile");
        }
        if !read_film_spec(l, &mut layer.value, movies) {
            return false;
        }
        layer.asset = l.string();
        layer.name = l.string();
        layer.mask_asset = l.string();
        if !layer.asset.is_null() && *layer.asset == 0 {
            layer.asset = core::ptr::null();
        }
        if !layer.name.is_null() && *layer.name == 0 {
            layer.name = core::ptr::null();
        }
        if !layer.mask_asset.is_null() && *layer.mask_asset == 0 {
            layer.mask_asset = core::ptr::null();
        }
        if !layer.mask_asset.is_null() && layer.asset.is_null() {
            return l.reader.fail("Flash mask has no raster character");
        }
        layer.origin_x = l.reader.u32() as i32;
        layer.origin_y = l.reader.u32() as i32;
        let affine = l.reader.u8();
        if affine > 1 {
            return l.reader.fail("invalid Flash affine layer flag");
        }
        layer.affine = affine != 0;
        for i in 0..6usize {
            layer.matrix[i] = l.reader.u32() as i32;
        }
        layer.clip_id = l.reader.u16();
        layer.button_id = l.reader.u16();
        layer.field_id = l.reader.u16();
        layer.clip_depth = l.reader.u16();
        layer.placement_generation = l.reader.u32();
        let color = l.reader.u8();
        layer.has_cxform = color != 0;
        if color > 1
            || (layer.clip_depth != 0
                && (layer.clip_depth <= layer.channel || layer.clip_depth >= 1000))
        {
            return l.reader.fail("invalid Flash layer color/mask flags");
        }
        if color != 0 {
            for i in 0..8usize {
                layer.cxform[i] = l.reader.u16() as i16;
            }
        }
        if !read_flash_actions(l, &mut layer.actions, &mut layer.action_count, 0) {
            return false;
        }
        let ids = usize::from(layer.clip_id != 0)
            + usize::from(layer.button_id != 0)
            + usize::from(layer.field_id != 0)
            + usize::from(!layer.asset.is_null());
        if ids > 1 {
            return l.reader.fail("multiple Flash layer identities");
        }
        if layer.affine && layer.value.member != 0 {
            return l.reader.fail("affine Flash layer must reference a Flash character");
        }
        if layer.value.script != 0
            || dg_id_file(layer.value.member) > movies
            || layer.value.ink > 63
            || layer.value.blend > 100
        {
            return l.reader.fail("invalid runtime film layer");
        }
        if layer.value.member == 0
            && layer.clip_id == 0
            && layer.button_id == 0
            && layer.field_id == 0
            && layer.asset.is_null()
            && layer.name.is_null()
        {
            return l.reader.fail("direct Flash layer has no raster or field");
        }
        !l.reader.failed
    }
}

unsafe fn read_flash_frame(l: &mut Loader<'_>, frame: &mut dg_film_frame_t, movies: u32) -> bool {
    unsafe {
        frame.count = l.reader.u16();
        if frame.count >= 1000 || !l.reader.need(usize::from(frame.count) * 108) {
            return l.reader.fail("Flash layer count exceeds profile");
        }
        let layers = if frame.count != 0 {
            l.allocate::<dg_film_layer_t>(usize::from(frame.count))
        } else {
            core::ptr::null_mut()
        };
        frame.layers = layers;
        if !layers.is_null() {
            for i in 0..usize::from(frame.count) {
                if !read_film_layer(l, &mut *layers.add(i), movies) {
                    return false;
                }
                if i != 0 && (*layers.add(i - 1)).channel >= (*layers.add(i)).channel {
                    return l.reader.fail("unordered Flash layers");
                }
            }
        }
        !l.reader.failed
    }
}

fn flash_bounds(r: &mut Reader<'_>, bounds: &mut [i32; 4]) -> bool {
    for b in bounds.iter_mut() {
        *b = r.u32() as i32;
    }
    if bounds[2] >= 0 && bounds[3] >= 0 {
        !r.failed
    } else {
        r.fail("negative Flash bounds")
    }
}

unsafe fn flash_frame_refs(r: &mut Reader<'_>, m: &dg_member_t, f: &dg_film_frame_t) -> bool {
    unsafe {
        for i in 0..usize::from(f.count) {
            let v = &*f.layers.add(i);
            if !v.asset.is_null() && v.mask_asset.is_null() {
                return r.fail("retained Flash raster has no geometric mask asset");
            }
            let mut c = v.clip_id == 0;
            let mut b = v.button_id == 0;
            let mut t = v.field_id == 0;
            for n in 0..usize::from(m.flash_clip_count) {
                if c {
                    break;
                }
                c = (*m.flash_clips.add(n)).id == v.clip_id;
            }
            for n in 0..usize::from(m.flash_button_count) {
                if b {
                    break;
                }
                b = (*m.flash_buttons.add(n)).id == v.button_id;
            }
            for n in 0..usize::from(m.flash_field_count) {
                if t {
                    break;
                }
                t = (*m.flash_fields.add(n)).id == v.field_id;
            }
            if !c || !b || !t {
                return r.fail("Flash layer references absent definition");
            }
        }
        true
    }
}

unsafe fn read_flash_runtime(l: &mut Loader<'_>, m: &mut dg_member_t, movies: u32) -> bool {
    unsafe {
        m.flash_clip_count = l.reader.u16();
        m.flash_button_count = l.reader.u16();
        m.flash_sound_count = l.reader.u16();
        m.flash_export_count = l.reader.u16();
        if m.flash_clip_count > 4096
            || m.flash_button_count > 4096
            || m.flash_sound_count > 4096
            || m.flash_export_count > 4096
        {
            return l.reader.fail("Flash dictionary exceeds profile");
        }
        let clips = if m.flash_clip_count != 0 {
            l.allocate::<dg_flash_clip_t>(usize::from(m.flash_clip_count))
        } else {
            core::ptr::null_mut()
        };
        m.flash_clips = clips;
        let buttons = if m.flash_button_count != 0 {
            l.allocate::<dg_flash_button_t>(usize::from(m.flash_button_count))
        } else {
            core::ptr::null_mut()
        };
        m.flash_buttons = buttons;
        let sounds = if m.flash_sound_count != 0 {
            l.allocate::<dg_flash_sound_t>(usize::from(m.flash_sound_count))
        } else {
            core::ptr::null_mut()
        };
        m.flash_sounds = sounds;
        let exports = if m.flash_export_count != 0 {
            l.allocate::<dg_flash_export_t>(usize::from(m.flash_export_count))
        } else {
            core::ptr::null_mut()
        };
        m.flash_exports = exports;

        let mut root = false;
        let mut identities = vec![0u8; 8192];
        let mut claim_id = |r: &mut Reader<'_>, id: u16| -> bool {
            let n = usize::from(id);
            if (identities[n >> 3] & (1u8 << (n & 7))) != 0 {
                return r.fail("duplicate Flash definition identity");
            }
            identities[n >> 3] |= 1u8 << (n & 7);
            true
        };

        for i in 0..usize::from(m.flash_field_count) {
            let fid = (*m.flash_fields.add(i)).id;
            if fid != 0 && !claim_id(&mut l.reader, fid) {
                return false;
            }
        }
        if !clips.is_null() {
            for i in 0..usize::from(m.flash_clip_count) {
                let c = &mut *clips.add(i);
                c.id = l.reader.u16();
                if !claim_id(&mut l.reader, c.id) {
                    return false;
                }
                c.frame_count = l.reader.u16();
                if c.frame_count == 0
                    || c.frame_count > 4096
                    || (c.id == 0 && c.frame_count != m.film_count)
                    || !flash_bounds(&mut l.reader, &mut c.local_bounds)
                {
                    return l.reader.fail("invalid Flash clip metadata");
                }
                if c.id == 0 {
                    root = true;
                }
                let fcount = if c.id != 0 { usize::from(c.frame_count) } else { 0 };
                let frames = if fcount != 0 {
                    l.allocate::<dg_film_frame_t>(fcount)
                } else {
                    core::ptr::null_mut()
                };
                c.frames = frames;
                if !frames.is_null() {
                    for f in 0..fcount {
                        if !read_flash_frame(l, &mut *frames.add(f), movies) {
                            return false;
                        }
                    }
                }
                if !read_flash_actions(
                    l,
                    &mut c.actions,
                    &mut c.action_count,
                    u32::from(c.frame_count),
                ) {
                    return false;
                }
                c.label_count = l.reader.u16();
                if !l.reader.need(usize::from(c.label_count) * 6) {
                    return false;
                }
                let labels = if c.label_count != 0 {
                    l.allocate::<dg_label_t>(usize::from(c.label_count))
                } else {
                    core::ptr::null_mut()
                };
                c.labels = labels;
                if !labels.is_null() {
                    for n in 0..usize::from(c.label_count) {
                        let lbl = &mut *labels.add(n);
                        lbl.name = l.string();
                        lbl.frame = l.reader.u16();
                        if lbl.frame == 0 || lbl.frame > c.frame_count {
                            return l.reader.fail("Flash label outside clip");
                        }
                    }
                }
                c.sound_event_count = l.reader.u16();
                if !l.reader.need(usize::from(c.sound_event_count) * 16) {
                    return false;
                }
                let events = if c.sound_event_count != 0 {
                    l.allocate::<dg_flash_sound_event_t>(usize::from(c.sound_event_count))
                } else {
                    core::ptr::null_mut()
                };
                c.sound_events = events;
                if !events.is_null() {
                    for n in 0..usize::from(c.sound_event_count) {
                        let e = &mut *events.add(n);
                        e.frame = l.reader.u16();
                        e.sound = l.reader.u16();
                        e.loops = l.reader.u16();
                        e.flags = l.reader.u8();
                        e.envelope_count = l.reader.u8();
                        e.in_point = l.reader.u32();
                        e.out_point = l.reader.u32();
                        if e.frame == 0
                            || e.frame > c.frame_count
                            || (e.flags & 0xc0) != 0
                            || !l.reader.need(usize::from(e.envelope_count) * 8)
                        {
                            return l.reader.fail("invalid Flash sound event");
                        }
                        let env = if e.envelope_count != 0 {
                            l.allocate::<dg_flash_envelope_t>(usize::from(e.envelope_count))
                        } else {
                            core::ptr::null_mut()
                        };
                        e.envelopes = env;
                        if !env.is_null() {
                            for k in 0..usize::from(e.envelope_count) {
                                let ev = &mut *env.add(k);
                                ev.position = l.reader.u32();
                                ev.left = l.reader.u16();
                                ev.right = l.reader.u16();
                                if ev.left > 32768
                                    || ev.right > 32768
                                    || (k != 0 && (*env.add(k - 1)).position >= ev.position)
                                {
                                    return l.reader.fail("invalid Flash sound envelope");
                                }
                            }
                        }
                    }
                }
            }
        }
        if m.flash_clip_count != 0 && (!root || m.film_frames.is_null()) {
            return l.reader.fail("Flash runtime has no root frames");
        }
        if !buttons.is_null() {
            for i in 0..usize::from(m.flash_button_count) {
                let b = &mut *buttons.add(i);
                b.id = l.reader.u16();
                if !claim_id(&mut l.reader, b.id) {
                    return false;
                }
                let menu = l.reader.u8();
                b.track_as_menu = menu != 0;
                if b.id == 0 || menu > 1 || !flash_bounds(&mut l.reader, &mut b.local_bounds) {
                    return l.reader.fail("invalid Flash button");
                }
                for n in 0..4usize {
                    if !read_flash_frame(l, &mut b.states[n], movies) {
                        return false;
                    }
                }
                if !read_flash_actions(l, &mut b.actions, &mut b.action_count, 0) {
                    return false;
                }
            }
        }
        if !sounds.is_null() {
            for i in 0..usize::from(m.flash_sound_count) {
                let s = &mut *sounds.add(i);
                s.id = l.reader.u16();
                if !claim_id(&mut l.reader, s.id) {
                    return false;
                }
                s.asset = l.string();
                s.samples = l.reader.u32();
                s.rate = l.reader.u32();
                if s.id == 0 || s.asset.is_null() || *s.asset == 0 || s.samples == 0 || s.rate == 0 {
                    return l.reader.fail("invalid Flash event sound");
                }
            }
        }
        if !exports.is_null() {
            for i in 0..usize::from(m.flash_export_count) {
                let e = &mut *exports.add(i);
                e.id = l.reader.u16();
                e.name = l.string();
                let n = usize::from(e.id);
                if (identities[n >> 3] & (1u8 << (n & 7))) == 0 || e.name.is_null() || *e.name == 0 {
                    return l.reader.fail("invalid Flash export");
                }
            }
        }
        m.flash_initializer_count = l.reader.u16();
        if m.flash_initializer_count > 4096 {
            return l.reader.fail("too many Flash initializers");
        }
        let initializers = if m.flash_initializer_count != 0 {
            l.allocate::<dg_flash_initializer_t>(usize::from(m.flash_initializer_count))
        } else {
            core::ptr::null_mut()
        };
        m.flash_initializers = initializers;
        if !initializers.is_null() {
            for i in 0..usize::from(m.flash_initializer_count) {
                let init = &mut *initializers.add(i);
                init.clip_id = l.reader.u16();
                let mut actions: *const dg_flash_action_t = core::ptr::null();
                let mut cnt: u16 = 0;
                if !read_flash_actions(l, &mut actions, &mut cnt, u32::from(m.film_count)) {
                    return false;
                }
                let mut found = false;
                for k in 0..usize::from(m.flash_clip_count) {
                    if (*clips.add(k)).id == init.clip_id {
                        found = true;
                    }
                }
                if init.clip_id == 0
                    || !found
                    || cnt != 1
                    || (*actions).frame == 0
                    || (*actions).event != 0
                    || (*actions).key != 0
                {
                    return l.reader.fail("invalid Flash initializer");
                }
                init.action = *actions;
            }
        }
        if !clips.is_null() {
            for i in 0..usize::from(m.flash_clip_count) {
                let c = &*clips.add(i);
                let frames = if c.id != 0 { c.frames } else { m.film_frames };
                for n in 0..usize::from(c.frame_count) {
                    if !flash_frame_refs(&mut l.reader, m, &*frames.add(n)) {
                        return false;
                    }
                }
                for n in 0..usize::from(c.sound_event_count) {
                    let sid = (*c.sound_events.add(n)).sound;
                    let mut found = false;
                    for k in 0..usize::from(m.flash_sound_count) {
                        if (*sounds.add(k)).id == sid {
                            found = true;
                        }
                    }
                    if !found {
                        return l.reader.fail("Flash event references absent sound");
                    }
                }
            }
        }
        if !buttons.is_null() {
            for i in 0..usize::from(m.flash_button_count) {
                let b = &*buttons.add(i);
                for n in 0..4usize {
                    if !flash_frame_refs(&mut l.reader, m, &b.states[n]) {
                        return false;
                    }
                }
            }
        }
        !l.reader.failed
    }
}

unsafe fn load_scene(l: &mut Loader<'_>, movie: *mut dg_movie_t, movies: u32) -> bool {
    unsafe {
        let prof = l.profile();
        (*movie).id = l.reader.u16();
        (*movie).tempo = l.reader.u16();
        let mut styles: *mut dg_text_style_t = core::ptr::null_mut();
        let mut style_count = 0usize;
        if dg_p_modern(&prof) {
            (*movie).stage_color = l.reader.u32();
            if !load_styles(l, &mut styles, &mut style_count) {
                return false;
            }
        }
        let casts = usize::from(l.reader.u16());
        if !l.reader.need(casts * 8) {
            return false;
        }
        let cast = l.allocate::<dg_cast_t>(casts);
        if !cast.is_null() {
            for i in 0..casts {
                let c = &mut *cast.add(i);
                c.name = l.string();
                c.file = l.reader.u16();
                c.cast = l.reader.u16();
                if dg_p_modern(&prof) {
                    let patterns = l.reader.u8();
                    if patterns > 1 {
                        return l.reader.fail("invalid shape pattern catalog marker");
                    }
                    if patterns != 0 {
                        let assets = l.allocate::<*const c_char>(8);
                        c.shape_patterns = assets;
                        if !assets.is_null() {
                            for p in 0..8usize {
                                let mut s = l.string();
                                if !s.is_null() && *s == 0 {
                                    s = core::ptr::null();
                                }
                                *assets.add(p) = s;
                            }
                        }
                    }
                }
                if c.file == 0 || u32::from(c.file) > movies {
                    return l
                        .reader
                        .fail(&format!("cast file {} outside the package", c.file));
                }
            }
        }
        (*movie).cast_count = casts as u16;
        (*movie).casts = cast;
        let members = l.reader.count(56, u32::from(u16::MAX), "member") as usize;
        let member = l.allocate::<dg_member_t>(members);
        let mut extras: Vec<dg_text_extra_t> = Vec::new();
        for i in 0..members {
            if member.is_null() || l.reader.failed {
                break;
            }
            let m = &mut *member.add(i);
            m.id = l.reader.u32();
            m.number = l.reader.u16();
            m.cast = l.reader.u16();
            m.type_ = l.reader.u16();
            m.width = l.reader.u16();
            m.height = l.reader.u16();
            m.reg_x = l.reader.u16() as i16;
            m.reg_y = l.reader.u16() as i16;
            m.name = l.string();
            m.asset = l.string();
            m.text = l.string();
            m.samples = l.reader.u32();
            m.rate = l.reader.u32();
            m.loop_start = l.reader.u32();
            m.loop_end = l.reader.u32();
            m.shape = l.reader.u16();
            m.pattern = l.reader.u16();
            m.filled = l.reader.u8();
            if m.type_ == 7 && (m.shape > 3 || (m.shape != 0 && m.filled > 1)) {
                return l.reader.fail("invalid native button kind or checked state");
            }
            m.line_width = l.reader.u8();
            m.looping = l.reader.u8();
            m.film_count = l.reader.u16();
            m.film_loop = l.reader.u8();
            m.line_direction = l.reader.u8();
            let mut variants: usize = 1;
            if dg_p_d10(&prof) {
                let v = l.reader.u8();
                m.flash_variant_count = v;
                variants = usize::from(v);
                if variants == 0 || (variants > 1 && (m.type_ != 2 || m.film_count == 0)) {
                    return l.reader.fail("invalid Flash variant storage");
                }
            }
            if m.film_count != 0 {
                m.film_assets = l.string_list(usize::from(m.film_count) * variants);
            }
            if dg_p_extended(&prof) {
                m.editable = l.reader.u8() != 0;
                let text_bytes = l.reader.u32() as usize;
                if text_bytes != 0 {
                    if !l.reader.need(text_bytes + 1) || l.reader.data[l.reader.at + text_bytes] != 0
                    {
                        return l.reader.fail("binary member text is not terminated");
                    }
                    m.text = l.reader.data.as_ptr().add(l.reader.at) as *const c_char;
                    m.text_bytes = text_bytes as u32;
                    l.reader.at += text_bytes + 1;
                }
                m.source_bytes = l.reader.u32();
                m.cue_count = l.reader.u8();
                if m.cue_count != 0 {
                    if !l.reader.need(usize::from(m.cue_count) * 8) {
                        return false;
                    }
                    let cues = l.allocate::<dg_cue_t>(usize::from(m.cue_count));
                    if !cues.is_null() {
                        for c in 0..usize::from(m.cue_count) {
                            (*cues.add(c)).milliseconds = l.reader.u32();
                            (*cues.add(c)).name = l.string();
                        }
                    }
                    m.cues = cues;
                }
            }
            if dg_p_modern(&prof) {
                m.text_style = style_ref(&mut l.reader, styles, style_count);
                m.text_insert_style = style_ref(&mut l.reader, styles, style_count);
            }
            if dg_p_d5(&prof) {
                m.video_audio = l.string();
                m.video_flags = l.reader.u32();
                let sounds = l.reader.count(4, u32::from(u16::MAX), "film sound") as usize;
                if sounds != 0 {
                    if sounds != 2 * usize::from(m.film_count) {
                        return l.reader.fail("film sounds do not pair the film frames");
                    }
                    let pairs = l.allocate::<u32>(sounds);
                    if !pairs.is_null() {
                        for s in 0..sounds {
                            *pairs.add(s) = l.reader.u32();
                        }
                    }
                    m.film_sounds = pairs;
                }
            }
            if dg_p_d10(&prof) {
                m.source_xtra = l.reader.u8();
                m.video_audio = l.string();
                m.video_flags = l.reader.u32();
                let sounds = l.reader.count(4, u32::from(u16::MAX), "film sound") as usize;
                if sounds != 0 {
                    if sounds != 2 * usize::from(m.film_count) {
                        return l.reader.fail("film sounds do not pair the film frames");
                    }
                    let pairs = l.allocate::<u32>(sounds);
                    if !pairs.is_null() {
                        for s in 0..sounds {
                            *pairs.add(s) = l.reader.u32();
                        }
                    }
                    m.film_sounds = pairs;
                }
                m.flash_label_count = l.reader.u8();
                m.flash_field_count = l.reader.u8();
                if m.flash_label_count != 0 {
                    if !l.reader.need(usize::from(m.flash_label_count) * 6) {
                        return false;
                    }
                    let labels = l.allocate::<dg_label_t>(usize::from(m.flash_label_count));
                    if !labels.is_null() {
                        for f in 0..usize::from(m.flash_label_count) {
                            (*labels.add(f)).name = l.string();
                            (*labels.add(f)).frame = l.reader.u16();
                        }
                    }
                    m.flash_labels = labels;
                }
                if m.flash_field_count != 0 {
                    if !l.reader.need(usize::from(m.flash_field_count) * 50) {
                        return false;
                    }
                    let fields = l.allocate::<dg_flash_field_t>(usize::from(m.flash_field_count));
                    if !fields.is_null() {
                        for f in 0..usize::from(m.flash_field_count) {
                            let x = &mut *fields.add(f);
                            x.name = l.string();
                            x.variable = l.string();
                            x.text = l.string();
                            x.x = l.reader.u16() as i16;
                            x.y = l.reader.u16() as i16;
                            x.width = l.reader.u16() as i16;
                            x.height = l.reader.u16() as i16;
                            x.margin_left = l.reader.u16() as i16;
                            x.margin_right = l.reader.u16() as i16;
                            x.indent = l.reader.u16() as i16;
                            x.align = l.reader.u8();
                            x.word_wrap = l.reader.u8();
                            x.multiline = l.reader.u8();
                            x.leading = l.reader.u8() as i8;
                            x.style = style_ref(&mut l.reader, styles, style_count);
                            for j in 0..4usize {
                                x.local_bounds[j] = l.reader.u32() as i32;
                            }
                            let embedded = l.reader.u8();
                            if embedded > 1 {
                                return l.reader.fail("invalid Flash embedded font flag");
                            }
                            x.embed_fonts = embedded != 0;
                            x.id = l.reader.u16();
                        }
                    }
                    m.flash_fields = fields;
                }
                let keep = dg_p_d85(&prof);
                let runs = usize::from(l.reader.u16());
                if !l.reader.need(runs * 8) {
                    return false;
                }
                let run = if keep && runs != 0 {
                    l.allocate::<dg_text_run_t>(runs)
                } else {
                    core::ptr::null_mut()
                };
                for k in 0..runs {
                    let offset = l.reader.u32();
                    let rgb = l.reader.u32();
                    if !run.is_null() {
                        *run.add(k) = dg_text_run_t { offset, rgb };
                    }
                }
                let links = usize::from(l.reader.u16());
                if !l.reader.need(links * 12) {
                    return false;
                }
                let link = if keep && links != 0 {
                    l.allocate::<dg_link_t>(links)
                } else {
                    core::ptr::null_mut()
                };
                for k in 0..links {
                    let first = l.reader.u32();
                    let last = l.reader.u32();
                    let data = l.string();
                    if !link.is_null() {
                        *link.add(k) = dg_link_t { first, last, data };
                    }
                }
                if keep && (runs != 0 || links != 0) && extras.len() < 256 {
                    extras.push(dg_text_extra_t {
                        member: m.id,
                        run_count: runs as u16,
                        link_count: links as u16,
                        runs: run,
                        links: link,
                    });
                }
                m.linked_movie = l.reader.u16();
                m.linked_flags = l.reader.u32();
                m.linked_left = l.reader.u16() as i16;
                m.linked_top = l.reader.u16() as i16;
                if u32::from(m.linked_movie) > movies || (m.type_ == 9 && m.linked_movie == 0) {
                    return l.reader.fail("linked movie reference outside the package");
                }
                let film_frames = usize::from(l.reader.u16());
                m.film_left = l.reader.u16() as i16;
                m.film_top = l.reader.u16() as i16;
                if film_frames != 0
                    && (m.type_ != 2 || film_frames != usize::from(m.film_count) * variants)
                {
                    return l.reader.fail("runtime film frames do not match the member");
                }
                if !l.reader.need(film_frames * 2) {
                    return false;
                }
                let ff = if film_frames != 0 {
                    l.allocate::<dg_film_frame_t>(film_frames)
                } else {
                    core::ptr::null_mut()
                };
                m.film_frames = ff;
                if !ff.is_null() {
                    let per_layer = 92 + if dg_p_extended(&prof) { 1 } else { 0 };
                    for f in 0..film_frames {
                        let cnt = l.reader.u16();
                        (*ff.add(f)).count = cnt;
                        if u32::from(cnt) >= DG_SPRITES {
                            return l.reader.fail("too many runtime film layers");
                        }
                        if !l.reader.need(usize::from(cnt) * per_layer) {
                            return false;
                        }
                        let layers = if cnt != 0 {
                            l.allocate::<dg_film_layer_t>(usize::from(cnt))
                        } else {
                            core::ptr::null_mut()
                        };
                        (*ff.add(f)).layers = layers;
                        if !layers.is_null() {
                            for k in 0..usize::from(cnt) {
                                if !read_film_layer(l, &mut *layers.add(k), movies) {
                                    return false;
                                }
                                if k != 0
                                    && (*layers.add(k - 1)).channel >= (*layers.add(k)).channel
                                {
                                    return l
                                        .reader
                                        .fail("runtime film layers are not in channel order");
                                }
                            }
                        }
                    }
                }
                m.film_flags = l.reader.u32();
                m.film_track_count = l.reader.u16();
                if m.film_track_count != 0
                    && (m.type_ != 2 || m.film_count == 0 || film_frames != 0 || variants > 1)
                {
                    return l.reader.fail("native film tracks do not match the member");
                }
                if u32::from(m.film_track_count) >= DG_SPRITES
                    || !l.reader.need(usize::from(m.film_track_count) * 8)
                {
                    return l.reader.fail("invalid native film track count");
                }
                let tracks = if m.film_track_count != 0 {
                    l.allocate::<dg_film_track_t>(usize::from(m.film_track_count))
                } else {
                    core::ptr::null_mut()
                };
                m.film_tracks = tracks;
                if !tracks.is_null() {
                    for t in 0..usize::from(m.film_track_count) {
                        let tr = &mut *tracks.add(t);
                        tr.channel = l.reader.u16();
                        tr.count = l.reader.u16();
                        if tr.channel == 0
                            || u32::from(tr.channel) >= DG_SPRITES
                            || tr.count == 0
                            || tr.count > m.film_count
                            || (t != 0 && (*tracks.add(t - 1)).channel >= tr.channel)
                        {
                            return l.reader.fail("invalid native film track order/count");
                        }
                        tr.size = l.reader.u32();
                        if !l.reader.need(tr.size as usize) {
                            return false;
                        }
                        tr.data = l.reader.data.as_ptr().add(l.reader.at);
                        l.reader.at += tr.size as usize;
                        let mut offset = 0u32;
                        let mut frame = 0u16;
                        let mut last = 0u16;
                        let mut state: dg_spec_t = core::mem::zeroed();
                        for k in 0..usize::from(tr.count) {
                            if !dg_film_track_read(tr, &mut offset, &mut frame, &mut state)
                                || frame >= m.film_count
                                || (k != 0 && frame <= last)
                            {
                                return l.reader.fail("invalid native film delta/frame order");
                            }
                            if dg_id_file(state.member) > movies
                                || state.ink > 63
                                || state.blend > 100
                                || state.stretch > 1
                                || state.trails > 1
                                || state.fore_rgb > 0xffffff
                                || state.back_rgb > 0xffffff
                            {
                                return l.reader.fail("invalid native film delta state");
                            }
                            last = frame;
                        }
                        if offset != tr.size {
                            return l.reader.fail("trailing native film delta bytes");
                        }
                    }
                }
                m.flash_stop_count = l.reader.u16();
                if !l.reader.need(usize::from(m.flash_stop_count) * 2) {
                    return false;
                }
                let stops = if m.flash_stop_count != 0 {
                    l.allocate::<u16>(usize::from(m.flash_stop_count))
                } else {
                    core::ptr::null_mut()
                };
                m.flash_stops = stops;
                if !stops.is_null() {
                    let limit = if m.film_count != 0 { m.film_count } else { 1 };
                    for f in 0..usize::from(m.flash_stop_count) {
                        let sv = l.reader.u16();
                        *stops.add(f) = sv;
                        if sv == 0 || sv > limit {
                            return l.reader.fail("Flash stop frame outside timeline");
                        }
                    }
                }
                m.flash_helper_count = l.reader.u16();
                if !l.reader.need(usize::from(m.flash_helper_count) * 15) {
                    return false;
                }
                let helpers = if m.flash_helper_count != 0 {
                    l.allocate::<dg_flash_helper_t>(usize::from(m.flash_helper_count))
                } else {
                    core::ptr::null_mut()
                };
                m.flash_helpers = helpers;
                if !helpers.is_null() {
                    for h in 0..usize::from(m.flash_helper_count) {
                        let hp = &mut *helpers.add(h);
                        hp.name = l.string();
                        hp.target = l.string();
                        hp.property = l.string();
                        hp.operation = l.reader.u8();
                        hp.argument = l.reader.u8();
                        let method = l.reader.u8();
                        hp.method = method != 0;
                        if *hp.name == 0
                            || *hp.target == 0
                            || *hp.property == 0
                            || hp.operation < 1
                            || hp.operation > 4
                            || method > 1
                        {
                            return l.reader.fail("invalid translated Flash helper");
                        }
                    }
                }
                m.flash_rate = l.reader.u32();
                let positions = usize::from(l.reader.u16());
                if positions != 0
                    && (positions != usize::from(m.film_count)
                        || m.source_xtra != 1
                        || m.video_audio.is_null()
                        || *m.video_audio == 0
                        || m.rate == 0)
                {
                    return l.reader.fail("invalid Flash stream audio metadata");
                }
                if !l.reader.need(positions * 4) {
                    return false;
                }
                let offsets = if positions != 0 {
                    l.allocate::<u32>(positions)
                } else {
                    core::ptr::null_mut()
                };
                m.flash_audio_positions = offsets;
                if !offsets.is_null() {
                    for n in 0..positions {
                        let v = l.reader.u32();
                        *offsets.add(n) = v;
                        if v != u32::MAX && v > m.samples {
                            return l.reader.fail("Flash audio position outside samples");
                        }
                    }
                }
                m.flash_playback_mode = l.reader.u8();
                m.flash_fixed_rate = l.reader.u32();
                if m.flash_playback_mode > 2 {
                    return l.reader.fail("invalid Flash playback mode");
                }
                m.flash_direct_to_stage = l.reader.u8();
                if m.flash_direct_to_stage > 1 {
                    return l.reader.fail("invalid Flash direct-to-stage flag");
                }
                m.flash_version = l.reader.u8();
                if !read_flash_runtime(l, m, movies) {
                    return false;
                }
                m.flash_font_count = l.reader.u16();
                if !l.reader.need(usize::from(m.flash_font_count) * 2) {
                    return false;
                }
                let fonts = if m.flash_font_count != 0 {
                    l.allocate::<*const dg_text_style_t>(usize::from(m.flash_font_count))
                } else {
                    core::ptr::null_mut()
                };
                m.flash_fonts = fonts;
                if !fonts.is_null() {
                    for n in 0..usize::from(m.flash_font_count) {
                        let st = style_ref(&mut l.reader, styles, style_count);
                        *fonts.add(n) = st;
                        if st.is_null()
                            || (*st).font_name.is_null()
                            || (*st).size == 0
                            || (*st).font_id == 0
                            || (*st).font_id == 255
                        {
                            return l.reader.fail("invalid Flash font catalog style");
                        }
                    }
                }
            }
            let palette_count = l.reader.u16();
            m.palette_count = palette_count;
            if palette_count > 256 || (palette_count != 0 && m.type_ != 4) {
                return l.reader.fail("invalid palette member data");
            }
            if palette_count != 0 {
                let pc = usize::from(palette_count);
                if !l.reader.need(pc * 4) {
                    return false;
                }
                let colors = l.allocate::<u32>(pc);
                m.palette = colors;
                if !colors.is_null() {
                    for p in 0..pc {
                        let c = l.reader.u32();
                        *colors.add(p) = c;
                        if c > 0xffffff {
                            return l.reader.fail("invalid palette color");
                        }
                    }
                }
            }
        }
        (*movie).member_count = members as u16;
        (*movie).members = member;
        if dg_p_d10(&prof) && dg_p_d85(&prof) {
            (*movie).text_extra_count = extras.len() as u16;
            if !extras.is_empty() {
                let kept = l.allocate::<dg_text_extra_t>(extras.len());
                if !kept.is_null() {
                    core::ptr::copy_nonoverlapping(extras.as_ptr(), kept, extras.len());
                }
                (*movie).text_extras = kept;
            }
        }
        if !l.reader.need(members * 6) {
            return false;
        }
        let index = l.allocate::<dg_member_index_t>(members);
        if !index.is_null() {
            for i in 0..members {
                let h = l.reader.u32();
                let mi = l.reader.u16();
                *index.add(i) = dg_member_index_t { hash: h, member: mi };
                if usize::from(mi) >= members || (i != 0 && h < (*index.add(i - 1)).hash) {
                    return l
                        .reader
                        .fail("member index out of order or outside the table");
                }
            }
        }
        (*movie).member_index = index;
        if !l.reader.need(256 * 4) {
            return false;
        }
        let palette = l.allocate::<u32>(256);
        if !palette.is_null() {
            for i in 0..256usize {
                *palette.add(i) = l.reader.u32();
            }
        }
        (*movie).palette = palette;
        let frames = l.reader.count(6, u32::from(u16::MAX), "frame") as usize;
        let frame = l.allocate::<dg_frame_t>(frames);
        if !frame.is_null() {
            for i in 0..frames {
                (*frame.add(i)).first = l.reader.u32();
                (*frame.add(i)).count = l.reader.u16();
            }
        }
        let deltas = l.reader.count(29, u32::MAX, "delta") as usize;
        if !frame.is_null() {
            for i in 0..frames {
                let fr = &*frame.add(i);
                if (fr.first as usize) > deltas
                    || usize::from(fr.count) > deltas - (fr.first as usize)
                {
                    return l.reader.fail(&format!("frame {} outside the score", i + 1));
                }
            }
        }
        let delta = l.allocate::<dg_delta_t>(deltas);
        let owners = if dg_p_extended(&prof) {
            l.allocate::<u32>(deltas)
        } else {
            core::ptr::null_mut()
        };
        let mut owner_count = 0usize;
        if dg_p_extended(&prof) && owners.is_null() {
            return false;
        }
        let max_score_channels = dg_p_sprite_limit(&prof) + 5;
        for i in 0..deltas {
            if delta.is_null() || l.reader.failed {
                break;
            }
            let d = &mut *delta.add(i);
            d.channel = l.reader.u16();
            d.mask = l.reader.u16();
            if u32::from(d.channel) >= max_score_channels {
                return l
                    .reader
                    .fail(&format!("score channel {} exceeds the profile", d.channel));
            }
            let s = &mut d.value;
            s.member = l.reader.u32();
            s.script = l.reader.u32();
            s.x = l.reader.u16() as i16;
            s.y = l.reader.u16() as i16;
            s.width = l.reader.u16() as i16;
            s.height = l.reader.u16() as i16;
            s.ink = l.reader.u8();
            s.blend = l.reader.u8();
            s.type_ = l.reader.u8();
            s.flags = l.reader.u8();
            s.fore = l.reader.u8();
            s.back = l.reader.u8();
            s.thickness = l.reader.u8();
            s.stretch = l.reader.u8();
            s.trails = l.reader.u8();
            if dg_p_modern(&prof) {
                s.loc_z = l.reader.u16() as i16;
                s.tempo = l.reader.u16();
                s.delay = l.reader.u16();
                s.fore_rgb = l.reader.u32();
                s.back_rgb = l.reader.u32();
                s.rotation = l.reader.u32() as i32;
                s.skew = l.reader.u32() as i32;
            }
            if dg_p_extended(&prof) {
                s.behavior_count = l.reader.u8();
                if s.behavior_count != 0 {
                    let bc = usize::from(s.behavior_count);
                    if !l.reader.need(bc * 8) {
                        return false;
                    }
                    let mut read = Vec::with_capacity(bc);
                    for _ in 0..bc {
                        let script = l.reader.u32();
                        let parameters = l.string();
                        read.push(dg_behavior_t { script, parameters });
                    }
                    s.behaviors = intern_behaviors(l, owners, &mut owner_count, delta, &read, i as u32);
                }
            }
        }
        (*movie).frame_count = frames as u16;
        (*movie).frames = frame;
        (*movie).deltas = delta;
        let labels = usize::from(l.reader.u16());
        if !l.reader.need(labels * 6) {
            return false;
        }
        let label = l.allocate::<dg_label_t>(labels);
        if !label.is_null() {
            for i in 0..labels {
                (*label.add(i)).name = l.string();
                (*label.add(i)).frame = l.reader.u16();
            }
        }
        (*movie).label_count = labels as u16;
        (*movie).labels = label;
        !l.reader.failed
    }
}

unsafe fn find_member_mut(pkg: *const dg_package_t, id: u32) -> *mut dg_member_t {
    unsafe {
        let file = dg_id_file(id);
        if file == 0 || file > (*pkg).movie_count {
            return core::ptr::null_mut();
        }
        let m = &*(*(*pkg).registry.add((file - 1) as usize));
        let mut first = 0usize;
        let mut end = usize::from(m.member_count);
        while first < end {
            let middle = first + (end - first) / 2;
            let key = (*m.members.add(middle)).id;
            if key == id {
                return m.members.add(middle) as *mut dg_member_t;
            }
            if key < id {
                first = middle + 1;
            } else {
                end = middle;
            }
        }
        core::ptr::null_mut()
    }
}

unsafe fn load_vectors(l: &mut Loader<'_>) -> bool {
    unsafe {
        let records = l.reader.count(24, 65535, "vector shape") as usize;
        for _ in 0..records {
            if l.reader.failed {
                break;
            }
            let id = l.reader.u32();
            let member = find_member_mut(l.package, id);
            if member.is_null() || (*member).source_xtra != 2 || !(*member).vector_shape.is_null() {
                return l
                    .reader
                    .fail("vector shape member is missing, repeated or not a vector");
            }
            let v = l.allocate::<dg_vector_shape_t>(1);
            if v.is_null() {
                return false;
            }
            let vertices = usize::from(l.reader.u16());
            let flags = l.reader.u8();
            let reserved = l.reader.u8();
            (*v).stroke_width = l.reader.f64();
            (*v).stroke = l.reader.u32();
            (*v).fill = l.reader.u32();
            let has_handles = (flags & 8) != 0;
            let payload_bytes = vertices * (16 + if has_handles { 33 } else { 0 });
            if !(2..=1024).contains(&vertices)
                || flags > 15
                || reserved != 0
                || !(*v).stroke_width.is_finite()
                || (*v).stroke_width < 0.0
                || (*v).stroke_width > 255.0
                || (*v).stroke > 0xffffff
                || (*v).fill > 0xffffff
                || !l.reader.need(payload_bytes)
            {
                return l.reader.fail("invalid vector shape properties");
            }
            let points = l.allocate::<f64>(vertices * 2);
            if points.is_null() {
                return false;
            }
            for k in 0..vertices * 2 {
                if l.reader.failed {
                    break;
                }
                let c = l.reader.f64();
                *points.add(k) = c;
                if !c.is_finite() || c.abs() > 65535.0 {
                    return l.reader.fail("invalid vector shape coordinate");
                }
            }
            if has_handles {
                let handles = l.allocate::<f64>(vertices * 4);
                let hflags = l.allocate::<u8>(vertices);
                if handles.is_null() || hflags.is_null() {
                    return false;
                }
                let mut point_count = 0;
                for k in 0..vertices {
                    if l.reader.failed {
                        break;
                    }
                    let mask = l.reader.u8();
                    if mask > 4 {
                        return l.reader.fail("invalid vector handle mask");
                    }
                    point_count += usize::from(mask != 4);
                    *hflags.add(k) = mask;
                    for j in 0..4usize {
                        let c = l.reader.f64();
                        if !c.is_finite() || c.abs() > 65535.0 {
                            return l.reader.fail("invalid vector handle coordinate");
                        }
                        *handles.add(k * 4 + j) = c;
                    }
                }
                if point_count < 2 {
                    return l.reader.fail("invalid vector vertex count");
                }
                (*v).handles = handles;
                (*v).handle_flags = hflags;
            }
            (*v).vertex_count = vertices as u16;
            (*v).vertices = points;
            (*v).filled = (flags & 1) != 0;
            (*v).closed = (flags & 2) != 0;
            (*v).fixed_reg_point = (flags & 4) != 0;
            (*member).vector_shape = v;
        }
        if !l.reader.failed && l.reader.at != l.reader.data.len() {
            return l.reader.fail("trailing vector shape bytes");
        }
        !l.reader.failed
    }
}

unsafe fn load_transitions(l: &mut Loader<'_>) -> bool {
    unsafe {
        let records = l.reader.count(12, 65535, "transition cast") as usize;
        for _ in 0..records {
            if l.reader.failed {
                break;
            }
            let id = l.reader.u32();
            let mut member: *mut dg_member_t = core::ptr::null_mut();
            let pkg = &*l.package;
            for mv in 0..pkg.movie_count as usize {
                let owner = &*(*pkg.registry.add(mv));
                if u32::from(owner.id) != dg_id_file(id) {
                    continue;
                }
                for k in 0..usize::from(owner.member_count) {
                    if (*owner.members.add(k)).id == id {
                        member = owner.members.add(k) as *mut dg_member_t;
                        break;
                    }
                }
                if !member.is_null() {
                    break;
                }
            }
            let duration = l.reader.u16();
            let ty = l.reader.u8();
            let chunk = l.reader.u8();
            let area = l.reader.u8();
            let reserved = l.reader.u8() | l.reader.u8() | l.reader.u8();
            if member.is_null()
                || (*member).type_ != 14
                || (*member).transition_present
                || ty > 52
                || area > 1
                || reserved != 0
            {
                return l
                    .reader
                    .fail("invalid, repeated or absent transition cast member");
            }
            (*member).transition_ms = duration;
            (*member).transition_type = ty;
            (*member).transition_chunk = chunk;
            (*member).transition_area = area;
            (*member).transition_present = true;
        }
        if !l.reader.failed && l.reader.at != l.reader.data.len() {
            return l.reader.fail("trailing transition cast bytes");
        }
        !l.reader.failed
    }
}

unsafe fn load_rich(l: &mut Loader<'_>) -> bool {
    unsafe {
        let prof = l.profile();
        let records = l.reader.count(24, 65535, "rich text member") as usize;
        if dg_p_modern(&prof) && !dg_p_d5(&prof) {
            for _ in 0..records {
                if l.reader.failed {
                    break;
                }
                let id = l.reader.u32();
                let member = find_member_mut(l.package, id);
                let runs = usize::from(l.reader.u16());
                let reserved = l.reader.u16();
                if member.is_null()
                    || ((*member).type_ != 3 && (*member).type_ != 7)
                    || !(*member).text_formats.is_null()
                    || runs == 0
                    || runs > 4096
                    || reserved != 0
                    || !l.reader.need(runs * 16)
                {
                    return l
                        .reader
                        .fail("invalid, repeated or absent rich text member");
                }
                let mut extent = 0u32;
                for &b in cstr_bytes((*member).text) {
                    if (b & 0xc0) != 0x80 {
                        extent += if b >= 0xf0 { 2 } else { 1 };
                    }
                }
                let formats = l.allocate::<dg_text_format_t>(runs);
                if formats.is_null() {
                    return false;
                }
                for j in 0..runs {
                    if l.reader.failed {
                        break;
                    }
                    let run = &mut *formats.add(j);
                    run.offset = l.reader.u32();
                    run.font = l.reader.u8();
                    run.size = l.reader.u8();
                    run.face = l.reader.u8();
                    run.align = l.reader.u8();
                    run.ascent = l.reader.u16() as i16;
                    run.line_height = l.reader.u16() as i16;
                    run.rgb = l.reader.u32();
                    if run.offset > extent
                        || (j == 0 && run.offset != 0)
                        || (j != 0 && run.offset <= (*formats.add(j - 1)).offset)
                        || run.face > 15
                        || run.align > 3
                        || run.line_height < 0
                        || run.rgb > 0xffffff
                    {
                        return l.reader.fail("invalid rich text format run");
                    }
                }
                (*member).text_format_count = runs as u16;
                (*member).text_formats = formats;
            }
        } else if records != 0 {
            return l
                .reader
                .fail("rich text runs require a modern Director profile");
        }
        if !l.reader.failed && l.reader.at != l.reader.data.len() {
            return l.reader.fail("trailing rich text format bytes");
        }
        !l.reader.failed
    }
}

unsafe fn load_spacing(l: &mut Loader<'_>) -> bool {
    unsafe {
        let prof = l.profile();
        let records = l.reader.count(12, 268_431_360, "character spacing run") as usize;
        if dg_p_modern(&prof) && !dg_p_d5(&prof) {
            for _ in 0..records {
                if l.reader.failed {
                    break;
                }
                let id = l.reader.u32();
                let offset = l.reader.u32();
                let spacing = l.reader.u16() as i16;
                let reserved = l.reader.u16();
                let member = find_member_mut(l.package, id);
                if member.is_null()
                    || (*member).text_formats.is_null()
                    || spacing == 0
                    || reserved != 0
                {
                    return l.reader.fail("invalid or absent character spacing member");
                }
                let mut run: *mut dg_text_format_t = core::ptr::null_mut();
                let mut first = 0usize;
                let mut end = usize::from((*member).text_format_count);
                while first < end {
                    let middle = first + (end - first) / 2;
                    let key = (*(*member).text_formats.add(middle)).offset;
                    if key == offset {
                        run = (*member).text_formats.add(middle) as *mut dg_text_format_t;
                        break;
                    }
                    if key < offset {
                        first = middle + 1;
                    } else {
                        end = middle;
                    }
                }
                if run.is_null() || (*run).char_spacing != 0 {
                    return l.reader.fail("absent or repeated character spacing run");
                }
                (*run).char_spacing = spacing;
            }
        } else if records != 0 {
            return l
                .reader
                .fail("character spacing requires a modern Director profile");
        }
        if !l.reader.failed && l.reader.at != l.reader.data.len() {
            return l.reader.fail("trailing character spacing bytes");
        }
        !l.reader.failed
    }
}

unsafe fn load_text_boxes(l: &mut Loader<'_>) -> bool {
    unsafe {
        let prof = l.profile();
        let records = l.reader.count(12, 65535, "text box member") as usize;
        if dg_p_cap_text_box(&prof) {
            for _ in 0..records {
                if l.reader.failed {
                    break;
                }
                let id = l.reader.u32();
                let member = find_member_mut(l.package, id);
                let ty = l.reader.u8();
                let margin = l.reader.u8();
                let border = l.reader.u8();
                let shadow = l.reader.u8();
                let wrap = l.reader.u8();
                let red = l.reader.u8();
                let green = l.reader.u8();
                let blue = l.reader.u8();
                if member.is_null()
                    || ((*member).type_ != 3 && (*member).type_ != 7)
                    || (*member).text_box_present
                    || !(1..=4).contains(&ty)
                    || wrap > 1
                {
                    return l
                        .reader
                        .fail("invalid, repeated or absent text box member");
                }
                (*member).text_box_present = true;
                (*member).text_box_type = ty;
                (*member).text_margin = margin;
                (*member).text_border = border;
                (*member).text_box_shadow = shadow;
                (*member).text_word_wrap = wrap != 0;
                (*member).text_box_bg =
                    (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
            }
        } else if records != 0 {
            return l
                .reader
                .fail("text box metadata requires extended text services");
        }
        if !l.reader.failed && l.reader.at != l.reader.data.len() {
            return l.reader.fail("trailing text box bytes");
        }
        !l.reader.failed
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_package_free(p: *mut dg_package_t) {
    unsafe {
        if p.is_null() {
            return;
        }
        for i in 0..(*p).block_count as usize {
            c_free(*(*p).blocks.add(i) as *mut u8);
        }
        c_free((*p).blocks as *mut u8);
        c_free((*p).bytes);
        core::ptr::write_bytes(p, 0, 1);
    }
}

#[derive(Clone, Copy, Default)]
struct Section {
    offset: usize,
    length: usize,
    present: bool,
}

const META: usize = 0;
const STRS: usize = 1;
const CODE: usize = 2;
const SYMB: usize = 3;
const GLOB: usize = 4;
const MOVI: usize = 5;
const VECT: usize = 6;
const TRAN: usize = 7;
const RICH: usize = 8;
const RSPC: usize = 9;
const TBOX: usize = 10;
const SECTIONS: usize = 11;

const TAGS: [[u8; 4]; SECTIONS] = [
    *b"META", *b"STRS", *b"CODE", *b"SYMB", *b"GLOB", *b"MOVI", *b"VECT", *b"TRAN", *b"RICH",
    *b"RSPC", *b"TBOX",
];

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_package_load(
    p: *mut dg_package_t,
    data: *const u8,
    length: usize,
    abi: *const u8,
    error: *mut c_char,
    error_size: usize,
) -> bool {
    unsafe {
        core::ptr::write_bytes(p, 0, 1);
        if !error.is_null() && error_size != 0 {
            *error = 0;
        }
        let slice = if data.is_null() || length == 0 {
            &[][..]
        } else {
            core::slice::from_raw_parts(data, length)
        };
        let mut header = Reader::new(slice, error, error_size);
        if length < 32 || &slice[..4] != b"D64P" {
            return header.fail("not a Director64 package");
        }
        header.at = 4;
        let format = u32::from(header.u16());
        let version = header.u16();
        let flags = u32::from(header.u16());
        let sections = usize::from(header.u16());
        if format != DG_PACKAGE_FORMAT {
            return header.fail(&format!(
                "package format {format}; this runtime reads {DG_PACKAGE_FORMAT}"
            ));
        }
        let known_version = matches!(version, 500 | 600 | 700 | 800 | 850 | 1000);
        let extended = (flags & 1) != 0;
        let full_engine = (flags & 2) != 0;
        if !known_version || (flags & !3) != 0 || (full_engine && !extended) {
            return header.fail(&format!(
                "unsupported package profile D{version} flags {flags}"
            ));
        }
        (*p).profile = dg_profile_t {
            version,
            extended_d6: extended,
            full_engine,
            d85: version == 850,
            stage_width: if version >= 850 { 800 } else { 640 },
            stage_height: if version >= 850 { 600 } else { 480 },
            source_cursor_mask: 0,
            color_depth: 0,
            stream_paths: false,
            save_slot_bytes: 65536,
            media_root: core::ptr::null(),
        };
        let abi_slice = core::slice::from_raw_parts(abi, DG_PACKAGE_ABI_BYTES as usize);
        if &slice[12..12 + DG_PACKAGE_ABI_BYTES as usize] != abi_slice {
            return header.fail("package compiled for a different runtime ABI");
        }
        header.at = 32;
        if !header.need(sections * 12) {
            return false;
        }
        let mut table = [Section::default(); SECTIONS];
        for _ in 0..sections {
            let mut tag = [0u8; 4];
            tag.copy_from_slice(&slice[header.at..header.at + 4]);
            header.at += 4;
            let offset = header.u32() as usize;
            let size = header.u32() as usize;
            if offset < 32 + sections * 12 || offset > length || size > length - offset {
                let ts = String::from_utf8_lossy(&tag);
                return header.fail(&format!("section {ts} outside the package"));
            }
            for k in 0..SECTIONS {
                if tag == TAGS[k] {
                    if table[k].present {
                        let ts = String::from_utf8_lossy(&tag);
                        return header.fail(&format!("section {ts} repeated"));
                    }
                    table[k] = Section {
                        offset,
                        length: size,
                        present: true,
                    };
                }
            }
        }
        for k in META..=MOVI {
            if !table[k].present {
                let ts = String::from_utf8_lossy(&TAGS[k]);
                return header.fail(&format!("section {ts} missing"));
            }
        }
        let owned = c_malloc(length);
        if owned.is_null() {
            return header.fail("out of memory");
        }
        core::ptr::copy_nonoverlapping(data, owned, length);
        (*p).bytes = owned;
        (*p).length = length;
        let bytes = core::slice::from_raw_parts(owned, length);
        if table[STRS].length == 0 || bytes[table[STRS].offset + table[STRS].length - 1] != 0 {
            dg_package_free(p);
            return header.fail("string pool is not terminated");
        }

        let mut l = Loader {
            package: p,
            reader: Reader::new(
                &bytes[table[SYMB].offset..table[SYMB].offset + table[SYMB].length],
                error,
                error_size,
            ),
            strings: owned.add(table[STRS].offset) as *const c_char,
            strings_length: table[STRS].length,
            code: owned.add(table[CODE].offset),
            code_length: table[CODE].length,
        };

        let symbols = l.reader.count(4, u32::from(u16::MAX), "symbol") as usize;
        let buckets = l.reader.u32() as usize;
        if !l.reader.failed && (buckets == 0 || (buckets & (buckets - 1)) != 0 || buckets > 65536) {
            l.reader.fail(&format!("symbol bucket count {buckets}"));
        }
        let sym_text = l.string_list(symbols);
        let starts = l.allocate::<u16>(buckets + 1);
        if !starts.is_null() {
            for i in 0..=buckets {
                let start = l.reader.u32() as usize;
                if start > symbols || (i != 0 && start < usize::from(*starts.add(i - 1))) {
                    l.reader.fail("symbol bucket outside the table");
                }
                *starts.add(i) = start as u16;
            }
        }
        if !l.reader.failed && (*starts != 0 || usize::from(*starts.add(buckets)) != symbols) {
            l.reader.fail("symbol buckets do not cover the table");
        }
        (*p).symbols = lb_symbol_table_t {
            text: sym_text,
            count: symbols as u32,
            buckets: starts,
            bucket_count: buckets as u32,
        };

        if !l.reader.failed {
            l.reader = Reader::new(
                &bytes[table[GLOB].offset..table[GLOB].offset + table[GLOB].length],
                error,
                error_size,
            );
            (*p).global_count = l.reader.count(4, LV_GLOBALS, "global");
            (*p).globals = l.string_list((*p).global_count as usize) as *mut *const c_char;
        }

        if !l.reader.failed {
            l.reader = Reader::new(
                &bytes[table[MOVI].offset..table[MOVI].offset + table[MOVI].length],
                error,
                error_size,
            );
            let mcount = l.reader.count(16, 4095, "movie");
            (*p).movie_count = mcount;
            let registry = l.allocate::<*const dg_movie_t>(mcount as usize);
            let pool_counts = l.allocate::<u32>((mcount as usize) * 2);
            (*p).registry = registry;
            (*p).pool_counts = pool_counts;
            if !registry.is_null() && !pool_counts.is_null() {
                for i in 0..mcount as usize {
                    if l.reader.failed {
                        break;
                    }
                    let code_obj = l.allocate::<lv_movie_t>(1);
                    let movie_obj = l.allocate::<dg_movie_t>(1);
                    if code_obj.is_null() || movie_obj.is_null() {
                        break;
                    }
                    (*code_obj).name = l.string();
                    let mut pools = [0u32; 2];
                    if load_handlers(&mut l, code_obj, (*p).global_count, &mut pools)
                        && load_scene(&mut l, movie_obj, mcount)
                    {
                        *pool_counts.add(2 * i) = pools[0];
                        *pool_counts.add(2 * i + 1) = pools[1];
                        if usize::from((*movie_obj).id) != i + 1 {
                            let cname = String::from_utf8_lossy(cstr_bytes((*code_obj).name));
                            l.reader.fail(&format!(
                                "movie {cname} has id {} at position {}",
                                (*movie_obj).id,
                                i + 1
                            ));
                        }
                        (*movie_obj).code = code_obj;
                        *registry.add(i) = movie_obj;
                    }
                }
            }
            if !l.reader.failed && l.reader.at != l.reader.data.len() {
                l.reader.fail("trailing bytes after the last movie");
            }
        }

        if !l.reader.failed && table[VECT].present && dg_p_d10(&(*p).profile) {
            l.reader = Reader::new(
                &bytes[table[VECT].offset..table[VECT].offset + table[VECT].length],
                error,
                error_size,
            );
            load_vectors(&mut l);
        }
        if !l.reader.failed && table[TRAN].present {
            l.reader = Reader::new(
                &bytes[table[TRAN].offset..table[TRAN].offset + table[TRAN].length],
                error,
                error_size,
            );
            load_transitions(&mut l);
        }
        if !l.reader.failed && table[RICH].present {
            l.reader = Reader::new(
                &bytes[table[RICH].offset..table[RICH].offset + table[RICH].length],
                error,
                error_size,
            );
            load_rich(&mut l);
        }
        if !l.reader.failed && table[RSPC].present {
            l.reader = Reader::new(
                &bytes[table[RSPC].offset..table[RSPC].offset + table[RSPC].length],
                error,
                error_size,
            );
            load_spacing(&mut l);
        }
        if !l.reader.failed && table[TBOX].present {
            l.reader = Reader::new(
                &bytes[table[TBOX].offset..table[TBOX].offset + table[TBOX].length],
                error,
                error_size,
            );
            load_text_boxes(&mut l);
        }

        if l.reader.failed {
            dg_package_free(p);
            return false;
        }

        for i in 0..(*p).movie_count as usize {
            let m = &*(*(*p).registry.add(i));
            for k in 0..usize::from(m.member_count) {
                let file = dg_id_file((*m.members.add(k)).id);
                if file != u32::from(m.id) && file > (*p).movie_count {
                    dg_package_free(p);
                    return header.fail("member reference outside the package");
                }
            }
        }
        true
    }
}
