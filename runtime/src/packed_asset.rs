//! D64Z packed asset decompression (raw deflate with exact length checks).
//!
//! Replaces `runtime/package/packed_asset.c`.

use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};

/// Inflate a `D64Z` record (4-byte magic + big-endian decoded length + raw deflate).
/// Returns the exact decoded byte count, or `0` on invalid header, capacity,
/// truncation, corruption, or trailing input bytes.
pub fn unpack_asset(data: &[u8], out: &mut [u8]) -> u32 {
    if data.len() < 8 || &data[..4] != b"D64Z" {
        return 0;
    }
    let length = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    if length == 0 || (length as usize) > out.len() {
        return 0;
    }
    let compressed = &data[8..];
    let mut decomp = DecompressorOxide::new();
    // Raw deflate (no zlib wrapper), non-wrapping linear output buffer.
    let (status, in_consumed, out_written) = decompress(
        &mut decomp,
        compressed,
        out,
        0,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    if status == TINFLStatus::Done
        && out_written == length as usize
        && in_consumed == compressed.len()
    {
        length
    } else {
        0
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn d64_unpack_asset(
    data: *const u8,
    size: u32,
    out: *mut u8,
    cap: u32,
) -> u32 {
    if data.is_null() || out.is_null() {
        return 0;
    }
    let src = unsafe { core::slice::from_raw_parts(data, size as usize) };
    let dst = unsafe { core::slice::from_raw_parts_mut(out, cap as usize) };
    unpack_asset(src, dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniz_oxide::deflate::compress_to_vec;

    #[test]
    fn unpacks_exact_and_rejects_trailing_or_short_cap() {
        let raw = b"hello director64 packed asset payload!".repeat(4);
        let deflated = compress_to_vec(&raw, 6);
        let mut blob = Vec::from(&b"D64Z"[..]);
        blob.extend_from_slice(&(raw.len() as u32).to_be_bytes());
        blob.extend_from_slice(&deflated);

        let mut out = vec![0u8; raw.len()];
        assert_eq!(unpack_asset(&blob, &mut out), raw.len() as u32);
        assert_eq!(out, raw);

        // Short capacity rejected.
        let mut short = vec![0u8; raw.len() - 1];
        assert_eq!(unpack_asset(&blob, &mut short), 0);

        // Trailing garbage byte rejected.
        blob.push(0x42);
        assert_eq!(unpack_asset(&blob, &mut out), 0);
    }
}
