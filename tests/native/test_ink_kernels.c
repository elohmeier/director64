// Specialized ink kernels must equal the general per-channel ink exactly.
// Every Mask9 coverage and opacity, with pseudo-random colors and the channel
// extremes, over opaque destinations (the only ones the kernel accepts).
#include "ink.h"
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
static uint32_t state = 0x9e3779b9u;
static uint32_t next(void) {
  state ^= state << 13; state ^= state >> 17; state ^= state << 5;
  return state;
}
static uint32_t color(unsigned i) {
  static const uint32_t edges[] = {0, 0xffffffu, 0xff00ffu, 0x00ff00u, 0x010101u, 0xfefefeu};
  return i < sizeof(edges) / sizeof(*edges) ? edges[i] : next() & 0xffffffu;
}
static uint32_t reference_blend_opaque(uint32_t destination, uint32_t source,
                                       unsigned alpha) {
  unsigned remaining = 255u * (255u - alpha);
  unsigned output_alpha = alpha + (remaining + 127u) / 255u;
  uint32_t result = output_alpha << 24;
  for (unsigned shift = 0; shift < 24; shift += 8)
    result |= (((source >> shift & 255u) * alpha +
                ((destination >> shift & 255u) * remaining + 127u) / 255u +
                output_alpha / 2u) /
               output_alpha)
              << shift;
  return result;
}
int main(void) {
  for (unsigned x = 0; x <= 65534u; x++)
    assert(dg_div255(x) == x / 255u);
  unsigned long long blend_checked = 0;
  // Exhaustive single-channel verification across all (s, d, alpha) triples.
  for (unsigned alpha = 1; alpha < 255; alpha++)
    for (unsigned s = 0; s < 256; s++)
      for (unsigned d = 0; d < 256; d++) {
        uint32_t src = s | ((255u - s) << 8) | ((s ^ 0x5au) << 16);
        uint32_t dst = 0xff000000u | d | ((255u - d) << 8) | ((d ^ 0xa5u) << 16);
        uint32_t expected = reference_blend_opaque(dst, src, alpha);
        uint32_t actual = dg_rgba_blend_opaque(dst, src, alpha);
        if (actual != expected)
          fprintf(stderr, "blend a%u src%08x dst%08x: %08x != %08x\n",
                  alpha, src, dst, actual, expected);
        assert(actual == expected);
        assert(dg_rgba_blend(dst, src, alpha) == expected);
        blend_checked++;
      }
  unsigned long long checked = 0;
  for (unsigned coverage = 1; coverage <= 255; coverage++)
    for (unsigned opacity = 1; opacity <= 100; opacity++)
      for (unsigned i = 0; i < 12; i++) {
        uint32_t source = color(i) | (next() & 0xff000000u);
        uint32_t destination = color((i + 3) % 12) | 0xff000000u;
        uint32_t fore = i & 1 ? color(i / 2) : 0, back = i & 2 ? color(i / 3) : 0xffffffu;
        uint32_t expected = dg_rgba_ink(destination, source, 9, coverage, opacity, fore, back);
        uint32_t actual = dg_rgba_mask_ink(destination, source, coverage, opacity, fore, back);
        if (actual != expected)
          fprintf(stderr, "mask cov%u op%u src%08x dst%08x fg%06x bg%06x: %08x != %08x\n",
                  coverage, opacity, source, destination, fore, back, actual, expected);
        assert(actual == expected);
        checked++;
      }
  printf("ink kernels: Mask9 (%llu cases) and opaque blend (%llu cases) equal general ink\n",
         checked, blend_checked);
}
