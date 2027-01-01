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
    pub movie_paths: &'static [(&'static [u8], &'static [u8], &'static [u8])],
    pub movie_sizes: &'static [(&'static [u8], u16, u16)],
    pub stream_names: &'static [&'static [u8]],
    pub absent_streams: &'static [&'static [u8]],
    pub system_win_4_bit_assets: &'static [&'static [u8]],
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

impl GameProfile {
    pub fn movie_directory(&self, movie: &[u8]) -> Option<&'static [u8]> {
        if let Some(path) = self.movie_path {
            return Some(path);
        }
        if let Some((_, folder, _)) = self
            .movie_paths
            .iter()
            .find(|(name, _, _)| name.strip_suffix(&[0]) == Some(movie))
        {
            return Some(*folder);
        }
        if let Some(split) = movie.windows(2).position(|bytes| bytes == b"__")
            && let Some((_, folder)) = self
                .movie_folders
                .iter()
                .find(|(name, _)| name.strip_suffix(&[0]) == Some(&movie[..split]))
        {
            return Some(*folder);
        }
        self.stream_root
    }

    /// Match an authored Joliet name before truncating to an ISO 8.3 stem.
    /// Folder-qualified registries resolve their own long names directly.
    pub fn unqualified_movie(&self, stem: &[u8]) -> Option<&'static [u8]> {
        let mut matches = self.movie_paths.iter().filter_map(|(name, _, path)| {
            let name = name.strip_suffix(&[0])?;
            if !name.ends_with(b".DXR") || name.windows(2).any(|p| p == b"__") {
                return None;
            }
            let file = path.rsplit(|c| *c == b'\\').next()?;
            let dot = file.iter().rposition(|c| *c == b'.')?;
            file[..dot].eq_ignore_ascii_case(stem).then_some(name)
        });
        let name = matches.next()?;
        matches.next().is_none().then_some(name)
    }

    pub fn movie_size(&self, movie: &[u8]) -> Option<(i32, i32)> {
        self.movie_sizes.iter().find_map(|(name, width, height)| {
            (name.strip_suffix(&[0]) == Some(movie)).then_some((i32::from(*width), i32::from(*height)))
        })
    }

    pub fn source_filename(&self, registry_name: &[u8]) -> Option<&'static [u8]> {
        self.movie_paths.iter().find_map(|(name, _, filename)| {
            (name.strip_suffix(&[0]) == Some(registry_name)).then_some(*filename)
        })
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authored_path_lookup_uses_the_requested_score_or_cast() {
        let profile = GameProfile {
            movie_path: None,
            stream_root: Some(b"C:\\DATA\\\0"),
            movie_folders: &[(b"ROOM\0", b"C:\\DATA\\ROOM\\\0")],
            movie_paths: &[
                (
                    b"HOST.DXR\0",
                    b"C:\\DATA\\ROOM\\\0",
                    b"C:\\DATA\\ROOM\\host.dir\0",
                ),
                (b"CHILD.DXR\0", b"C:\\DATA\\\0", b"C:\\DATA\\dialog.dcr\0"),
                (b"SHARED.CXT\0", b"C:\\DATA\\\0", b"C:\\DATA\\shared.cst\0"),
            ],
            ..COMPILED_GAME_PROFILE
        };
        assert_eq!(
            profile.movie_directory(b"HOST.DXR"),
            Some(b"C:\\DATA\\ROOM\\\0".as_slice())
        );
        assert_eq!(
            profile.movie_directory(b"CHILD.DXR"),
            Some(b"C:\\DATA\\\0".as_slice())
        );
        assert_eq!(
            profile.source_filename(b"SHARED.CXT"),
            Some(b"C:\\DATA\\shared.cst\0".as_slice())
        );
        assert_eq!(
            profile.movie_directory(b"ROOM__MISSING.DXR"),
            Some(b"C:\\DATA\\ROOM\\\0".as_slice())
        );
        assert_eq!(profile.source_filename(b"ROOM__MISSING.DXR"), None);
        assert_eq!(
            profile.unqualified_movie(b"DIALOG"),
            Some(b"CHILD.DXR".as_slice())
        );
        assert_eq!(profile.unqualified_movie(b"shared"), None);
        assert_eq!(profile.unqualified_movie(b"missing"), None);
    }
}
