//! Synthetic Ogg Opus source-bounds verification tool (Rust port of
//! `tests/native/opus_source_tool.c`).
//!
//! Invoked with a single path argument to an FFmpeg-encoded Ogg Opus file;
//! verifies `opus_source`, `sound_source_bounds`, `wav_duration`, and
//! truncation rejection, then prints `{"rate":<u32>,"frames":<u32>}`.

use std::env;
use std::fs;

use director64_android::decode::{
    new_sound, opus_source, sound_release, sound_source_bounds, wav_duration,
};

fn main() {
    let args: Vec<String> = env::args().collect();
    assert_eq!(args.len(), 2, "usage: opus_source_tool <path.ogg>");
    let bytes = fs::read(&args[1]).expect("failed to read ogg file");
    assert!(!bytes.is_empty(), "ogg file must be non-empty");

    let mut rate: u32 = 0;
    let mut frames: u32 = 0;
    unsafe {
        assert!(opus_source(
            bytes.as_ptr(),
            bytes.len(),
            &mut rate,
            &mut frames
        ));
        let decoded_frames = ((frames as u64) * 48000 / (rate as u64) + 1) as u32;
        let mut decoded = new_sound(2, 48000, decoded_frames);
        assert!(!decoded.is_null());
        for i in 0..((*decoded).frames as usize) {
            *(*decoded).pcm.add(i * 2) = 1234;
            *(*decoded).pcm.add(i * 2 + 1) = -2345;
        }
        decoded = sound_source_bounds(decoded, bytes.as_ptr(), bytes.len());
        assert!(!decoded.is_null());
        assert_eq!((*decoded).rate, rate);
        assert_eq!((*decoded).frames, frames);
        for i in 0..(frames as usize) {
            assert_eq!(*(*decoded).pcm.add(i * 2), 1234);
            assert_eq!(*(*decoded).pcm.add(i * 2 + 1), -2345);
        }
        assert_eq!(
            wav_duration(bytes.as_ptr(), bytes.len()),
            (frames as f64) / (rate as f64)
        );
        // Truncation never yields trusted source sample metadata.
        let limit = 60.min(bytes.len());
        for n in 0..limit {
            assert!(!opus_source(bytes.as_ptr(), n, &mut rate, &mut frames));
        }
        println!(
            "{{\"rate\":{},\"frames\":{}}}",
            (*decoded).rate,
            (*decoded).frames
        );
        sound_release(decoded);
    }
}
