//! Vectorized contiguous scanline compositing kernels (bit-exact with scalar).

use crate::director::imaging::{dg_rgba_blend, dg_rgba_ink_v, dg_rgba_mask_ink_w};

/// Bit-exact contiguous blend of opaque source pixels (`force_opaque`) with
/// constant `alpha` (`1..=254`).
#[inline]
pub(crate) fn blend_opaque_span_const(dst: &mut [u32], src: &[u32], alpha: u32) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::blend_opaque_span_const(dst, src, alpha);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        x86::blend_opaque_span_const(dst, src, alpha);
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::blend_opaque_span_const(dst, src, alpha);
        return;
    }
    #[allow(unreachable_code)]
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d = dg_rgba_blend(*d, s & 0xffffff, alpha);
    }
}

/// Bit-exact contiguous per-pixel alpha blend (`plain`, `!force_opaque`, `opacity == 100`).
#[inline]
pub(crate) fn blend_span_alpha(dst: &mut [u32], src: &[u32]) {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        wasm::blend_span_alpha(dst, src);
        return;
    }
    #[cfg(target_arch = "x86_64")]
    {
        x86::blend_span_alpha(dst, src);
        return;
    }
    #[cfg(target_arch = "aarch64")]
    {
        aarch64::blend_span_alpha(dst, src);
        return;
    }
    #[allow(unreachable_code)]
    for (d, &pixel) in dst.iter_mut().zip(src.iter()) {
        let coverage = pixel >> 24;
        if coverage == 0 {
            continue;
        }
        if coverage == 255 {
            *d = pixel;
        } else {
            *d = dg_rgba_blend(*d, pixel & 0xffffff, coverage);
        }
    }
}

/// Bit-exact contiguous per-pixel alpha blend with `opacity < 100` (`alpha_lut`).
#[inline]
pub(crate) fn blend_span_alpha_lut(dst: &mut [u32], src: &[u32], alpha_lut: &[u8; 256]) {
    debug_assert_eq!(dst.len(), src.len());
    let mut i = 0usize;
    let n = dst.len();
    while i + 4 <= n {
        let s0 = src[i];
        let s1 = src[i + 1];
        let s2 = src[i + 2];
        let s3 = src[i + 3];
        if ((s0 | s1 | s2 | s3) & 0xff00_0000) == 0 {
            i += 4;
            continue;
        }
        for k in 0..4 {
            let pixel = src[i + k];
            let coverage = pixel >> 24;
            if coverage != 0 {
                let d = &mut dst[i + k];
                *d = dg_rgba_blend(*d, pixel & 0xffffff, u32::from(alpha_lut[coverage as usize]));
            }
        }
        i += 4;
    }
    while i < n {
        let pixel = src[i];
        let coverage = pixel >> 24;
        if coverage != 0 {
            let d = &mut dst[i];
            *d = dg_rgba_blend(*d, pixel & 0xffffff, u32::from(alpha_lut[coverage as usize]));
        }
        i += 1;
    }
}

/// Bit-exact contiguous Mask9 span blend. Returns the exact count of pixels
/// handled by the opaque-destination `dg_rgba_mask_ink_w` fast path.
#[allow(clippy::too_many_arguments)]
#[inline]
pub(crate) fn mask9_span_fast(
    dst: &mut [u32],
    src: &[u32],
    op_weight: u32,
    identity_color: bool,
    fore: u32,
    back: u32,
    opacity: u32,
) -> u64 {
    debug_assert_eq!(dst.len(), src.len());
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        return wasm::mask9_span_fast(dst, src, op_weight, identity_color, fore, back, opacity);
    }
    #[cfg(target_arch = "x86_64")]
    {
        return x86::mask9_span_fast(dst, src, op_weight, identity_color, fore, back, opacity);
    }
    #[cfg(target_arch = "aarch64")]
    {
        return aarch64::mask9_span_fast(dst, src, op_weight, identity_color, fore, back, opacity);
    }
    #[allow(unreachable_code)]
    mask9_span_scalar(dst, src, op_weight, identity_color, fore, back, opacity)
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn mask9_span_scalar(
    dst: &mut [u32],
    src: &[u32],
    op_weight: u32,
    identity_color: bool,
    fore: u32,
    back: u32,
    opacity: u32,
) -> u64 {
    let mut fast_count = 0u64;
    for (d, &pixel) in dst.iter_mut().zip(src.iter()) {
        let coverage = pixel >> 24;
        if coverage == 0 {
            continue;
        }
        if (*d >> 24) == 255 {
            *d = dg_rgba_mask_ink_w(*d, pixel, coverage, op_weight, identity_color, fore, back);
            fast_count += 1;
        } else {
            *d = dg_rgba_ink_v(true, *d, pixel, 9, coverage, opacity, fore, back);
        }
    }
    fast_count
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
mod wasm {
    use core::arch::wasm32::*;
    use super::mask9_span_scalar;
    use crate::director::imaging::dg_rgba_blend;

    #[inline(always)]
    fn blend_u16x8(d: v128, s: v128, a: v128, inv: v128, c127: v128, c1: v128) -> v128 {
        let t = u16x8_add(u16x8_add(u16x8_mul(s, a), u16x8_mul(d, inv)), c127);
        u16x8_shr(u16x8_add(u16x8_add(t, c1), u16x8_shr(t, 8)), 8)
    }

    #[inline(always)]
    fn mix256_u16x8(s: v128, d: v128, w: v128, c256: v128) -> v128 {
        let inv = u16x8_sub(c256, w);
        u16x8_shr(u16x8_add(u16x8_mul(s, w), u16x8_mul(d, inv)), 8)
    }

    #[inline]
    pub(super) fn blend_opaque_span_const(dst: &mut [u32], src: &[u32], alpha: u32) {
        let n = dst.len();
        let a_v = u16x8_splat(alpha as u16);
        let inv_v = u16x8_splat((255 - alpha) as u16);
        let c127 = u16x8_splat(127);
        let c1 = u16x8_splat(1);
        let alpha_mask = u32x4_splat(0xff00_0000);
        let mut i = 0usize;
        while i + 4 <= n {
            unsafe {
                let dv = v128_load(dst.as_ptr().add(i) as *const v128);
                if u32x4_all_true(u32x4_eq(v128_and(dv, alpha_mask), alpha_mask)) {
                    let sv = v128_load(src.as_ptr().add(i) as *const v128);
                    let d_lo = u16x8_extend_low_u8x16(dv);
                    let d_hi = u16x8_extend_high_u8x16(dv);
                    let s_lo = u16x8_extend_low_u8x16(sv);
                    let s_hi = u16x8_extend_high_u8x16(sv);
                    let r_lo = blend_u16x8(d_lo, s_lo, a_v, inv_v, c127, c1);
                    let r_hi = blend_u16x8(d_hi, s_hi, a_v, inv_v, c127, c1);
                    let packed = v128_or(u8x16_narrow_i16x8(r_lo, r_hi), alpha_mask);
                    v128_store(dst.as_mut_ptr().add(i) as *mut v128, packed);
                    i += 4;
                    continue;
                }
            }
            for k in 0..4 {
                dst[i + k] = dg_rgba_blend(dst[i + k], src[i + k] & 0xffffff, alpha);
            }
            i += 4;
        }
        while i < n {
            dst[i] = dg_rgba_blend(dst[i], src[i] & 0xffffff, alpha);
            i += 1;
        }
    }

    #[inline]
    pub(super) fn blend_span_alpha(dst: &mut [u32], src: &[u32]) {
        let n = dst.len();
        let alpha_mask = u32x4_splat(0xff00_0000);
        let zero = u32x4_splat(0);
        let c255 = u16x8_splat(255);
        let c127 = u16x8_splat(127);
        let c1 = u16x8_splat(1);
        let mut i = 0usize;
        while i + 4 <= n {
            unsafe {
                let sv = v128_load(src.as_ptr().add(i) as *const v128);
                let sa = v128_and(sv, alpha_mask);
                if !v128_any_true(sa) {
                    i += 4;
                    continue;
                }
                if u32x4_all_true(u32x4_eq(sa, alpha_mask)) {
                    v128_store(dst.as_mut_ptr().add(i) as *mut v128, sv);
                    i += 4;
                    continue;
                }
                let dv = v128_load(dst.as_ptr().add(i) as *const v128);
                if u32x4_all_true(u32x4_eq(v128_and(dv, alpha_mask), alpha_mask)) {
                    let a_bytes = i8x16_swizzle(
                        sv,
                        u8x16(3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15),
                    );
                    let a_lo = u16x8_extend_low_u8x16(a_bytes);
                    let a_hi = u16x8_extend_high_u8x16(a_bytes);
                    let inv_lo = u16x8_sub(c255, a_lo);
                    let inv_hi = u16x8_sub(c255, a_hi);
                    let d_lo = u16x8_extend_low_u8x16(dv);
                    let d_hi = u16x8_extend_high_u8x16(dv);
                    let s_lo = u16x8_extend_low_u8x16(sv);
                    let s_hi = u16x8_extend_high_u8x16(sv);
                    let r_lo = blend_u16x8(d_lo, s_lo, a_lo, inv_lo, c127, c1);
                    let r_hi = blend_u16x8(d_hi, s_hi, a_hi, inv_hi, c127, c1);
                    let packed = v128_or(u8x16_narrow_i16x8(r_lo, r_hi), alpha_mask);
                    v128_store(dst.as_mut_ptr().add(i) as *mut v128, packed);
                    i += 4;
                    continue;
                }
            }
            let _ = zero;
            for k in 0..4 {
                let pixel = src[i + k];
                let coverage = pixel >> 24;
                if coverage == 0 {
                    continue;
                }
                if coverage == 255 {
                    dst[i + k] = pixel;
                } else {
                    dst[i + k] = dg_rgba_blend(dst[i + k], pixel & 0xffffff, coverage);
                }
            }
            i += 4;
        }
        while i < n {
            let pixel = src[i];
            let coverage = pixel >> 24;
            if coverage == 255 {
                dst[i] = pixel;
            } else if coverage != 0 {
                dst[i] = dg_rgba_blend(dst[i], pixel & 0xffffff, coverage);
            }
            i += 1;
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(super) fn mask9_span_fast(
        dst: &mut [u32],
        src: &[u32],
        op_weight: u32,
        identity_color: bool,
        fore: u32,
        back: u32,
        opacity: u32,
    ) -> u64 {
        let n = dst.len();
        let alpha_mask = u32x4_splat(0xff00_0000);
        let zero = u32x4_splat(0);
        let c255 = u16x8_splat(255);
        let c256 = u16x8_splat(256);
        let c1 = u16x8_splat(1);
        let op_w = u16x8_splat(op_weight as u16);
        let fore_v = u32x4_splat(fore & 0xffffff);
        let back_v = u32x4_splat(back & 0xffffff);
        let full_copy_ok = identity_color && op_weight >= 256;
        let mut fast_count = 0u64;
        let mut i = 0usize;
        while i + 4 <= n {
            unsafe {
                let sv = v128_load(src.as_ptr().add(i) as *const v128);
                let sa = v128_and(sv, alpha_mask);
                if !v128_any_true(sa) {
                    i += 4;
                    continue;
                }
                let dv = v128_load(dst.as_ptr().add(i) as *const v128);
                if u32x4_all_true(u32x4_eq(v128_and(dv, alpha_mask), alpha_mask)) {
                    if full_copy_ok && u32x4_all_true(u32x4_eq(sa, alpha_mask)) {
                        v128_store(dst.as_mut_ptr().add(i) as *mut v128, sv);
                        fast_count += 4;
                        i += 4;
                        continue;
                    }
                    let nz_mask = u32x4_bitmask(u32x4_ne(sa, zero));
                    fast_count += u64::from(nz_mask.count_ones());

                    let val_v = if identity_color {
                        sv
                    } else {
                        v128_or(v128_and(sv, back_v), v128_andnot(fore_v, sv))
                    };
                    let mut v_lo = u16x8_extend_low_u8x16(val_v);
                    let mut v_hi = u16x8_extend_high_u8x16(val_v);
                    let d_lo = u16x8_extend_low_u8x16(dv);
                    let d_hi = u16x8_extend_high_u8x16(dv);
                    if op_weight < 256 {
                        v_lo = mix256_u16x8(v_lo, d_lo, op_w, c256);
                        v_hi = mix256_u16x8(v_hi, d_hi, op_w, c256);
                    }
                    let a_bytes = i8x16_swizzle(
                        sv,
                        u8x16(3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15),
                    );
                    let a_lo = u16x8_extend_low_u8x16(a_bytes);
                    let a_hi = u16x8_extend_high_u8x16(a_bytes);
                    let w_lo = u16x8_add(a_lo, v128_and(u16x8_eq(a_lo, c255), c1));
                    let w_hi = u16x8_add(a_hi, v128_and(u16x8_eq(a_hi, c255), c1));
                    let r_lo = mix256_u16x8(v_lo, d_lo, w_lo, c256);
                    let r_hi = mix256_u16x8(v_hi, d_hi, w_hi, c256);
                    let packed = v128_or(u8x16_narrow_i16x8(r_lo, r_hi), alpha_mask);
                    v128_store(dst.as_mut_ptr().add(i) as *mut v128, packed);
                    i += 4;
                    continue;
                }
            }
            fast_count += mask9_span_scalar(
                &mut dst[i..i + 4],
                &src[i..i + 4],
                op_weight,
                identity_color,
                fore,
                back,
                opacity,
            );
            i += 4;
        }
        if i < n {
            fast_count += mask9_span_scalar(
                &mut dst[i..],
                &src[i..],
                op_weight,
                identity_color,
                fore,
                back,
                opacity,
            );
        }
        fast_count
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use core::arch::x86_64::*;
    use super::mask9_span_scalar;
    use crate::director::imaging::dg_rgba_blend;

    #[inline(always)]
    unsafe fn blend_u16x8(
        d: __m128i,
        s: __m128i,
        a: __m128i,
        inv: __m128i,
        c127: __m128i,
        c1: __m128i,
    ) -> __m128i {
        unsafe {
            let t = _mm_add_epi16(
                _mm_add_epi16(_mm_mullo_epi16(s, a), _mm_mullo_epi16(d, inv)),
                c127,
            );
            _mm_srli_epi16::<8>(_mm_add_epi16(_mm_add_epi16(t, c1), _mm_srli_epi16::<8>(t)))
        }
    }

    #[inline(always)]
    unsafe fn mix256_u16x8(s: __m128i, d: __m128i, w: __m128i, c256: __m128i) -> __m128i {
        unsafe {
            let inv = _mm_sub_epi16(c256, w);
            _mm_srli_epi16::<8>(_mm_add_epi16(_mm_mullo_epi16(s, w), _mm_mullo_epi16(d, inv)))
        }
    }

    /// Replicate each pixel's alpha byte (indices 3,7,11,15) into u16x8 for
    /// low 2 pixels and high 2 pixels using pure SSE2.
    #[inline(always)]
    unsafe fn splat_alpha_u16x8(sv: __m128i, zero: __m128i) -> (__m128i, __m128i) {
        unsafe {
            let s_lo = _mm_unpacklo_epi8(sv, zero);
            let s_hi = _mm_unpackhi_epi8(sv, zero);
            let a_lo = _mm_shufflehi_epi16::<0xff>(_mm_shufflelo_epi16::<0xff>(s_lo));
            let a_hi = _mm_shufflehi_epi16::<0xff>(_mm_shufflelo_epi16::<0xff>(s_hi));
            (a_lo, a_hi)
        }
    }

    #[inline]
    pub(super) fn blend_opaque_span_const(dst: &mut [u32], src: &[u32], alpha: u32) {
        let n = dst.len();
        unsafe {
            let zero = _mm_setzero_si128();
            let a_v = _mm_set1_epi16(alpha as i16);
            let inv_v = _mm_set1_epi16((255 - alpha) as i16);
            let c127 = _mm_set1_epi16(127);
            let c1 = _mm_set1_epi16(1);
            let alpha_mask = _mm_set1_epi32(0xff00_0000u32 as i32);
            let mut i = 0usize;
            while i + 4 <= n {
                let dv = _mm_loadu_si128(dst.as_ptr().add(i) as *const __m128i);
                let d_opaque = _mm_movemask_epi8(_mm_cmpeq_epi32(
                    _mm_and_si128(dv, alpha_mask),
                    alpha_mask,
                ));
                if d_opaque == 0xffff {
                    let sv = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
                    let d_lo = _mm_unpacklo_epi8(dv, zero);
                    let d_hi = _mm_unpackhi_epi8(dv, zero);
                    let s_lo = _mm_unpacklo_epi8(sv, zero);
                    let s_hi = _mm_unpackhi_epi8(sv, zero);
                    let r_lo = blend_u16x8(d_lo, s_lo, a_v, inv_v, c127, c1);
                    let r_hi = blend_u16x8(d_hi, s_hi, a_v, inv_v, c127, c1);
                    let packed = _mm_or_si128(_mm_packus_epi16(r_lo, r_hi), alpha_mask);
                    _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, packed);
                    i += 4;
                    continue;
                }
                for k in 0..4 {
                    dst[i + k] = dg_rgba_blend(dst[i + k], src[i + k] & 0xffffff, alpha);
                }
                i += 4;
            }
            while i < n {
                dst[i] = dg_rgba_blend(dst[i], src[i] & 0xffffff, alpha);
                i += 1;
            }
        }
    }

    #[inline]
    pub(super) fn blend_span_alpha(dst: &mut [u32], src: &[u32]) {
        let n = dst.len();
        unsafe {
            let zero = _mm_setzero_si128();
            let alpha_mask = _mm_set1_epi32(0xff00_0000u32 as i32);
            let c255 = _mm_set1_epi16(255);
            let c127 = _mm_set1_epi16(127);
            let c1 = _mm_set1_epi16(1);
            let mut i = 0usize;
            while i + 4 <= n {
                let sv = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
                let sa = _mm_and_si128(sv, alpha_mask);
                if _mm_movemask_epi8(_mm_cmpeq_epi32(sa, zero)) == 0xffff {
                    i += 4;
                    continue;
                }
                if _mm_movemask_epi8(_mm_cmpeq_epi32(sa, alpha_mask)) == 0xffff {
                    _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, sv);
                    i += 4;
                    continue;
                }
                let dv = _mm_loadu_si128(dst.as_ptr().add(i) as *const __m128i);
                if _mm_movemask_epi8(_mm_cmpeq_epi32(_mm_and_si128(dv, alpha_mask), alpha_mask))
                    == 0xffff
                {
                    let (a_lo, a_hi) = splat_alpha_u16x8(sv, zero);
                    let inv_lo = _mm_sub_epi16(c255, a_lo);
                    let inv_hi = _mm_sub_epi16(c255, a_hi);
                    let d_lo = _mm_unpacklo_epi8(dv, zero);
                    let d_hi = _mm_unpackhi_epi8(dv, zero);
                    let s_lo = _mm_unpacklo_epi8(sv, zero);
                    let s_hi = _mm_unpackhi_epi8(sv, zero);
                    let r_lo = blend_u16x8(d_lo, s_lo, a_lo, inv_lo, c127, c1);
                    let r_hi = blend_u16x8(d_hi, s_hi, a_hi, inv_hi, c127, c1);
                    let packed = _mm_or_si128(_mm_packus_epi16(r_lo, r_hi), alpha_mask);
                    _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, packed);
                    i += 4;
                    continue;
                }
                for k in 0..4 {
                    let pixel = src[i + k];
                    let coverage = pixel >> 24;
                    if coverage == 255 {
                        dst[i + k] = pixel;
                    } else if coverage != 0 {
                        dst[i + k] = dg_rgba_blend(dst[i + k], pixel & 0xffffff, coverage);
                    }
                }
                i += 4;
            }
            while i < n {
                let pixel = src[i];
                let coverage = pixel >> 24;
                if coverage == 255 {
                    dst[i] = pixel;
                } else if coverage != 0 {
                    dst[i] = dg_rgba_blend(dst[i], pixel & 0xffffff, coverage);
                }
                i += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(super) fn mask9_span_fast(
        dst: &mut [u32],
        src: &[u32],
        op_weight: u32,
        identity_color: bool,
        fore: u32,
        back: u32,
        opacity: u32,
    ) -> u64 {
        let n = dst.len();
        let mut fast_count = 0u64;
        unsafe {
            let zero = _mm_setzero_si128();
            let alpha_mask = _mm_set1_epi32(0xff00_0000u32 as i32);
            let c255 = _mm_set1_epi16(255);
            let c256 = _mm_set1_epi16(256);
            let c1 = _mm_set1_epi16(1);
            let op_w = _mm_set1_epi16(op_weight as i16);
            let fore_v = _mm_set1_epi32((fore & 0xffffff) as i32);
            let back_v = _mm_set1_epi32((back & 0xffffff) as i32);
            let full_copy_ok = identity_color && op_weight >= 256;
            let mut i = 0usize;
            while i + 4 <= n {
                let sv = _mm_loadu_si128(src.as_ptr().add(i) as *const __m128i);
                let sa = _mm_and_si128(sv, alpha_mask);
                let z_mask = _mm_movemask_epi8(_mm_cmpeq_epi32(sa, zero));
                if z_mask == 0xffff {
                    i += 4;
                    continue;
                }
                let dv = _mm_loadu_si128(dst.as_ptr().add(i) as *const __m128i);
                if _mm_movemask_epi8(_mm_cmpeq_epi32(_mm_and_si128(dv, alpha_mask), alpha_mask))
                    == 0xffff
                {
                    if full_copy_ok
                        && _mm_movemask_epi8(_mm_cmpeq_epi32(sa, alpha_mask)) == 0xffff
                    {
                        _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, sv);
                        fast_count += 4;
                        i += 4;
                        continue;
                    }
                    let z_pixels = (z_mask as u32).count_ones() >> 2;
                    fast_count += u64::from(4 - z_pixels);

                    let val_v = if identity_color {
                        sv
                    } else {
                        _mm_or_si128(_mm_and_si128(sv, back_v), _mm_andnot_si128(sv, fore_v))
                    };
                    let mut v_lo = _mm_unpacklo_epi8(val_v, zero);
                    let mut v_hi = _mm_unpackhi_epi8(val_v, zero);
                    let d_lo = _mm_unpacklo_epi8(dv, zero);
                    let d_hi = _mm_unpackhi_epi8(dv, zero);
                    if op_weight < 256 {
                        v_lo = mix256_u16x8(v_lo, d_lo, op_w, c256);
                        v_hi = mix256_u16x8(v_hi, d_hi, op_w, c256);
                    }
                    let (a_lo, a_hi) = splat_alpha_u16x8(sv, zero);
                    let w_lo = _mm_add_epi16(a_lo, _mm_and_si128(_mm_cmpeq_epi16(a_lo, c255), c1));
                    let w_hi = _mm_add_epi16(a_hi, _mm_and_si128(_mm_cmpeq_epi16(a_hi, c255), c1));
                    let r_lo = mix256_u16x8(v_lo, d_lo, w_lo, c256);
                    let r_hi = mix256_u16x8(v_hi, d_hi, w_hi, c256);
                    let packed = _mm_or_si128(_mm_packus_epi16(r_lo, r_hi), alpha_mask);
                    _mm_storeu_si128(dst.as_mut_ptr().add(i) as *mut __m128i, packed);
                    i += 4;
                    continue;
                }
                fast_count += mask9_span_scalar(
                    &mut dst[i..i + 4],
                    &src[i..i + 4],
                    op_weight,
                    identity_color,
                    fore,
                    back,
                    opacity,
                );
                i += 4;
            }
            if i < n {
                fast_count += mask9_span_scalar(
                    &mut dst[i..],
                    &src[i..],
                    op_weight,
                    identity_color,
                    fore,
                    back,
                    opacity,
                );
            }
        }
        fast_count
    }
}

#[cfg(target_arch = "aarch64")]
mod aarch64 {
    use core::arch::aarch64::*;
    use super::mask9_span_scalar;
    use crate::director::imaging::dg_rgba_blend;

    #[inline(always)]
    unsafe fn blend_u16x8(
        d: uint16x8_t,
        s: uint16x8_t,
        a: uint16x8_t,
        inv: uint16x8_t,
        c127: uint16x8_t,
        c1: uint16x8_t,
    ) -> uint16x8_t {
        unsafe {
            let t = vaddq_u16(vmlaq_u16(vmulq_u16(s, a), d, inv), c127);
            vshrq_n_u16::<8>(vaddq_u16(vaddq_u16(t, c1), vshrq_n_u16::<8>(t)))
        }
    }

    #[inline(always)]
    unsafe fn mix256_u16x8(
        s: uint16x8_t,
        d: uint16x8_t,
        w: uint16x8_t,
        c256: uint16x8_t,
    ) -> uint16x8_t {
        unsafe {
            let inv = vsubq_u16(c256, w);
            vshrq_n_u16::<8>(vmlaq_u16(vmulq_u16(s, w), d, inv))
        }
    }

    #[inline]
    pub(super) fn blend_opaque_span_const(dst: &mut [u32], src: &[u32], alpha: u32) {
        let n = dst.len();
        unsafe {
            let a_v = vdupq_n_u16(alpha as u16);
            let inv_v = vdupq_n_u16((255 - alpha) as u16);
            let c127 = vdupq_n_u16(127);
            let c1 = vdupq_n_u16(1);
            let alpha_mask = vdupq_n_u32(0xff00_0000);
            let mut i = 0usize;
            while i + 4 <= n {
                let dv32 = vld1q_u32(dst.as_ptr().add(i));
                if vminvq_u32(vandq_u32(dv32, alpha_mask)) == 0xff00_0000 {
                    let sv8 = vreinterpretq_u8_u32(vld1q_u32(src.as_ptr().add(i)));
                    let dv8 = vreinterpretq_u8_u32(dv32);
                    let r_lo = blend_u16x8(
                        vmovl_u8(vget_low_u8(dv8)),
                        vmovl_u8(vget_low_u8(sv8)),
                        a_v,
                        inv_v,
                        c127,
                        c1,
                    );
                    let r_hi = blend_u16x8(
                        vmovl_u8(vget_high_u8(dv8)),
                        vmovl_u8(vget_high_u8(sv8)),
                        a_v,
                        inv_v,
                        c127,
                        c1,
                    );
                    let packed = vorrq_u32(
                        vreinterpretq_u32_u8(vcombine_u8(vmovn_u16(r_lo), vmovn_u16(r_hi))),
                        alpha_mask,
                    );
                    vst1q_u32(dst.as_mut_ptr().add(i), packed);
                    i += 4;
                    continue;
                }
                for k in 0..4 {
                    dst[i + k] = dg_rgba_blend(dst[i + k], src[i + k] & 0xffffff, alpha);
                }
                i += 4;
            }
            while i < n {
                dst[i] = dg_rgba_blend(dst[i], src[i] & 0xffffff, alpha);
                i += 1;
            }
        }
    }

    #[inline]
    pub(super) fn blend_span_alpha(dst: &mut [u32], src: &[u32]) {
        let n = dst.len();
        unsafe {
            let alpha_mask = vdupq_n_u32(0xff00_0000);
            let c255 = vdupq_n_u16(255);
            let c127 = vdupq_n_u16(127);
            let c1 = vdupq_n_u16(1);
            let idx_bytes: [u8; 16] = [3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15];
            let a_idx = vld1q_u8(idx_bytes.as_ptr());
            let mut i = 0usize;
            while i + 4 <= n {
                let sv32 = vld1q_u32(src.as_ptr().add(i));
                let sa = vandq_u32(sv32, alpha_mask);
                if vmaxvq_u32(sa) == 0 {
                    i += 4;
                    continue;
                }
                if vminvq_u32(sa) == 0xff00_0000 {
                    vst1q_u32(dst.as_mut_ptr().add(i), sv32);
                    i += 4;
                    continue;
                }
                let dv32 = vld1q_u32(dst.as_ptr().add(i));
                if vminvq_u32(vandq_u32(dv32, alpha_mask)) == 0xff00_0000 {
                    let sv8 = vreinterpretq_u8_u32(sv32);
                    let dv8 = vreinterpretq_u8_u32(dv32);
                    let a_bytes = vqtbl1q_u8(sv8, a_idx);
                    let a_lo = vmovl_u8(vget_low_u8(a_bytes));
                    let a_hi = vmovl_u8(vget_high_u8(a_bytes));
                    let r_lo = blend_u16x8(
                        vmovl_u8(vget_low_u8(dv8)),
                        vmovl_u8(vget_low_u8(sv8)),
                        a_lo,
                        vsubq_u16(c255, a_lo),
                        c127,
                        c1,
                    );
                    let r_hi = blend_u16x8(
                        vmovl_u8(vget_high_u8(dv8)),
                        vmovl_u8(vget_high_u8(sv8)),
                        a_hi,
                        vsubq_u16(c255, a_hi),
                        c127,
                        c1,
                    );
                    let packed = vorrq_u32(
                        vreinterpretq_u32_u8(vcombine_u8(vmovn_u16(r_lo), vmovn_u16(r_hi))),
                        alpha_mask,
                    );
                    vst1q_u32(dst.as_mut_ptr().add(i), packed);
                    i += 4;
                    continue;
                }
                for k in 0..4 {
                    let pixel = src[i + k];
                    let coverage = pixel >> 24;
                    if coverage == 255 {
                        dst[i + k] = pixel;
                    } else if coverage != 0 {
                        dst[i + k] = dg_rgba_blend(dst[i + k], pixel & 0xffffff, coverage);
                    }
                }
                i += 4;
            }
            while i < n {
                let pixel = src[i];
                let coverage = pixel >> 24;
                if coverage == 255 {
                    dst[i] = pixel;
                } else if coverage != 0 {
                    dst[i] = dg_rgba_blend(dst[i], pixel & 0xffffff, coverage);
                }
                i += 1;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    pub(super) fn mask9_span_fast(
        dst: &mut [u32],
        src: &[u32],
        op_weight: u32,
        identity_color: bool,
        fore: u32,
        back: u32,
        opacity: u32,
    ) -> u64 {
        let n = dst.len();
        let mut fast_count = 0u64;
        unsafe {
            let alpha_mask = vdupq_n_u32(0xff00_0000);
            let c255 = vdupq_n_u16(255);
            let c256 = vdupq_n_u16(256);
            let c1 = vdupq_n_u16(1);
            let op_w = vdupq_n_u16(op_weight as u16);
            let fore_v = vdupq_n_u32(fore & 0xffffff);
            let back_v = vdupq_n_u32(back & 0xffffff);
            let idx_bytes: [u8; 16] = [3, 3, 3, 3, 7, 7, 7, 7, 11, 11, 11, 11, 15, 15, 15, 15];
            let a_idx = vld1q_u8(idx_bytes.as_ptr());
            let full_copy_ok = identity_color && op_weight >= 256;
            let mut i = 0usize;
            while i + 4 <= n {
                let sv32 = vld1q_u32(src.as_ptr().add(i));
                let sa = vandq_u32(sv32, alpha_mask);
                if vmaxvq_u32(sa) == 0 {
                    i += 4;
                    continue;
                }
                let dv32 = vld1q_u32(dst.as_ptr().add(i));
                if vminvq_u32(vandq_u32(dv32, alpha_mask)) == 0xff00_0000 {
                    if full_copy_ok && vminvq_u32(sa) == 0xff00_0000 {
                        vst1q_u32(dst.as_mut_ptr().add(i), sv32);
                        fast_count += 4;
                        i += 4;
                        continue;
                    }
                    let nz = vtstq_u32(sa, alpha_mask);
                    fast_count += u64::from(vaddvq_u32(vshrq_n_u32::<31>(nz)));

                    let val32 = if identity_color {
                        sv32
                    } else {
                        vorrq_u32(vandq_u32(sv32, back_v), vbicq_u32(fore_v, sv32))
                    };
                    let val8 = vreinterpretq_u8_u32(val32);
                    let dv8 = vreinterpretq_u8_u32(dv32);
                    let sv8 = vreinterpretq_u8_u32(sv32);
                    let mut v_lo = vmovl_u8(vget_low_u8(val8));
                    let mut v_hi = vmovl_u8(vget_high_u8(val8));
                    let d_lo = vmovl_u8(vget_low_u8(dv8));
                    let d_hi = vmovl_u8(vget_high_u8(dv8));
                    if op_weight < 256 {
                        v_lo = mix256_u16x8(v_lo, d_lo, op_w, c256);
                        v_hi = mix256_u16x8(v_hi, d_hi, op_w, c256);
                    }
                    let a_bytes = vqtbl1q_u8(sv8, a_idx);
                    let a_lo = vmovl_u8(vget_low_u8(a_bytes));
                    let a_hi = vmovl_u8(vget_high_u8(a_bytes));
                    let w_lo = vaddq_u16(a_lo, vandq_u16(vceqq_u16(a_lo, c255), c1));
                    let w_hi = vaddq_u16(a_hi, vandq_u16(vceqq_u16(a_hi, c255), c1));
                    let r_lo = mix256_u16x8(v_lo, d_lo, w_lo, c256);
                    let r_hi = mix256_u16x8(v_hi, d_hi, w_hi, c256);
                    let packed = vorrq_u32(
                        vreinterpretq_u32_u8(vcombine_u8(vmovn_u16(r_lo), vmovn_u16(r_hi))),
                        alpha_mask,
                    );
                    vst1q_u32(dst.as_mut_ptr().add(i), packed);
                    i += 4;
                    continue;
                }
                fast_count += mask9_span_scalar(
                    &mut dst[i..i + 4],
                    &src[i..i + 4],
                    op_weight,
                    identity_color,
                    fore,
                    back,
                    opacity,
                );
                i += 4;
            }
            if i < n {
                fast_count += mask9_span_scalar(
                    &mut dst[i..],
                    &src[i..],
                    op_weight,
                    identity_color,
                    fore,
                    back,
                    opacity,
                );
            }
        }
        fast_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_blend_and_mask9_bit_exact() {
        let mut src = Vec::new();
        let mut dst_base = Vec::new();
        for i in 0u32..517 {
            let a = match i % 7 {
                0 => 0,
                1 => 255,
                2 => 1,
                3 => 127,
                4 => 128,
                5 => 254,
                _ => (i * 37) & 255,
            };
            let s = (a << 24) | (((i * 73) & 255) << 16) | (((i * 41) & 255) << 8) | ((i * 19) & 255);
            let da = if i == 100 { 128 } else { 255 };
            let d = (da << 24) | (((i * 29 + 5) & 255) << 16) | (((i * 83 + 11) & 255) << 8) | ((i * 53 + 3) & 255);
            src.push(s);
            dst_base.push(d);
        }

        // blend_opaque_span_const
        for alpha in [1u32, 64, 127, 128, 254] {
            let mut got = dst_base.clone();
            let mut want = dst_base.clone();
            blend_opaque_span_const(&mut got, &src, alpha);
            for (d, &s) in want.iter_mut().zip(src.iter()) {
                *d = dg_rgba_blend(*d, s & 0xffffff, alpha);
            }
            assert_eq!(got, want, "blend_opaque_span_const alpha={alpha}");
        }

        // blend_span_alpha
        {
            let mut got = dst_base.clone();
            let mut want = dst_base.clone();
            blend_span_alpha(&mut got, &src);
            for (d, &pixel) in want.iter_mut().zip(src.iter()) {
                let cov = pixel >> 24;
                if cov == 255 {
                    *d = pixel;
                } else if cov != 0 {
                    *d = dg_rgba_blend(*d, pixel & 0xffffff, cov);
                }
            }
            assert_eq!(got, want, "blend_span_alpha");
        }

        // mask9_span_fast (identity and colorized, opaque and blended)
        for &(identity, fore, back, opacity) in &[
            (true, 0u32, 0xffffffu32, 100u32),
            (true, 0u32, 0xffffffu32, 50u32),
            (false, 0x123456u32, 0xfedcba, 100u32),
            (false, 0x123456u32, 0xfedcba, 37u32),
        ] {
            let op_weight = if opacity >= 100 {
                256
            } else {
                opacity * 255 / 100
            };
            let mut got = dst_base.clone();
            let mut want = dst_base.clone();
            let got_fast = mask9_span_fast(&mut got, &src, op_weight, identity, fore, back, opacity);
            let want_fast = mask9_span_scalar(&mut want, &src, op_weight, identity, fore, back, opacity);
            assert_eq!(got_fast, want_fast, "mask9 fast_count");
            assert_eq!(got, want, "mask9 pixels identity={identity} opacity={opacity}");
        }
    }
}
