//! Per-game runtime profile configuration.
//!
//! Replaces the legacy generated `game_profile.h` C macros and per-game `-D`
//! preprocessor flags. When `DIRECTOR64_PROFILE_RS` is set at build time
//! (by `web.py` or `android.py`), `build.rs` embeds that game's profile into
//! `COMPILED_GAME_PROFILE`. Tests and host tools can also install a custom
//! profile at runtime via `set_active_profile`.

use core::sync::atomic::{AtomicPtr, Ordering};

#[derive(Clone, Copy)]
pub enum KeyFieldProfile {
    None,
    Sprite {
        movie: &'static [u8],
        sprite: u32,
        global: &'static [u8],
        value: &'static [u8],
    },
    Member {
        movie: &'static [u8],
        member: &'static [u8],
        frames: &'static [u32],
    },
}

/// Complete game profile (all byte slices are NUL-terminated C strings in
/// Windows-1252 / ASCII encoding, matching the legacy `game_profile.h` literals).
#[derive(Clone, Copy)]
pub struct GameProfile {
    pub entry_movie: &'static [u8],
    pub abi: [u8; 16],
    pub save_slot_bytes: u32,
    pub save_paths: bool,
    pub saves: &'static [&'static [u8]],
    pub files: &'static [(&'static [u8], &'static [u8])],
    pub folders: &'static [(&'static [u8], &'static [u8])],
    pub movie_folders: &'static [(&'static [u8], &'static [u8])],
    pub stream_root: Option<&'static [u8]>,
    pub movie_paths: &'static [(&'static [u8], &'static [u8])],
    pub stream_names: &'static [&'static [u8]],
    pub long_date: Option<&'static [u8]>,
    pub movie_path: Option<&'static [u8]>,
    pub data_folder: Option<&'static [u8]>,
    pub right_mouse_movie: Option<&'static [u8]>,
    pub pad_arrows_movie: Option<&'static [u8]>,
    pub key_field: KeyFieldProfile,
    pub stream_paths: bool,
    pub media_root: Option<&'static [u8]>,
    pub color_depth: u32,
    pub stage_width: u32,
    pub stage_height: u32,
    pub source_cursor_mask: u32,
    pub image_budget: usize,
}

include!(concat!(env!("OUT_DIR"), "/game_profile.rs"));

static ACTIVE_PROFILE: AtomicPtr<GameProfile> = AtomicPtr::new(core::ptr::null_mut());

#[inline]
pub fn active_profile() -> &'static GameProfile {
    let ptr = ACTIVE_PROFILE.load(Ordering::Acquire);
    if ptr.is_null() {
        &COMPILED_GAME_PROFILE
    } else {
        // SAFETY: `set_active_profile` only accepts `&'static GameProfile`.
        unsafe { &*ptr }
    }
}

pub fn set_active_profile(profile: Option<&'static GameProfile>) {
    let ptr = match profile {
        Some(p) => (p as *const GameProfile) as *mut GameProfile,
        None => core::ptr::null_mut(),
    };
    ACTIVE_PROFILE.store(ptr, Ordering::Release);
}
