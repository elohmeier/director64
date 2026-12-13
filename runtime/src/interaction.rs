//! Single-controller and absolute-pointer stage input state.
//!
//! Replaces `runtime/interaction/input.c`.

pub const INPUT_ONE: i32 = 65536;
pub const DEFAULT_SCREEN_W: i32 = 640;
pub const DEFAULT_SCREEN_H: i32 = 480;

pub const INPUT_A: u16 = 1 << 0;
pub const INPUT_B: u16 = 1 << 1;
pub const INPUT_LEFT: u16 = 1 << 2;
pub const INPUT_RIGHT: u16 = 1 << 3;
pub const INPUT_UP: u16 = 1 << 4;
pub const INPUT_DOWN: u16 = 1 << 5;
pub const INPUT_START: u16 = 1 << 6;
pub const INPUT_C_LEFT: u16 = 1 << 7;
pub const INPUT_C_RIGHT: u16 = 1 << 8;
pub const INPUT_C_UP: u16 = 1 << 9;
pub const INPUT_C_DOWN: u16 = 1 << 10;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct input_sample_t {
    pub connected: bool,
    pub buttons: u16,
    pub stick_x: i8,
    pub stick_y: i8,
    pub pointer_absolute: bool,
    pub pointer_x: i32,
    pub pointer_y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct input_state_t {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub held: u16,
    pub pressed: u16,
    pub released: u16,
    pub connected: bool,
}

fn stage_w(state: &input_state_t) -> i32 {
    if state.width > 0 {
        state.width
    } else {
        DEFAULT_SCREEN_W
    }
}

fn stage_h(state: &input_state_t) -> i32 {
    if state.height > 0 {
        state.height
    } else {
        DEFAULT_SCREEN_H
    }
}

pub fn center(state: &mut input_state_t) {
    state.x = (stage_w(state) / 2) * INPUT_ONE;
    state.y = (stage_h(state) / 2) * INPUT_ONE;
}

pub fn set_stage(state: &mut input_state_t, width: i32, height: i32) {
    state.width = if width > 0 { width } else { DEFAULT_SCREEN_W };
    state.height = if height > 0 { height } else { DEFAULT_SCREEN_H };
}

pub fn init_stage(state: &mut input_state_t, width: i32, height: i32) {
    *state = input_state_t {
        width: if width > 0 { width } else { 640 },
        height: if height > 0 { height } else { 480 },
        ..input_state_t::default()
    };
    center(state);
}

pub fn update(state: &mut input_state_t, sample: &input_sample_t) {
    let buttons = if sample.connected { sample.buttons } else { 0 };
    state.pressed = buttons & !state.held;
    state.released = state.held & !buttons;
    state.held = buttons;
    state.connected = sample.connected;
    if !sample.connected {
        return;
    }

    let mut x = i64::from(state.x);
    let mut y = i64::from(state.y);
    if sample.pointer_absolute {
        x = i64::from(sample.pointer_x);
        y = i64::from(sample.pointer_y);
    } else {
        let scale = i64::from(INPUT_ONE * 11 / 100);
        if sample.stick_x > 8 || sample.stick_x < -8 {
            x += i64::from(sample.stick_x) * scale;
        }
        if sample.stick_y > 8 || sample.stick_y < -8 {
            y -= i64::from(sample.stick_y) * scale;
        }
        if (buttons & INPUT_LEFT) != 0 {
            x -= i64::from(5 * INPUT_ONE);
        }
        if (buttons & INPUT_RIGHT) != 0 {
            x += i64::from(5 * INPUT_ONE);
        }
        if (buttons & INPUT_UP) != 0 {
            y -= i64::from(5 * INPUT_ONE);
        }
        if (buttons & INPUT_DOWN) != 0 {
            y += i64::from(5 * INPUT_ONE);
        }
    }
    let min_x = i64::from(8 * INPUT_ONE);
    let max_x = i64::from((stage_w(state) - 10) * INPUT_ONE);
    let min_y = i64::from(8 * INPUT_ONE);
    let max_y = i64::from((stage_h(state) - 10) * INPUT_ONE);
    state.x = x.clamp(min_x, max_x) as i32;
    state.y = y.clamp(min_y, max_y) as i32;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn input_center(state: *mut input_state_t) {
    center(unsafe { &mut *state });
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn input_set_stage(state: *mut input_state_t, width: i32, height: i32) {
    set_stage(unsafe { &mut *state }, width, height);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn input_init_stage(state: *mut input_state_t, width: i32, height: i32) {
    init_stage(unsafe { &mut *state }, width, height);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn input_update(state: *mut input_state_t, sample: *const input_sample_t) {
    update(unsafe { &mut *state }, unsafe { &*sample });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_edges_and_clamping() {
        let mut st = input_state_t::default();
        init_stage(&mut st, 800, 600);
        assert_eq!((st.x, st.y), (400 * INPUT_ONE, 300 * INPUT_ONE));
        update(
            &mut st,
            &input_sample_t {
                connected: true,
                buttons: INPUT_A,
                pointer_absolute: true,
                pointer_x: 9999 * INPUT_ONE,
                pointer_y: -100 * INPUT_ONE,
                ..Default::default()
            },
        );
        assert_eq!(st.pressed, INPUT_A);
        assert_eq!(st.x, 790 * INPUT_ONE);
        assert_eq!(st.y, 8 * INPUT_ONE);
    }
}
