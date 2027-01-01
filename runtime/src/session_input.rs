//! Session-level input translation (notice dismissal, right-mouse movie map,
//! C-button arrow keys, key-field global check, Mac virtual key codes).
//!
//! Replaces `runtime/session/session_input.c`.

use core::ffi::c_char;

use crate::c_abi::{
    INPUT_A, INPUT_B, INPUT_C_DOWN, INPUT_C_LEFT, INPUT_C_RIGHT, INPUT_C_UP, INPUT_START,
    dg_key, dg_runtime_t, input_sample_t, lv_cstr, lv_global_id,
};
use crate::c_helpers::{cstr_eq_ci_ptr, cstr_eq_ptr};

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_session_input(
    d: *mut dg_runtime_t,
    sample: *const input_sample_t,
    right_mouse_movie: *const c_char,
) -> bool {
    unsafe {
        let d = &mut *d;
        let sample = &*sample;
        let buttons = if sample.connected {
            u32::from(sample.buttons)
        } else {
            0
        };
        d.right_mouse_down = false;
        if d.notice[0] != 0 {
            let dismiss = buttons & (INPUT_A | INPUT_B | INPUT_START);
            if dismiss == 0 {
                d.notice_armed = true;
            }
            if dismiss != 0 && d.notice_armed {
                d.notice[0] = 0;
                d.notice_armed = false;
                d.await_release = true;
            }
            return false;
        }
        if !right_mouse_movie.is_null()
            && !d.await_release
            && !d.movie.is_null()
            && cstr_eq_ptr((*(*d.movie).code).name, right_mouse_movie)
        {
            d.right_mouse_down = (buttons & INPUT_B) != 0;
        }
        true
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_session_pad_arrows(
    d: *mut dg_runtime_t,
    sample: *const input_sample_t,
    movie: *const c_char,
    owned: *mut u32,
) {
    unsafe {
        let mut wanted = [0u32; 4];
        let mut chars = [0u8; 128];
        if !movie.is_null()
            && !(*d).movie.is_null()
            && cstr_eq_ptr((*(*(*d).movie).code).name, movie)
        {
            const PRIMARY: [u32; 4] = [INPUT_C_UP, INPUT_C_RIGHT, INPUT_C_DOWN, INPUT_C_LEFT];
            const ARROWS: [usize; 4] = [126, 124, 125, 123];
            const ARROW_CHARS: [u8; 4] = [30, 29, 31, 28];
            let s = &*sample;
            for i in 0..4 {
                let code = ARROWS[i];
                if s.connected && (u32::from(s.buttons) & PRIMARY[i]) != 0 {
                    wanted[code >> 5] |= 1u32 << (code & 31);
                    chars[code] = ARROW_CHARS[i];
                }
            }
        }
        let owned_slice = core::slice::from_raw_parts_mut(owned, 4);
        for code in 0..128usize {
            let bit = 1u32 << (code & 31);
            if ((owned_slice[code >> 5] | wanted[code >> 5]) & bit) != 0 {
                if crate::diagnostics::recording() {
                    crate::diagnostics::input(
                        format!(
                            "key {code} {} {}",
                            chars[code],
                            u8::from(wanted[code >> 5] & bit != 0)
                        ),
                        false,
                    );
                }
                dg_key(
                    d,
                    code as u32,
                    u32::from(chars[code]),
                    (wanted[code >> 5] & bit) != 0,
                );
            }
        }
        owned_slice.copy_from_slice(&wanted);
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn dg_session_key_field_global(
    d: *mut dg_runtime_t,
    sprite: u32,
    movie: *const c_char,
    target_sprite: u32,
    global_name: *const c_char,
    expected_value: *const c_char,
) -> bool {
    unsafe {
        let dr = &*d;
        if sprite != target_sprite
            || dr.movie.is_null()
            || !cstr_eq_ptr((*(*dr.movie).code).name, movie)
        {
            return false;
        }
        let id = lv_global_id(dr.values, global_name);
        if id < 0 {
            return false;
        }
        let val = (*dr.values).globals[id as usize];
        cstr_eq_ci_ptr(lv_cstr(dr.values, val), expected_value)
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn dg_session_typed_key_code(mut c: u32) -> u32 {
    const LETTERS: [u8; 26] = [
        0, 11, 8, 2, 14, 3, 5, 4, 34, 38, 40, 37, 46, 45, 31, 35, 12, 15, 1, 17, 32, 9, 13, 7,
        16, 6,
    ];
    if (b'a' as u32..=b'z' as u32).contains(&c) {
        c -= (b'a' - b'A') as u32;
    }
    if (b'A' as u32..=b'Z' as u32).contains(&c) {
        return u32::from(LETTERS[(c - b'A' as u32) as usize]);
    }
    match c {
        8 => 51,
        13 => 36,
        32 => 49, // ' '
        45 => 27, // '-'
        _ => 18,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_virtual_key_codes() {
        assert_eq!(dg_session_typed_key_code(b'a' as u32), 0);
        assert_eq!(dg_session_typed_key_code(b'Z' as u32), 6);
        assert_eq!(dg_session_typed_key_code(8), 51);
        assert_eq!(dg_session_typed_key_code(13), 36);
        assert_eq!(dg_session_typed_key_code(b' ' as u32), 49);
        assert_eq!(dg_session_typed_key_code(b'-' as u32), 27);
    }
}
