#include "compositor.h"
#include "linked_geometry.h"
#include "bitmap_tiles.h"
#include "ink.h"
#include "film_render.h"
#include "film_bounds.h"
#include "image_plan.h"
#include "flash_render.h"
#include "shape.h"
#include <ctype.h>
#include <limits.h>
#include <stdio.h>
#ifdef DIRECTOR64_DEV_LENIENT
#define dev_print(...) fprintf(stderr, __VA_ARGS__)
#endif
#include <stdlib.h>
#include <string.h>
#if defined(__ARM_NEON) || defined(__ARM_NEON__)
#include <arm_neon.h>
#define WC_HAVE_NEON 1
#endif
#include "buttons.h"
#include "compositor_internal.h"
#include "compositor_film.h"
#include "compositor_prefix.h"
#include "compositor_damage.h"

static inline void plane_evict(wc_t *c, wc_cached_plane_t *p) { wc_plane_evict(c, p); }
static inline const wc_image_t *plane_find(wc_t *c, unsigned k, const void *key, size_t n) { return wc_plane_find(c, k, key, n); }
static inline const wc_image_t *plane_keep(wc_t *c, unsigned k, const void *key, size_t n, size_t rep, const wc_image_t *img) { return wc_plane_keep(c, k, key, n, rep, img); }
static inline void evict(wc_t *c, wc_image_t *img) { wc_evict_image(c, img); }
static inline void image_coverage(wc_image_t *img) { wc_image_coverage(img); }
static inline bool mask_pair(const dg_runtime_t *d, const dg_member_t *m, const dg_member_t *mask) { return wc_mask_pair(d, m, mask); }
static inline void apply_mask(wc_t *c, dg_runtime_t *d, const dg_member_t *m, const dg_member_t *mask, wc_image_t *img) { wc_apply_mask(c, d, m, mask, img); }
static inline const wc_image_t *masked_image(wc_t *c, dg_runtime_t *d, const dg_member_t *m, const dg_member_t *mask, const wc_image_t *src, wc_image_t *tmp) { return wc_masked_image(c, d, m, mask, src, tmp); }
static inline void draw_cursor(wc_t *c, dg_runtime_t *d, dg_cursor_t cur, int px, int py) { wc_draw_cursor(c, d, cur, px, py); }

void wc_init_stage(wc_t *c, wc_host_t host, size_t image_budget,
                   unsigned width, unsigned height) {
  memset(c, 0, sizeof(*c));
  c->host = host;
  c->image_budget = image_budget;
  c->width = width && width <= WC_MAX_WIDTH ? width : 640u;
  c->height = height && height <= WC_MAX_HEIGHT ? height : 480u;
  c->clip_l = 0;
  c->clip_t = 0;
  c->clip_r = (int)c->width;
  c->clip_b = (int)c->height;
}
void wc_release(wc_t *c) {
  free(c->transition_previous); free(c->transition_next);
  c->transition_previous = c->transition_next = NULL;
  free(c->damage_items); free(c->damage_scratch);
  c->damage_items = c->damage_scratch = NULL;
  c->damage_item_count = c->damage_item_cap = c->damage_scratch_cap = 0;
  c->damage_valid = false;
  c->pixels_synced = false;
  c->cursor_rect_valid = false;
  c->dirty_rect_valid = false;
  c->gpu_scene_open = false;
  c->gpu_has_scene = false;
  c->cpu_scene_valid = false;
  c->gpu_cpu_dirty = false;
  c->gpu_cursor.active = false;
  c->gpu_cursor.key = 0;
  for (unsigned i=0;i<8;i++) { free(c->film_scratch[i]); c->film_scratch[i]=NULL; }
  c->target=NULL; c->film_depth=0;
  while (c->planes) plane_evict(c, c->planes);
  free(c->stage_snapshot.pixels);
  memset(&c->stage_snapshot, 0, sizeof(c->stage_snapshot));
  c->snapshot_member = 0;
  for (unsigned i = 0; i < WC_IMAGE_SLOTS; i++)
    if (c->images[i].pixels)
      evict(c, &c->images[i]);
  memset(c->image_hash, 0, sizeof(c->image_hash));
  for (unsigned i = 0; i < WC_TEXT_SLOTS; i++) {
    if (c->texts[i].gpu_id && c->gpu.evict_texture)
      c->gpu.evict_texture(c->gpu.ctx, c->texts[i].gpu_id);
    free(c->texts[i].coverage);
    free(c->texts[i].runs);
    free(c->texts[i].rgba);
    free(c->texts[i].gpu_rgba);
  }
  memset(c->texts, 0, sizeof(c->texts));
}
void wc_set_gpu(wc_t *c, wc_gpu_t gpu) {
  c->gpu = gpu;
  c->gpu_scene_open = false;
  c->gpu_has_scene = false;
  c->gpu_cpu_dirty = false;
  c->gpu_cursor.active = false;
  c->gpu_cursor.key = 0;
  c->drawn = false;
  c->damage_valid = false;
  c->pixels_synced = false;
  c->cursor_rect_valid = false;
  c->dirty_rect_valid = false;
}
bool wc_gpu_rendered(const wc_t *c) {
  return c->gpu_has_scene;
}
bool wc_dirty_rect(const wc_t *c, int rect[4]) {
  if (!c->dirty_rect_valid)
    return false;
  memcpy(rect, c->dirty_rect, sizeof(c->dirty_rect));
  return true;
}
static inline void dirty_reset(wc_t *c) {
  c->dirty_rect_valid = false;
}
static inline void dirty_add(wc_t *c, int l, int t, int r, int b) {
  if (l < 0) l = 0;
  if (t < 0) t = 0;
  if (r > (int)c->width) r = (int)c->width;
  if (b > (int)c->height) b = (int)c->height;
  if (r <= l || b <= t)
    return;
  if (!c->dirty_rect_valid) {
    c->dirty_rect[0] = l;
    c->dirty_rect[1] = t;
    c->dirty_rect[2] = r;
    c->dirty_rect[3] = b;
    c->dirty_rect_valid = true;
  } else {
    if (l < c->dirty_rect[0]) c->dirty_rect[0] = l;
    if (t < c->dirty_rect[1]) c->dirty_rect[1] = t;
    if (r > c->dirty_rect[2]) c->dirty_rect[2] = r;
    if (b > c->dirty_rect[3]) c->dirty_rect[3] = b;
  }
}
static inline void dirty_full(wc_t *c) {
  c->dirty_rect[0] = 0;
  c->dirty_rect[1] = 0;
  c->dirty_rect[2] = (int)c->width;
  c->dirty_rect[3] = (int)c->height;
  c->dirty_rect_valid = true;
}
void wc_gpu_flush_cpu(wc_t *c) {
  if (!c->gpu_scene_open || !c->gpu_cpu_dirty)
    return;
  if (c->gpu.upload_rect)
    c->gpu.upload_rect(c->gpu.ctx, c->pixels, c->width, c->gpu_cpu_rect[0],
                       c->gpu_cpu_rect[1], c->gpu_cpu_rect[2], c->gpu_cpu_rect[3]);
  c->gpu_cpu_dirty = false;
}
void wc_gpu_prepare_cpu(wc_t *c, int l, int t, int r, int b) {
  if (!c->gpu_scene_open || c->target)
    return;
  wc_clip_rect(c, &l, &t, &r, &b);
  if (r <= l || b <= t)
    return;
  if (c->gpu_cpu_dirty) {
    if (l >= c->gpu_cpu_rect[0] && t >= c->gpu_cpu_rect[1] &&
        r <= c->gpu_cpu_rect[2] && b <= c->gpu_cpu_rect[3])
      return;
    wc_gpu_flush_cpu(c);
  }
  if (c->gpu.readback_rect)
    c->gpu.readback_rect(c->gpu.ctx, c->pixels, c->width, l, t, r, b);
  c->gpu_cpu_rect[0] = l;
  c->gpu_cpu_rect[1] = t;
  c->gpu_cpu_rect[2] = r;
  c->gpu_cpu_rect[3] = b;
  c->gpu_cpu_dirty = true;
}
static void wc_gpu_materialize_scene(wc_t *c) {
  if (!c->gpu_has_scene || c->cpu_scene_valid)
    return;
  if (c->gpu.readback_rect &&
      c->gpu.readback_rect(c->gpu.ctx, c->scene, c->width, 0, 0,
                           (int)c->width, (int)c->height)) {
    c->cpu_scene_valid = true;
  }
}

void wc_cache_enabled(wc_t *c, bool enabled) {
  c->cache_disabled = !enabled;
  c->damage_valid = false;
  c->pixels_synced = false;
  c->cursor_rect_valid = false;
  c->gpu_has_scene = false;
  while (c->planes) plane_evict(c, c->planes);
  // Preserve retained scene/fade history: a validation switch must not erase
  // the previous frame needed by palette transitions and trails.
  c->revision = UINT32_MAX;
}
// Integer translations preserve the child raster. Clip its destination bounds
// before entering the pixel loop, while keeping the original inverse mapping
// and destination-dependent ink/mask arithmetic for every retained pixel.
static bool film_translated_bounds(const wc_t *c, int l, int t, int r, int b,
                                   int *cl, int *ct, int *cr, int *cb) {
  if (!c->film_transform_count) return false;
  // A one-pixel guard retains boundary samples despite float round-off. Very
  // large coordinates keep the general path rather than assuming precision.
  int64_t left=(int64_t)l-1, top=(int64_t)t-1, right=(int64_t)r+1, bottom=(int64_t)b+1;
  for (unsigned i=c->film_transform_count;i-- > 0;) {
    const dg_film_transform_t *f=&c->film_transform[i];
    if (!dg_film_transform_raster_aligned(f) ||
        fabsf(f->left)>65536 || fabsf(f->top)>65536 ||
        fabsf(f->quad[0])>65536 || fabsf(f->quad[1])>65536 ||
        !(f->width>0 && f->width<=16384 && f->height>0 && f->height<=16384))
      return false;
    int64_t x=(int64_t)f->quad[0]-(int64_t)f->left;
    int64_t y=(int64_t)f->quad[1]-(int64_t)f->top;
    left+=x;right+=x;top+=y;bottom+=y;
    if (left<(int64_t)f->quad[0]) left=(int64_t)f->quad[0];
    if (top<(int64_t)f->quad[1]) top=(int64_t)f->quad[1];
    if (right>(int64_t)f->quad[4]) right=(int64_t)f->quad[4];
    if (bottom>(int64_t)f->quad[5]) bottom=(int64_t)f->quad[5];
  }
  *cl=left<0?0:left>(int64_t)c->width?(int)c->width:(int)left;
  *ct=top<0?0:top>(int64_t)c->height?(int)c->height:(int)top;
  *cr=right<0?0:right>(int64_t)c->width?(int)c->width:(int)right;
  *cb=bottom<0?0:bottom>(int64_t)c->height?(int)c->height:(int)bottom;
  return true;
}

// ---- Drawing ----

static void fill(wc_t *c, int l, int t, int r, int b, uint32_t color) {
  wc_clip_rect(c, &l, &t, &r, &b);
  if (r <= l || b <= t)
    return;
  if (c->gpu_scene_open && !c->target && c->gpu.clear_rect) {
    wc_gpu_flush_cpu(c);
    c->gpu.clear_rect(c->gpu.ctx, l, t, r, b, color);
    return;
  }
  for (int y = t; y < b; y++)
    for (int x = l; x < r; x++)
      target(c)[(size_t)y * c->width + (size_t)x] = color;
}
// Director's inks that combine the source with the stage per pixel, as
// ScummVM's 32-bit path computes them (graphics.cpp): Darkest picks each RGB
// minimum; Transparent and Not Transparent are the 8-bit palette index ORs
// that, with white at index 0 and black at 255, become ANDs of the RGB
// (black source darkens, white leaves the stage; Not Transparent the
// reverse); Subtract Pin subtracts and stops at black. An enabled sprite
// blend takes precedence over the ink, and only the source's coverage is
// drawn.
static inline bool arithmetic_ink(unsigned ink) {
  return dg_ink_arithmetic(ink);
}
static inline void arithmetic(bool d85, uint32_t *d, uint32_t s, unsigned ink, unsigned coverage,
                              unsigned opacity, uint32_t fore, uint32_t back) {
  *d = dg_rgba_ink_v(d85, *d,s,ink,coverage,opacity,fore,back);
}

static uint64_t rect_pixels(int l,int t,int r,int b) {
  return r>l && b>t ? (uint64_t)(r-l)*(unsigned)(b-t) : 0;
}
static void bitmap_work(wc_t *c,dg_runtime_t *d,const dg_sprite_t *sprite,
                         uint64_t pixels,uint64_t samples,bool inverse,
                         bool translated,uint64_t bounds) {
  c->work.bitmap_calls++;
  c->work.bitmap_pixels+=pixels;c->frame_pixels+=pixels;
  if(inverse) {
    c->work.inverse_pixels+=pixels;c->frame_inverse_pixels+=pixels;
    uint64_t waste=pixels>samples?pixels-samples:0;
    uint64_t previous=c->work.worst_inverse_pixels>c->work.worst_inverse_samples?
        c->work.worst_inverse_pixels-c->work.worst_inverse_samples:0;
    if(waste>previous) {
      c->work.worst_inverse_pixels=pixels;c->work.worst_inverse_samples=samples;
      c->work.worst_channel=c->work_channel;c->work.worst_member=sprite->value.member;
      c->work.worst_frame=d->frame;
      snprintf(c->work.worst_movie,sizeof(c->work.worst_movie),"%s",d->movie->code->name);
    }
    wc_inverse_work_t *bad=&c->work.wasteful_inverse;
    if(pixels>samples*WC_INVERSE_SCAN_RATIO && waste>bad->pixels-bad->sampled_pixels) {
      *bad=(wc_inverse_work_t){.pixels=pixels,.sampled_pixels=samples,
        .channel=c->work_channel,.member=sprite->value.member,.frame=d->frame};
      snprintf(bad->movie,sizeof(bad->movie),"%s",d->movie->code->name);
    }
  }
  if(translated) {
    c->work.translated_pixels+=pixels;c->work.translated_bounds_pixels+=bounds;
  }
}

// Rows of one large bitmap draw are independent: each writes only its own
// destination row from read-only sources, so splitting them across cores
// leaves every pixel unchanged. Small draws stay on the calling thread.
// Interleaved 8-row chunks avoid load imbalance on sparse masks/rain.
#ifdef _OPENMP
#define WC_PARALLEL_PIXELS 32768u
#define WC_PRAGMA(x) _Pragma(#x)
#define WC_PARALLEL_ROWS(area, reductions) \
  WC_PRAGMA(omp parallel for schedule(static, 8) reductions if((area) >= WC_PARALLEL_PIXELS))
static inline uint64_t rect_area(int l, int t, int r, int b) {
  return r > l && b > t ? (uint64_t)(r - l) * (unsigned)(b - t) : 0;
}
#else
#define WC_PARALLEL_ROWS(area, reductions)
#endif

#ifdef WC_HAVE_NEON
static inline uint8x8_t wc_neon_div255_round(uint8x8_t src, uint8x8_t dst,
                                             uint8x8_t alpha, uint8x8_t inv) {
  uint16x8_t sum = vaddq_u16(vmlal_u8(vmull_u8(src, alpha), dst, inv),
                             vdupq_n_u16(127u));
  return vshrn_n_u16(vaddq_u16(vaddq_u16(sum, vdupq_n_u16(1u)),
                               vshrq_n_u16(sum, 8)), 8);
}

static void wc_plain_row_opaque_dst_neon(uint32_t *dst, const uint32_t *src,
                                         int count) {
  const uint8x8_t zero = vdup_n_u8(0u);
  const uint8x8_t ff = vdup_n_u8(255u);
  int x = 0;
  for (; x + 8 <= count; x += 8) {
    uint8x8x4_t s = vld4_u8((const uint8_t *)(src + x));
    uint64_t a_bits = vget_lane_u64(vreinterpret_u64_u8(s.val[3]), 0);
    if (!a_bits)
      continue;
    if (a_bits == UINT64_MAX) {
      vst4_u8((uint8_t *)(dst + x), s);
      continue;
    }
    uint8x8x4_t d = vld4_u8((const uint8_t *)(dst + x));
    if (vget_lane_u64(vreinterpret_u64_u8(d.val[3]), 0) != UINT64_MAX) {
      for (int k = 0; k < 8; k++) {
        uint32_t px = src[x + k];
        unsigned a = px >> 24;
        if (!a) continue;
        if (a == 255u) dst[x + k] = px;
        else dst[x + k] = dg_rgba_blend(dst[x + k], px & 0xffffffu, a);
      }
      continue;
    }
    uint8x8_t a = s.val[3];
    uint8x8_t inv = vsub_u8(ff, a);
    uint8x8_t is_zero = vceq_u8(a, zero);
    uint8x8_t is_ff = vceq_u8(a, ff);
    for (int ch = 0; ch < 3; ch++) {
      uint8x8_t b = wc_neon_div255_round(s.val[ch], d.val[ch], a, inv);
      b = vbsl_u8(is_zero, d.val[ch], b);
      d.val[ch] = vbsl_u8(is_ff, s.val[ch], b);
    }
    d.val[3] = ff;
    vst4_u8((uint8_t *)(dst + x), d);
  }
  for (; x < count; x++) {
    uint32_t pixel = src[x];
    unsigned a = pixel >> 24;
    if (!a) continue;
    if (a == 255u) dst[x] = pixel;
    else dst[x] = dg_rgba_blend(dst[x], pixel & 0xffffffu, a);
  }
}

static uint64_t wc_mask_ink_row_neon(uint32_t *dst, const uint32_t *src,
                                     int count, unsigned opacity,
                                     unsigned op_weight, bool identity_color,
                                     uint32_t fore, uint32_t back,
                                     uint64_t *fallback_out) {
  const uint8x8_t zero = vdup_n_u8(0u);
  const uint8x8_t ff = vdup_n_u8(255u);
  const uint8x8_t one = vdup_n_u8(1u);
  const uint8x8_t v_fore_r = vdup_n_u8((uint8_t)(fore & 255u));
  const uint8x8_t v_fore_g = vdup_n_u8((uint8_t)((fore >> 8) & 255u));
  const uint8x8_t v_fore_b = vdup_n_u8((uint8_t)((fore >> 16) & 255u));
  const uint8x8_t v_back_r = vdup_n_u8((uint8_t)(back & 255u));
  const uint8x8_t v_back_g = vdup_n_u8((uint8_t)((back >> 8) & 255u));
  const uint8x8_t v_back_b = vdup_n_u8((uint8_t)((back >> 16) & 255u));
  const uint8x8_t v_opw = vdup_n_u8((uint8_t)op_weight);
  const uint8x8_t v_opinv = vdup_n_u8((uint8_t)(256u - op_weight));
  uint64_t fast = 0;
  int x = 0;
  for (; x + 8 <= count; x += 8) {
    uint8x8x4_t s = vld4_u8((const uint8_t *)(src + x));
    uint8x8_t cov = s.val[3];
    uint64_t cov_bits = vget_lane_u64(vreinterpret_u64_u8(cov), 0);
    if (!cov_bits)
      continue;
    uint8x8x4_t d = vld4_u8((const uint8_t *)(dst + x));
    if (vget_lane_u64(vreinterpret_u64_u8(d.val[3]), 0) != UINT64_MAX) {
      for (int k = 0; k < 8; k++) {
        uint32_t px = src[x + k];
        unsigned c_cov = px >> 24;
        if (!c_cov) continue;
        if ((dst[x + k] >> 24) == 255u) {
          dst[x + k] = dg_rgba_mask_ink_w(dst[x + k], px, c_cov, op_weight,
                                          identity_color, fore, back);
          fast++;
        } else {
          dst[x + k] = dg_rgba_ink_v(true, dst[x + k], px, 9u, c_cov, opacity,
                                     fore, back);
        }
      }
      continue;
    }
    uint8x8_t vr = s.val[0], vg = s.val[1], vb = s.val[2];
    if (!identity_color) {
      vr = vbsl_u8(vr, v_back_r, v_fore_r);
      vg = vbsl_u8(vg, v_back_g, v_fore_g);
      vb = vbsl_u8(vb, v_back_b, v_fore_b);
    }
    if (op_weight < 256u) {
      vr = vshrn_n_u16(vmlal_u8(vmull_u8(vr, v_opw), d.val[0], v_opinv), 8);
      vg = vshrn_n_u16(vmlal_u8(vmull_u8(vg, v_opw), d.val[1], v_opinv), 8);
      vb = vshrn_n_u16(vmlal_u8(vmull_u8(vb, v_opw), d.val[2], v_opinv), 8);
    }
    uint8x8_t inv = vsub_u8(zero, cov);
    uint8x8_t is_zero = vceq_u8(cov, zero);
    uint8x8_t is_ff = vceq_u8(cov, ff);
    uint8x8_t mr = vshrn_n_u16(vmlal_u8(vmull_u8(vr, cov), d.val[0], inv), 8);
    uint8x8_t mg = vshrn_n_u16(vmlal_u8(vmull_u8(vg, cov), d.val[1], inv), 8);
    uint8x8_t mb = vshrn_n_u16(vmlal_u8(vmull_u8(vb, cov), d.val[2], inv), 8);
    d.val[0] = vbsl_u8(is_ff, vr, vbsl_u8(is_zero, d.val[0], mr));
    d.val[1] = vbsl_u8(is_ff, vg, vbsl_u8(is_zero, d.val[1], mg));
    d.val[2] = vbsl_u8(is_ff, vb, vbsl_u8(is_zero, d.val[2], mb));
    d.val[3] = ff;
    vst4_u8((uint8_t *)(dst + x), d);
    uint8x8_t nz = vand_u8(vcgt_u8(cov, zero), one);
    fast += (unsigned)__builtin_popcountll(
        vget_lane_u64(vreinterpret_u64_u8(nz), 0));
  }
  for (; x < count; x++) {
    uint32_t px = src[x];
    unsigned c_cov = px >> 24;
    if (!c_cov) continue;
    if ((dst[x] >> 24) == 255u) {
      dst[x] = dg_rgba_mask_ink_w(dst[x], px, c_cov, op_weight, identity_color,
                                  fore, back);
      fast++;
    } else {
      dst[x] = dg_rgba_ink_v(true, dst[x], px, 9u, c_cov, opacity, fore, back);
    }
  }
  (void)fallback_out;
  return fast;
}
#endif

static void draw_bitmap(wc_t *c, dg_runtime_t *d, const dg_sprite_t *s,
                        const wc_image_t *image, int l, int t, int r, int b,
                        unsigned ink, unsigned opacity, int ox, int oy) {
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  bool transformed = false;
  float q[8];
  if (modern) {
    transformed = s->value.rotation || s->value.skew || s->flip_h || s->flip_v ||
                  s->custom_quad;
    if (transformed) {
      dg_sprite_quad(d, s, q);
      for (unsigned k = 0; k < 8; k += 2) {
        q[k] += (float)ox;
        q[k + 1] += (float)oy;
      }
    }
  }
  int cl = l < 0 ? 0 : l, ct = t < 0 ? 0 : t;
  int cr = r > (int)c->width ? (int)c->width : r, cb = b > (int)c->height ? (int)c->height : b;
  bool translated=false,inverse=transformed;
  uint64_t translated_bounds=0,scanned=0;
  unsigned sampled=0;
  if (d10) {
    inverse|=c->film_transform_count!=0 || image->linked_member!=NULL;
    film_destination_bounds(c, &cl, &ct, &cr, &cb);
    int tl,tt,tr,tb;
    translated=film_translated_bounds(c,l,t,r,b,&tl,&tt,&tr,&tb);
    if(translated) {
      translated_bounds=rect_pixels(tl,tt,tr,tb);
      if(!c->film_clip_disabled) {cl=tl;ct=tt;cr=tr;cb=tb;}
    }
  }
  wc_clip_rect(c, &cl, &ct, &cr, &cb);
  if (cr <= cl || cb <= ct) return;
  unsigned w = image->source_width ? image->source_width : image->width;
  unsigned h = image->source_height ? image->source_height : image->height;
  unsigned stride = image->stride ? image->stride : image->width;
  int source_x = image->source_width ? image->source_x : 0;
  int source_y = image->source_height ? image->source_y : 0;
  int64_t span_x = (int64_t)r - l, span_y = (int64_t)b - t;
  bool plain = modern ? (!transformed && !arithmetic_ink(ink) && ink != 36) : !transformed;
  bool controlled = false;
  if (d85) {
    uint32_t foreground = s->value.flags & 16 ? s->value.fore_rgb : dg_stage_palette(d)[s->value.fore & 255];
    uint32_t background = s->value.flags & 32 ? s->value.back_rgb : dg_stage_palette(d)[s->value.back & 255];
    controlled = opacity < 100 || foreground != 0 || background != 0xffffffu;
    if (controlled || ink == 9) plain = false;
  }
  if (d10) {
    if (c->film_transform_count) plain = false;
    if (image->linked_member && !(image->linked_member->linked_flags & 2)) plain = false;
  }
  if (c->gpu_scene_open && !c->target && c->gpu.draw_bitmap) {
    bool gpu_ink_ok = !modern || opacity < 100 || ink == 0 || ink == 8 ||
                      ink == 9 || ink == 32 || ink == 36 || ink == 40 ||
                      ink == 41;
    bool quad_ok = !transformed ||
                   (fabsf((q[0] + q[4]) - (q[2] + q[6])) < 0.05f &&
                    fabsf((q[1] + q[5]) - (q[3] + q[7])) < 0.05f);
    int fdx = 0, fdy = 0, gcl = cl, gct = ct, gcr = cr, gcb = cb;
    bool film_ok = true;
    if (c->film_transform_count) {
      int ql = l, qt = t, qr = r, qb = b;
      if (transformed) {
        float fl = q[0], ft = q[1], fr = q[0], fb = q[1];
        for (unsigned k = 2; k < 8; k += 2) {
          if (q[k] < fl) fl = q[k];
          if (q[k] > fr) fr = q[k];
          if (q[k + 1] < ft) ft = q[k + 1];
          if (q[k + 1] > fb) fb = q[k + 1];
        }
        ql = (int)floorf(fl); qt = (int)floorf(ft);
        qr = (int)ceilf(fr);  qb = (int)ceilf(fb);
      }
      film_ok = wc_film_separable_rect(c, ql, qt, qr, qb, &fdx, &fdy,
                                       &gcl, &gct, &gcr, &gcb);
      if (film_ok && (gcr <= gcl || gcb <= gct)) {
        bitmap_work(c, d, s, 0, 0, inverse, translated, translated_bounds);
        return;
      }
    }
    if (gpu_ink_ok && quad_ok && film_ok && !image->coverage &&
        (!d10 || !image->linked_member)) {
      const uint32_t *stage_pal = modern ? dg_stage_palette(d) : NULL;
      uint32_t fore_px = modern ? opaque_rgb(s->value.flags & 16 ? s->value.fore_rgb : stage_pal[s->value.fore & 255]) : 0u;
      uint32_t back_px = modern ? opaque_rgb(s->value.flags & 32 ? s->value.back_rgb : stage_pal[s->value.back & 255]) : 0xffffffffu;
      bool is_ink36 = modern && ink == 36 && !image->rich_text;
      uint32_t ink36_key = 0u, ink36_fore = 0u;
      if (is_ink36) {
        uint32_t key = s->value.flags & 32 ? s->value.back_rgb : stage_pal[s->value.back & 255];
        if (image->rgb555)
          key = five(key >> 19 & 31) << 16 | five(key >> 11 & 31) << 8 | five(key >> 3 & 31);
        ink36_key = opaque_rgb(key) & 0xffffffu;
        if (image->depth == 1)
          ink36_fore = fore_px & 0xffffffu;
      }
      wc_gpu_bitmap_t cmd = {
          .tex_id = image->gpu_id,
          .pixels = image->pixels,
          .width = image->width,
          .height = image->height,
          .stride = stride,
          .source_width = w,
          .source_height = h,
          .source_x = source_x,
          .source_y = source_y,
          .dst_l = l + fdx,
          .dst_t = t + fdy,
          .dst_r = r + fdx,
          .dst_b = b + fdy,
          .clip_l = gcl,
          .clip_t = gct,
          .clip_r = gcr,
          .clip_b = gcb,
          .ink = modern ? ink : 0u,
          .opacity = opacity,
          .fore_rgb = fore_px & 0xffffffu,
          .back_rgb = back_px & 0xffffffu,
          .ink36_key_rgb = ink36_key,
          .ink36_fore_rgb = ink36_fore,
          .depth = image->depth,
          .d85 = d85,
          .force_opaque = image->force_opaque,
          .is_ink36 = is_ink36,
          .colorize = d85 && ((fore_px & 0xffffffu) != 0u || (back_px & 0xffffffu) != 0xffffffu),
          .flip_h = modern && s->custom_quad && s->flip_h,
          .flip_v = modern && s->custom_quad && s->flip_v,
          .has_quad = transformed,
      };
      if (transformed) {
        for (unsigned k = 0; k < 8; k += 2) {
          cmd.quad[k] = q[k] + (float)fdx;
          cmd.quad[k + 1] = q[k + 1] + (float)fdy;
        }
      }
      wc_gpu_flush_cpu(c);
      if (c->gpu.draw_bitmap(c->gpu.ctx, &cmd)) {
        uint64_t area = rect_pixels(gcl, gct, gcr, gcb);
        bitmap_work(c, d, s, area, area, inverse, translated, translated_bounds);
        return;
      }
    }
    wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
  }
  if (plain) {
    // The common case: each column's source mapped once, rows and columns
    // outside the image's covered rectangle skipped, opaque pixels stored.
    unsigned columns[WC_MAX_WIDTH];
    int first = cr, last = cl;
    bool unit_x = span_x == (int64_t)w;
    bool unit_y = span_y == (int64_t)h;
    if (unit_x) {
      int cov_l = l + source_x + (int)image->cover_l;
      int cov_r = l + source_x + (int)image->cover_r;
      first = cl > cov_l ? cl : cov_l;
      last = cr < cov_r ? cr : cov_r;
      if (first < last)
        for (int x = first; x < last; x++)
          columns[x] = (unsigned)(x - l - source_x);
    } else {
      for (int x = cl; x < cr; x++) {
        unsigned sx = (unsigned)(((int64_t)(x - l) * 2 + 1) * w / (span_x * 2));
        if (sx >= w)
          sx = w - 1;
        columns[x] = sx - (unsigned)source_x;
        if ((int64_t)sx >= (int64_t)source_x + image->cover_l &&
            (int64_t)sx < (int64_t)source_x + image->cover_r) {
          if (x < first)
            first = x;
          last = x + 1;
        }
      }
    }
    uint8_t alpha_lut[256];
    if (opacity < 100)
      for (unsigned k = 0; k < 256; k++)
        alpha_lut[k] = (uint8_t)(k * opacity / 100u);
    const bool has_cov = image->coverage != NULL;
    const bool force_op = image->force_opaque;
    const bool full_op = opacity >= 100;
    const unsigned flat_alpha = opacity < 100 ? (255u * opacity / 100u) : 255u;
    WC_PARALLEL_ROWS(first < last ? (uint64_t)(last - first) * (unsigned)(cb > ct ? cb - ct : 0) : 0,
                     reduction(+:scanned))
    for (int y = ct; y < cb; y++) {
      if (first >= last) continue;
      unsigned sy = unit_y ? (unsigned)(y - t)
                           : (unsigned)(((int64_t)(y - t) * 2 + 1) * h / (span_y * 2));
      if (sy >= h)
        sy = h - 1;
      if ((int64_t)sy < (int64_t)source_y + image->cover_t ||
          (int64_t)sy >= (int64_t)source_y + image->cover_b)
        continue;
      sy -= (unsigned)source_y;
      scanned += (unsigned)(last - first);
      uint32_t *row = &target(c)[(size_t)y * c->width];
      const uint32_t *source = &image->pixels[(size_t)sy * stride];
      if (!has_cov && unit_x) {
        const uint32_t *src_span = source + columns[first];
        uint32_t *dst_span = row + first;
        int n = last - first;
        if (force_op) {
          if (full_op) {
            for (int x = 0; x < n; x++)
              dst_span[x] = src_span[x] | 0xff000000u;
          } else {
            for (int x = 0; x < n; x++)
              dst_span[x] = dg_rgba_blend(dst_span[x], src_span[x] & 0xffffffu, flat_alpha);
          }
        } else if (full_op) {
#ifdef WC_HAVE_NEON
          wc_plain_row_opaque_dst_neon(dst_span, src_span, n);
#else
          for (int x = 0; x < n; x++) {
            uint32_t pixel = src_span[x];
            unsigned coverage = pixel >> 24;
            if (!coverage) continue;
            if (coverage == 255u) dst_span[x] = pixel;
            else dst_span[x] = dg_rgba_blend(dst_span[x], pixel & 0xffffffu, coverage);
          }
#endif
        } else {
          for (int x = 0; x < n; x++) {
            uint32_t pixel = src_span[x];
            unsigned coverage = pixel >> 24;
            if (!coverage) continue;
            dst_span[x] = dg_rgba_blend(dst_span[x], pixel & 0xffffffu, alpha_lut[coverage]);
          }
        }
      } else if (!has_cov && force_op && full_op) {
        for (int x = first; x < last; x++)
          row[x] = source[columns[x]] | 0xff000000u;
      } else if (!has_cov && !force_op && full_op) {
        for (int x = first; x < last; x++) {
          uint32_t pixel = source[columns[x]];
          unsigned coverage = pixel >> 24;
          if (!coverage) continue;
          if (coverage == 255u) row[x] = pixel;
          else row[x] = dg_rgba_blend(row[x], pixel & 0xffffffu, coverage);
        }
      } else {
        const uint8_t *cov_row = has_cov ? &image->coverage[(size_t)sy * stride] : NULL;
        for (int x = first; x < last; x++) {
          unsigned sx = columns[x];
          uint32_t pixel = source[sx];
          unsigned coverage = cov_row ? cov_row[sx]
                              : force_op ? 255u : pixel >> 24;
          if (!coverage)
            continue;
          if (coverage == 255u && full_op)
            row[x] = pixel | 0xff000000u;
          else
            blend(&row[x], pixel & 0xffffffu, full_op ? coverage : alpha_lut[coverage]);
        }
      }
    }
    bitmap_work(c,d,s,scanned,scanned,inverse,translated,translated_bounds);
    return;
  }
  // Keep the original float expression and sampling phase, but evaluate it
  // once per column/row for ordinary axis-aligned sprites (including masks
  // and partially blended films). Transparent cropped margins need no work.
  unsigned columns[WC_MAX_WIDTH];
  bool mapped = !transformed;
  if (d10 && (image->linked_member || c->film_transform_count)) mapped = false;
  if (mapped) {
    int first = cr, last = cl;
    for (int x = cl; x < cr; x++) {
      unsigned sx = (unsigned)(((int64_t)(x - l) * 2 + 1) * w / (span_x * 2));
      if (sx >= w) sx = w - 1;
      columns[x] = sx;
      if ((int64_t)sx >= (int64_t)source_x + image->cover_l &&
          (int64_t)sx < (int64_t)source_x + image->cover_r) {
        if (x < first) first = x;
        last = x + 1;
      }
    }
    cl = first; cr = last;
  }
  // A raster-aligned film stack maps columns and rows independently: each
  // column's and row's source sample, with the same float expressions as the
  // per-pixel inverse mapping below, is evaluated once. UINT_MAX marks an axis
  // that falls outside an ancestor or the sprite.
  unsigned film_rows[WC_MAX_HEIGHT];
  bool film_axes = d10 && c->film_transform_count && !transformed && !image->linked_member &&
      !c->film_clip_disabled &&
      dg_film_transform_separable(c->film_transform, c->film_transform_count);
  if (film_axes) {
    int first = cr, last = cl;
    for (int x = cl; x < cr; x++) {
      float sample_x;
      columns[x] = UINT_MAX;
      if (!dg_film_transform_x(c->film_transform, c->film_transform_count,
                               x + 0.5f, &sample_x) ||
          sample_x < l || sample_x >= r) continue;
      float u = (sample_x - l) / span_x;
      columns[x] = (unsigned)(u * w);
      if (x < first) first = x;
      last = x + 1;
    }
    for (int y = ct; y < cb; y++) {
      float sample_y;
      film_rows[y] = UINT_MAX;
      if (!dg_film_transform_y(c->film_transform, c->film_transform_count,
                               y + 0.5f, &sample_y) ||
          sample_y < t || sample_y >= b) continue;
      float v = (sample_y - t) / span_y;
      film_rows[y] = (unsigned)(v * h);
    }
    cl = first; cr = last;
  }
  // With independent axes, each column's and row's final source index
  // (clamped, inside the image, relative to its origin) is known up front.
  bool axes = mapped || film_axes;
  bool unit_axes_x = false;
  if (axes) {
    for (int x = cl; x < cr; x++) {
      unsigned sx = columns[x];
      if (sx == UINT_MAX) continue;
      if (sx >= w) sx = w - 1;
      columns[x] = (int64_t)sx < source_x || (int64_t)sx >= (int64_t)source_x + image->width
          ? UINT_MAX : sx - (unsigned)source_x;
    }
    if (cl < cr && columns[cl] != UINT_MAX) {
      unit_axes_x = true;
      unsigned base = columns[cl];
      for (int x = cl + 1; x < cr; x++)
        if (columns[x] != base + (unsigned)(x - cl)) {
          unit_axes_x = false;
          break;
        }
    }
  }
  const uint32_t *stage_pal = modern ? dg_stage_palette(d) : NULL;
  uint32_t fore = modern ? opaque_rgb(s->value.flags & 16 ? s->value.fore_rgb : stage_pal[s->value.fore & 255]) : 0;
  uint32_t back = modern ? opaque_rgb(s->value.flags & 32 ? s->value.back_rgb : stage_pal[s->value.back & 255]) : 0;
  // Hoist ink 36 key color calculation outside the pixel loop.
  const bool is_ink36 = modern && ink == 36 && !image->rich_text;
  uint32_t ink36_key_rgb = 0, ink36_fore_pixel = 0;
  if (is_ink36) {
    uint32_t key = s->value.flags & 32 ? s->value.back_rgb : stage_pal[s->value.back & 255];
    if (image->rgb555)
      key = five(key >> 19 & 31) << 16 | five(key >> 11 & 31) << 8 | five(key >> 3 & 31);
    ink36_key_rgb = opaque_rgb(key) & 0xffffffu;
    if (image->depth == 1) {
      uint32_t fore_key = s->value.flags & 16 ? s->value.fore_rgb : stage_pal[s->value.fore & 255];
      ink36_fore_pixel = opaque_rgb(fore_key);
    }
  }
  // Hoist Mask9 parameters outside the pixel loop.
  const bool fast_mask9 = modern && d85 && ink == 9 && opacity > 0;
  const unsigned mask9_op_weight = opacity < 100u ? (opacity * 255u + 49u) / 100u : 256u;
  const bool mask9_identity_color = (fore & 0xffffffu) == 0u && (back & 0xffffffu) == 0xffffffu;
  const bool use_arith = modern && (arithmetic_ink(ink) || (d85 && (controlled || ink == 9)));
  uint8_t alpha_lut[256];
  if (!use_arith && !fast_mask9 && opacity < 100u)
    for (unsigned k = 0; k < 256; k++)
      alpha_lut[k] = (uint8_t)(k * opacity / 100u);
  const bool has_cov = image->coverage != NULL;
  const bool force_op = image->force_opaque;
  uint64_t mask_fast = 0, mask_fallback = 0, per_pixel_film = 0;
  WC_PARALLEL_ROWS(rect_area(cl, ct, cr, cb),
                   reduction(+:scanned,sampled,mask_fast,mask_fallback,per_pixel_film))
  for (int y = ct; y < cb; y++) {
    unsigned row_source = 0;
    if (mapped) {
      row_source = (unsigned)(((int64_t)(y - t) * 2 + 1) * h / (span_y * 2));
      if (row_source >= h) row_source = h - 1;
      if ((int64_t)row_source < (int64_t)source_y + image->cover_t ||
          (int64_t)row_source >= (int64_t)source_y + image->cover_b) continue;
    }
    if (film_axes) {
      if (film_rows[y] == UINT_MAX) continue;
      row_source = film_rows[y];
    }
    if(cr>cl)scanned+=(unsigned)(cr-cl);
    if (axes) {
      if (row_source >= h) row_source = h - 1;
      if ((int64_t)row_source < source_y ||
          (int64_t)row_source >= (int64_t)source_y + image->height) continue;
      row_source -= (unsigned)source_y;
    }
    uint32_t *row = &target(c)[(size_t)y * c->width];
    // Specialized contiguous Mask9 fast path (Ghosts rain/ghost layers & D8.5 masked sprites).
    if (axes && fast_mask9 && !has_cov && !force_op && unit_axes_x) {
      const uint32_t *src_span = &image->pixels[(size_t)row_source * stride + columns[cl]];
      uint32_t *dst_span = row + cl;
      int n = cr - cl;
      sampled += (unsigned)n;
#ifdef WC_HAVE_NEON
      mask_fast += wc_mask_ink_row_neon(dst_span, src_span, n, opacity,
                                        mask9_op_weight, mask9_identity_color,
                                        fore, back, &mask_fallback);
#else
      for (int x = 0; x < n; x++) {
        uint32_t pixel = src_span[x];
        unsigned coverage = pixel >> 24;
        if (!coverage) continue;
        if ((dst_span[x] >> 24) == 255u) {
          dst_span[x] = dg_rgba_mask_ink_w(dst_span[x], pixel, coverage,
                                           mask9_op_weight, mask9_identity_color,
                                           fore, back);
          mask_fast++;
        } else {
          arithmetic(true, &dst_span[x], pixel, 9u, coverage, opacity, fore, back);
        }
      }
#endif
      continue;
    }
    // Specialized scaled/gapped axes Mask9 path.
    if (axes && fast_mask9 && !has_cov && !force_op) {
      const uint32_t *src_row = &image->pixels[(size_t)row_source * stride];
      for (int x = cl; x < cr; x++) {
        unsigned sx = columns[x];
        if (sx == UINT_MAX) continue;
        sampled++;
        uint32_t pixel = src_row[sx];
        unsigned coverage = pixel >> 24;
        if (!coverage) continue;
        if ((row[x] >> 24) == 255u) {
          row[x] = dg_rgba_mask_ink_w(row[x], pixel, coverage, mask9_op_weight,
                                      mask9_identity_color, fore, back);
          mask_fast++;
        } else {
          arithmetic(true, &row[x], pixel, 9u, coverage, opacity, fore, back);
        }
      }
      continue;
    }
    // Specialized axes ink 36 (BkgndTransparent) without arithmetic/D8.5 color controls.
    if (axes && is_ink36 && !use_arith && !has_cov && image->depth != 1) {
      const uint32_t *src_row = &image->pixels[(size_t)row_source * stride];
      const bool full_op = opacity >= 100u;
      for (int x = cl; x < cr; x++) {
        unsigned sx = columns[x];
        if (sx == UINT_MAX) continue;
        sampled++;
        uint32_t pixel = src_row[sx];
        unsigned coverage = force_op ? 255u : pixel >> 24;
        if (!coverage || (pixel & 0xffffffu) == ink36_key_rgb) continue;
        if (coverage == 255u && full_op) row[x] = pixel | 0xff000000u;
        else row[x] = dg_rgba_blend(row[x], pixel & 0xffffffu, full_op ? coverage : alpha_lut[coverage]);
      }
      continue;
    }
    for (int x = cl; x < cr; x++) {
      unsigned sx, sy;
      if (axes) {
        sx = columns[x];
        if (sx == UINT_MAX) continue;
        sy = row_source;
      } else {
        sx = 0; sy = row_source;
        float u = 0, v = 0;
        float sample_x = x + 0.5f, sample_y = y + 0.5f;
        if (d10 && c->film_transform_count) {
          per_pixel_film++;
          if (!dg_film_transform_point(c->film_transform, c->film_transform_count,
                                       sample_x, sample_y, &sample_x, &sample_y)) continue;
          if (!transformed) {
            if (sample_x < l || sample_y < t || sample_x >= r || sample_y >= b) continue;
            u = (sample_x - l) / span_x; v = (sample_y - t) / span_y;
            sx = (unsigned)(u * w); sy = (unsigned)(v * h);
          }
        }
        if (transformed) {
          if (!dg_quad_uv(q, sample_x, sample_y, &u, &v))
            continue;
          if (modern && s->custom_quad) {
            if (s->flip_h) u = 1 - u;
            if (s->flip_v) v = 1 - v;
          }
          sx = (unsigned)(u * w); sy = (unsigned)(v * h);
        }
        if (d10 && image->linked_member) {
          if (!transformed) { u = (sample_x - l) / span_x; v = (sample_y - t) / span_y; }
          if (!dg_linked_uv(image->linked_member, s, &u, &v)) continue;
          sx = (unsigned)(u * w); sy = (unsigned)(v * h);
        }
        if (sx >= w) sx = w - 1;
        if (sy >= h) sy = h - 1;
        if ((int64_t)sx < source_x || (int64_t)sy < source_y ||
            (int64_t)sx >= (int64_t)source_x + image->width ||
            (int64_t)sy >= (int64_t)source_y + image->height) continue;
        sx -= (unsigned)source_x; sy -= (unsigned)source_y;
      }
      sampled++;
      uint32_t pixel = image->pixels[(size_t)sy * stride + sx];
      unsigned coverage = has_cov ? image->coverage[(size_t)sy * stride + sx]
                          : force_op ? 255u : pixel >> 24;
      if (!coverage) continue;
      if (modern) {
        if (is_ink36) {
          if (image->depth == 1) {
            if (pixel & 0xffffffu) continue;
            pixel = ink36_fore_pixel;
          } else if ((pixel & 0xffffffu) == ink36_key_rgb)
            continue;
        }
        // Full-stage Mask layers (Ghosts' rain) dominate D8.5 scenes.
        if (fast_mask9 && (row[x] >> 24) == 255u) {
          row[x] = dg_rgba_mask_ink_w(row[x], pixel, coverage, mask9_op_weight,
                                      mask9_identity_color, fore, back);
          mask_fast++;
          continue;
        }
        if (use_arith) {
          if (fast_mask9 && (row[x] >> 24) == 255u)
            mask_fallback++;
          arithmetic(d85, &row[x], pixel, ink, coverage, opacity, fore, back);
          continue;
        }
      }
      blend(&row[x], pixel & 0xffffffu, opacity >= 100u ? coverage : alpha_lut[coverage]);
    }
  }
  c->work.mask_ink_pixels += mask_fast;
  c->work.mask_ink_fallback_pixels += mask_fallback;
  c->work.per_pixel_film_pixels += per_pixel_film;
  bitmap_work(c,d,s,scanned,sampled,inverse,translated,translated_bounds);
}

static uint32_t indexed_color(const dg_runtime_t *d, unsigned index) {
  return opaque_rgb(dg_stage_palette(d)[index & 255]);
}
static uint32_t sprite_color(const dg_runtime_t *d, const dg_sprite_t *s,
                             bool back) {
  uint32_t rgb = back ? s->value.back_rgb : s->value.fore_rgb;
  if (!(s->value.flags & (back ? 32 : 16)))
    return indexed_color(d, back ? s->value.back : s->value.fore);
  return opaque_rgb(rgb);
}

// Prompt text written into a converted Flash member's named edit fields draws
// above the flattened card: wrapped in
// authored member space with the field's measured advances, so the lines
// agree with the textHeight the scripts read.
static void draw_flash_overlays(wc_t *c, dg_runtime_t *d, unsigned channel,
                                const dg_sprite_t *s, const dg_member_t *m, int ox, int oy, const char *only, bool local) {
  lv_runtime_t *values = d->values;
  static char wrapped[2048];
  for (unsigned f = 0; m && f < m->flash_field_count; f++) {
    const dg_flash_field_t *field = &m->flash_fields[f];
    if (only && dg_flash_field_find(m, only) != field) continue;
    // A field the scripts have addressed reads its live state from the
    // object bag; an untouched one shows its authored initial text.
    lv_t bag = {0};
    for (unsigned n = 0; n < d->flash_object_count; n++)
      if (d->flash_objects[n].sprite == channel &&
          d->flash_objects[n].member == m->id &&
          dg_flash_field_find(m, d->flash_objects[n].name) == field) {
        bag = values->roots[DG_FLASH_ROOT + n];
        break;
      }
    const char *text = field->text;
    int fx = field->x, fy = field->y, fw = field->width, fh = field->height;
    unsigned size = field->style->size;
    unsigned opacity = dg_sprite_opacity(d, s);
    uint32_t color = opaque_rgb(field->style->color);
    if (lv_type(bag) == LV_PROPLIST) {
      if (!lv_truth(values, lv_get(values, NULL, "_visible", bag)))
        continue;
      lv_t value = lv_get(values, NULL, "text", bag);
      if (lv_type(value) != LV_STRING)
        continue;
      text = lv_cstr(values, value);
      lv_t v;
      if (lv_type((v = lv_get(values, NULL, "_alpha", bag))) == LV_NUMBER) {
        double alpha = lv_numeric(v);
        if (!isfinite(alpha)) { lv_fail(values, "invalid Flash text alpha"); return; }
        opacity = (unsigned)(opacity * (alpha < 0 ? 0 : alpha > 100 ? 100 : alpha) / 100);
      }
      if (lv_type((v = lv_get(values, NULL, "_x", bag))) == LV_NUMBER) fx = (int)lv_numeric(v);
      if (lv_type((v = lv_get(values, NULL, "_y", bag))) == LV_NUMBER) fy = (int)lv_numeric(v);
      if (lv_type((v = lv_get(values, NULL, "_width", bag))) == LV_NUMBER) fw = (int)lv_numeric(v);
      if (lv_type((v = lv_get(values, NULL, "_height", bag))) == LV_NUMBER) fh = (int)lv_numeric(v);
      if (lv_type((v = lv_get(values, NULL, "size", bag))) == LV_NUMBER && lv_numeric(v) > 0)
        size = (unsigned)lv_numeric(v);
      if (lv_type((v = lv_get(values, NULL, "color", bag))) == LV_COLOR)
        color = opaque_rgb((uint32_t)lv_id(v));
    }
    if (local) { fx = fy = 0; fw = s->value.width; fh = s->value.height; opacity = 100; }
    if (!*text)
      continue;
    dg_flash_field_wrap(field, size, text, fw, wrapped, sizeof(wrapped));
    const dg_text_style_t *st = field->style;
    int ascent = st->ascent;
    if (size != st->size)
      ascent = ascent * (int)size / (st->size ? (int)st->size : 1);
    int line_height = (int)size + (field->leading < 0 ? 0 : field->leading);
    wc_text_style_t style = {st->font_id, size, st->align,
                             ascent, line_height, 0};
    int al, at, ar, ab;
    dg_sprite_bounds(d, s, &al, &at, &ar, &ab);
    al += ox; ar += ox; at += oy; ab += oy;
    float sx = m->width ? (float)(ar - al) / m->width : 1.0f;
    float sy = m->height ? (float)(ab - at) / m->height : 1.0f;
    // The SWF renderer keeps a two-pixel gutter inside the field bounds.
    int l = al + (int)((fx + field->margin_left + field->indent) * sx) + 2;
    int t = at + (int)(fy * sy) + 2;
    int r = al + (int)((fx + fw - field->margin_right) * sx) - 2;
    int b = at + (int)((fy + fh) * sy);
    if(!wc_draw_text(c, wrapped, style.font ? &style : NULL, color & 0xffffffu, opacity * 255 / 100, l, t, r, b,
              NULL, 0, 0)) lv_fail(d->values,"Flash text rasterization failed: font, allocation or dimensions");
  }
}
static void draw_flash_field(wc_t *c, dg_runtime_t *d, unsigned parent,
    const dg_member_t *member, const dg_film_layer_t *layer, int ox, int oy) {
  const dg_flash_field_t *field = dg_flash_field_find(member, layer->name);
  if (!field) { lv_fail(d->values, "missing Flash field layer"); return; }
  dg_flash_plane_t layout;
  if (!dg_flash_field_plane(d, parent, member, field, layer, &layout)) return;
  unsigned width, height;
  width = layout.width; height = layout.height;
  size_t stage_bytes = wc_stage_bytes(c);
  uint32_t *plane = malloc((size_t)width * height * sizeof(*plane));
  uint32_t *scratch = malloc(stage_bytes);
  if (!plane || !scratch) { free(plane); free(scratch); lv_fail(d->values, "Flash field framebuffer allocation"); return; }
  uint32_t *prev_target = c->target;
  unsigned transforms=c->film_transform_count;
  int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
  c->target = scratch;
  c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
  c->film_transform_count=0;
  dg_member_t local_member = *member;
  local_member.width = (uint16_t)layout.width; local_member.height = (uint16_t)layout.height;
  dg_sprite_t local_sprite = {.value = {.width = layout.width, .height = layout.height,
      .type = 16, .blend = 100}, .visible = true, .stretch = true, .custom_quad = true,
      .quad = {0, 0, (float)layout.width, 0, (float)layout.width, (float)layout.height, 0, (float)layout.height}};
  for (unsigned top = 0; top < height && !d->values->failed; top += c->height)
    for (unsigned left = 0; left < width && !d->values->failed; left += c->width) {
      memset(scratch, 0, stage_bytes);
      draw_flash_overlays(c, d, parent, &local_sprite, &local_member,
          -((int)left), -((int)top), layer->name, true);
      unsigned rows = height - top < c->height ? height - top : c->height;
      unsigned columns = width - left < c->width ? width - left : c->width;
      for (unsigned y = 0; y < rows; y++)
        memcpy(plane + (size_t)(top + y) * width + left,
               scratch + (size_t)y * c->width, columns * sizeof(*plane));
    }
  free(scratch);
  c->target = prev_target;
  c->film_transform_count=transforms;
  c->clip_l=prev_cl;c->clip_t=prev_ct;c->clip_r=prev_cr;c->clip_b=prev_cb;
  if (!d->values->failed) {
    wc_image_t image = {.width = width, .height = height, .pixels = plane, .follow_alpha = true};
    image_coverage(&image);
    int l,t,r,b; dg_sprite_bounds(d, &layout.sprite, &l,&t,&r,&b);
    l = (l + ox); r = (r + ox);
    t = (t + oy); b = (b + oy);
    if (r > l && b > t)
      draw_bitmap(c,d,&layout.sprite,&image,l,t,r,b,8,dg_sprite_opacity(d, &layout.sprite),ox,oy);
  }
  free(plane);
}
typedef struct { wc_t *compositor; dg_runtime_t *director; } wc_flash_context_t;
static bool wc_flash_asset(void *context,const dg_film_layer_t *layer,dg_flash_raster_t *out) {
  wc_flash_context_t *ctx=context;unsigned width,height;
  width = layer->value.width; height = layer->value.height;
  const wc_image_t *image=wc_image(ctx->compositor,ctx->director->values,layer->asset,width,height,8);
  if(!image)return false;
  unsigned rw,rh;rw = layer->value.width; rh = layer->value.height;
  int left=layer->value.x,top=layer->value.y;
  if(!dg_flash_raster_allocate(ctx->director,out,left,top,left+(int)rw,top+(int)rh))return false;
  for(unsigned y=0;y<rh;y++)for(unsigned x=0;x<rw;x++)
    out->pixels[(size_t)y*rw+x]=image->pixels[(size_t)(y*image->height/rh)*image->width+x*image->width/rw];
  return true;
}
static bool wc_flash_text(void *context,dg_flash_instance_t *instance,const dg_flash_field_t *field,dg_flash_raster_t *out) {
  wc_flash_context_t *ctx=context;wc_t *c=ctx->compositor;dg_runtime_t *d=ctx->director;
  dg_flash_field_t effective;dg_text_style_t style;if(!dg_flash_field_snapshot(d,instance,field,&effective,&style))return false;
  dg_flash_view_t view;dg_flash_view(instance,&view);unsigned width,height;
  width = effective.width; height = effective.height;
  int left=((int)floorf(view.bounds[0])),top=((int)floorf(view.bounds[1]));
  if(!dg_flash_raster_allocate(d,out,left,top,left+(int)width,top+(int)height))return false;
  size_t stage_bytes = wc_stage_bytes(c);
  uint32_t *scratch=malloc(stage_bytes);
  if(!scratch){free(out->pixels);out->pixels=NULL;lv_fail(d->values,"Flash text stage preservation allocation");return false;}
  uint32_t *prev_target=c->target;
  unsigned transforms=c->film_transform_count;
  int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
  c->target=scratch;
  c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
  c->film_transform_count=0;
  dg_member_t member=*view.member;member.width=effective.width;member.height=effective.height;
  member.flash_fields=&effective;member.flash_field_count=1;
  dg_sprite_t sprite={.value={.type=16,.width=effective.width,.height=effective.height,.blend=100},
    .visible=true,.stretch=true,.custom_quad=true,
    .quad={0,0,effective.width,0,effective.width,effective.height,0,effective.height}};
  for(unsigned y=0;y<height&&!d->values->failed;y+=c->height)
    for(unsigned x=0;x<width&&!d->values->failed;x+=c->width) {
      memset(scratch,0,stage_bytes);
      draw_flash_overlays(c,d,DG_SPRITES,&sprite,&member,-((int)x),-((int)y),NULL,true);
      unsigned rows=height-y<c->height?height-y:c->height,cols=width-x<c->width?width-x:c->width;
      for(unsigned row=0;row<rows;row++)memcpy(out->pixels+(size_t)(y+row)*width+x,scratch+(size_t)row*c->width,cols*4);
    }
  free(scratch);
  c->target=prev_target;
  c->film_transform_count=transforms;
  c->clip_l=prev_cl;c->clip_t=prev_ct;c->clip_r=prev_cr;c->clip_b=prev_cb;
  return !d->values->failed;
}
bool wc_flash_field_hit(wc_t *c, dg_runtime_t *d, struct dg_flash_instance *instance,
                        float x, float y) {
  dg_flash_view_t view;
  if (!dg_flash_view(instance, &view) || !view.field) return false;
  wc_flash_context_t context = {c, d};
  dg_flash_raster_t raster = {0};
  bool ok = wc_flash_text(&context, instance, view.field, &raster), hit = false;
  int px = (int)floorf(x) - raster.left, py = (int)floorf(y) - raster.top;
  if (ok && px >= 0 && py >= 0 && px < (int)raster.width && py < (int)raster.height)
    hit = (raster.pixels[(size_t)py * raster.width + (unsigned)px] >> 24) != 0;
  free(raster.pixels);
  return hit;
}

// A digital video sprite shows the frame the host has decoded for its current
// time, stretched to the sprite's bounds.
static void draw_video(wc_t *c, dg_runtime_t *owner, unsigned sprite, const dg_sprite_t *s,
                       int l, int t, int r, int b, unsigned opacity, int ox, int oy) {
  int cl = l, ct = t, cr = r, cb = b;
  if (dg_p_d10(&owner->profile))
    film_destination_bounds(c, &cl, &ct, &cr, &cb);
  else
    wc_clip_rect(c, &cl, &ct, &cr, &cb);
  if (cr <= cl || cb <= ct) return;
  bool axis_aligned = !c->film_transform_count &&
      !(s->value.rotation || s->value.skew || s->flip_h || s->flip_v || s->custom_quad) &&
      r > l && b > t;
  // Zero-copy GPU YUV420 path: avoids CPU BT.601 conversion and bounce copies.
  if (c->gpu_scene_open && !c->target && !c->film_transform_count &&
      c->host.video_yuv && c->gpu.draw_video_yuv) {
    wc_video_yuv_t yuv = {0};
    if (c->host.video_yuv(c->host.ctx, owner, sprite, &yuv) &&
        yuv.y && yuv.u && yuv.v && yuv.width && yuv.height) {
      float quad[8];
      bool quad_ok = axis_aligned;
      if (!axis_aligned) {
        dg_sprite_quad(owner, s, quad);
        for (unsigned at = 0; at < 8; at += 2) { quad[at] += ox; quad[at + 1] += oy; }
        quad_ok = fabsf((quad[0] + quad[4]) - (quad[2] + quad[6])) < 0.05f &&
                  fabsf((quad[1] + quad[5]) - (quad[3] + quad[7])) < 0.05f;
      }
      if (quad_ok) {
        wc_gpu_video_yuv_t cmd = {
            .y = yuv.y, .u = yuv.u, .v = yuv.v,
            .width = yuv.width, .height = yuv.height,
            .y_stride = yuv.y_stride, .u_stride = yuv.u_stride, .v_stride = yuv.v_stride,
            .revision = yuv.revision,
            .dst_l = l, .dst_t = t, .dst_r = r, .dst_b = b,
            .clip_l = cl, .clip_t = ct, .clip_r = cr, .clip_b = cb,
            .opacity = opacity,
            .flip_h = !axis_aligned && s->custom_quad && s->flip_h,
            .flip_v = !axis_aligned && s->custom_quad && s->flip_v,
            .has_quad = !axis_aligned,
        };
        if (!axis_aligned)
          memcpy(cmd.quad, quad, sizeof(cmd.quad));
        wc_gpu_flush_cpu(c);
        if (c->gpu.draw_video_yuv(c->gpu.ctx, &cmd))
          return;
      }
    }
  }
  static uint32_t frame[1024 * 768];
  unsigned w = 0, h = 0;
  if (!c->host.video_frame ||
      !c->host.video_frame(c->host.ctx, owner, sprite, frame, sizeof(frame) / sizeof(*frame), &w, &h) ||
      !w || !h || (size_t)w * h > sizeof(frame) / sizeof(*frame))
    return;
  if (c->gpu_scene_open && !c->target && c->gpu.draw_bitmap && !c->film_transform_count) {
    float quad[8];
    bool quad_ok = axis_aligned;
    if (!axis_aligned) {
      dg_sprite_quad(owner, s, quad);
      for (unsigned at = 0; at < 8; at += 2) { quad[at] += ox; quad[at + 1] += oy; }
      quad_ok = fabsf((quad[0] + quad[4]) - (quad[2] + quad[6])) < 0.05f &&
                fabsf((quad[1] + quad[5]) - (quad[3] + quad[7])) < 0.05f;
    }
    if (quad_ok) {
      wc_gpu_bitmap_t cmd = {
          .tex_id = 0,
          .pixels = frame,
          .width = w,
          .height = h,
          .stride = w,
          .source_width = w,
          .source_height = h,
          .dst_l = l,
          .dst_t = t,
          .dst_r = r,
          .dst_b = b,
          .clip_l = cl,
          .clip_t = ct,
          .clip_r = cr,
          .clip_b = cb,
          .ink = 0,
          .opacity = opacity,
          .fore_rgb = 0u,
          .back_rgb = 0xffffffu,
          .d85 = false,
          .force_opaque = true,
          .flip_h = !axis_aligned && s->custom_quad && s->flip_h,
          .flip_v = !axis_aligned && s->custom_quad && s->flip_v,
          .has_quad = !axis_aligned,
      };
      if (!axis_aligned)
        memcpy(cmd.quad, quad, sizeof(cmd.quad));
      wc_gpu_flush_cpu(c);
      if (c->gpu.draw_bitmap(c->gpu.ctx, &cmd))
        return;
    }
    wc_gpu_prepare_cpu(c, cl, ct, cr, cb);
  }
  unsigned alpha = 255u * opacity / 100u;
  if (axis_aligned) {
    unsigned columns[WC_MAX_WIDTH];
    float span_x = (float)(r - l), span_y = (float)(b - t);
    bool unit_x = (r - l) == (int)w;
    for (int x = cl; x < cr; x++) {
      unsigned sx = unit_x ? (unsigned)(x - l) : (unsigned)(((x - l + 0.5f) / span_x) * w);
      columns[x] = sx >= w ? w - 1 : sx;
    }
    bool unit_y = (b - t) == (int)h;
    WC_PARALLEL_ROWS(rect_area(cl, ct, cr, cb), )
    for (int y = ct; y < cb; y++) {
      unsigned sy = unit_y ? (unsigned)(y - t) : (unsigned)(((y - t + 0.5f) / span_y) * h);
      if (sy >= h) sy = h - 1;
      uint32_t *row = &target(c)[(size_t)y * c->width];
      const uint32_t *src = &frame[(size_t)sy * w];
      if (alpha == 255u) {
        if (unit_x) {
          const uint32_t *sp = src + (cl - l);
          for (int x = cl; x < cr; x++)
            row[x] = sp[x - cl] | 0xff000000u;
        } else {
          for (int x = cl; x < cr; x++)
            row[x] = src[columns[x]] | 0xff000000u;
        }
      } else {
        for (int x = cl; x < cr; x++)
          row[x] = dg_rgba_blend(row[x], src[columns[x]] & 0xffffffu, alpha);
      }
    }
    return;
  }
  float quad[8];
  dg_sprite_quad(owner,s,quad);
  for (unsigned at = 0; at < 8; at += 2) { quad[at] += ox; quad[at + 1] += oy; }
  for (int y = ct; y < cb; y++) {
    for (int x = cl; x < cr; x++) {
      float u,v;
      float px=x+0.5f,py=y+0.5f;
      if (c->film_transform_count &&
          !dg_film_transform_point(c->film_transform,c->film_transform_count,
                                   px,py,&px,&py)) continue;
      if (!dg_quad_uv(quad,px,py,&u,&v)) continue;
      if (dg_p_modern(&owner->profile) && s->custom_quad) {
        if (s->flip_h) u = 1 - u;
        if (s->flip_v) v = 1 - v;
      }
      unsigned sx = (unsigned)(u*w), sy = (unsigned)(v*h);
      if (sx >= w) sx = w-1;
      if (sy >= h) sy = h-1;
      blend(&target(c)[(size_t)y * c->width + (size_t)x], frame[(size_t)sy * w + sx] & 0xffffffu,
            alpha);
    }
  }
}

// One sprite (or trail), as the scene draws it in channel order.
static void draw_scene(wc_t *, dg_runtime_t *, int, int, bool);

static void draw_sprite(wc_t *, dg_runtime_t *, unsigned, const dg_sprite_t *, int, int);
static void draw_transformed_text(wc_t *c, dg_runtime_t *d, unsigned channel,
    const dg_sprite_t *sprite, int l, int t, int r, int b, int ox, int oy) {
  dg_sprite_t flat = *sprite;
  flat.value.rotation = flat.value.skew = 0;
  flat.flip_h = flat.flip_v = flat.custom_quad = false;
  flat.value.blend = 100; flat.value.thickness |= DG_HAS_BLEND;
  int left, top, right, bottom;
  dg_sprite_bounds(d, &flat, &left, &top, &right, &bottom);
  if (right <= left || bottom <= top) return;
  unsigned width = (unsigned)(right - left), height = (unsigned)(bottom - top);
  if (width > 16384 || height > 16384 || (size_t)width * height > 16u * 1024u * 1024u) {
    lv_fail(d->values, "transformed text dimensions exceed bound"); return;
  }
  size_t stage_bytes = wc_stage_bytes(c);
  uint32_t *plane = malloc((size_t)width * height * sizeof(*plane));
  uint32_t *scratch = malloc(stage_bytes);
  if (!plane || !scratch) {
    free(plane); free(scratch); lv_fail(d->values, "transformed text allocation"); return;
  }
  uint32_t *prev_target = c->target;
  flat.value.x -= left; flat.value.y -= top;
  unsigned transforms=c->film_transform_count;
  int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
  c->target = scratch;
  c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
  c->film_transform_count=0;
  for (unsigned y = 0; y < height && !d->values->failed; y += c->height)
    for (unsigned x = 0; x < width && !d->values->failed; x += c->width) {
      memset(scratch, 0, stage_bytes);
      draw_sprite(c,d,channel,&flat,-((int)x),-((int)y));
      unsigned rows = height - y < c->height ? height - y : c->height;
      unsigned columns = width - x < c->width ? width - x : c->width;
      for (unsigned row = 0; row < rows; row++)
        memcpy(plane + (size_t)(y + row) * width + x, scratch + (size_t)row * c->width,
               columns * sizeof(*plane));
    }
  free(scratch);
  c->target = prev_target;
  c->film_transform_count=transforms;
  c->clip_l=prev_cl;c->clip_t=prev_ct;c->clip_r=prev_cr;c->clip_b=prev_cb;
  if (!d->values->failed) {
    unsigned opacity = dg_sprite_opacity(d, sprite);
    for (size_t at = 0; at < (size_t)width * height; at++)
      plane[at] = (plane[at] & 0xffffffu) | ((plane[at] >> 24) * opacity / 100) << 24;
    wc_image_t image = {.width = width, .height = height, .pixels = plane, .follow_alpha = true};
    image_coverage(&image);
    dg_sprite_t parent = *sprite;
    parent.value.fore_rgb = 0; parent.value.back_rgb = 0xffffffu; parent.value.flags |= 48;
    draw_bitmap(c,d,&parent,&image,l,t,r,b,8,100,ox,oy);
  }
  free(plane);
}

static void draw_film_direct(wc_t *c, dg_runtime_t *d, unsigned parent,
    const dg_sprite_t *sprite, const dg_member_t *member,
    const dg_film_frame_t *frame, int ox, int oy) {
  if (c->film_transform_count >= 8 || c->film_depth >= 8) {
    lv_fail(d->values,"film loop direct transform nesting exceeded"); return;
  }
  dg_film_transform_t transform;
  dg_film_transform_init(d,sprite,member,ox,oy,
      1.0f,&transform);
  unsigned previous=c->film_transform_count;
  // The common authored800x600 container contributes no mapping or clipping
  // beyond the stage itself, so its children retain their ordinary fast paths.
  if (previous || !dg_film_transform_full_identity(&transform,c->width,c->height))
    c->film_transform[c->film_transform_count++]=transform;
  c->film_depth++;
  for (unsigned i=0; i<frame->count && !d->values->failed; i++) {
    const dg_film_layer_t *layer=&frame->layers[i];
    dg_sprite_t child;
    if (!dg_film_layer_sprite(d,parent,layer,&child)) continue;
    if (layer->asset && *layer->asset) {
      unsigned width,height;
      width = layer->value.width; height = layer->value.height;
      const wc_image_t *image=wc_image(c,d->values,layer->asset,width,height,child.value.ink);
      if (!image) continue;
      int l,t,r,b;dg_sprite_bounds(d,&child,&l,&t,&r,&b);
      draw_bitmap(c,d,&child,image,l,t,
          r,b,child.value.ink,dg_sprite_opacity(d, &child),0,0);
    } else if (!layer->value.member && layer->name && *layer->name) {
      dg_sprite_t field_parent={.value={.member=member->id,.type=16,
          .x=member->reg_x,.y=member->reg_y,.width=member->width,.height=member->height,
          .blend=100},.visible=true,.stretch=true};
      if (layer->affine) draw_flash_field(c,d,parent,member,layer,0,0);
      else draw_flash_overlays(c,d,parent,&field_parent,member,0,0,layer->name,false);
    } else draw_sprite(c,d,DG_SPRITES,&child,0,0);
  }
  c->film_depth--;
  c->film_transform_count=previous;
}

static void draw_sprite(wc_t *c, dg_runtime_t *d, unsigned i, const dg_sprite_t *s,
                        int ox, int oy) {
  lv_runtime_t *values = d->values;
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const bool d5 = dg_p_d5(&d->profile);
  const dg_member_t *m = dg_member(d, s->value.member);
  dg_sprite_t direct_stage;
  if (d10 && m && m->flash_direct_to_stage) {
    direct_stage=*s; s=&direct_stage;
    direct_stage.value.ink=8; direct_stage.value.blend=100;
    direct_stage.value.thickness|=DG_HAS_BLEND;
    direct_stage.value.fore_rgb=0; direct_stage.value.back_rgb=0xffffff;
    direct_stage.value.flags|=48;
  }
  bool driven = d10 && m && m->type == 2 && s == &d->sprites[i] && dg_film_driven(d, i);
  const dg_sprite_t *film_source = s;
  dg_sprite_t film_container;
  if (d10 && dg_film_container_effects(d, m)) {
    dg_film_container_sprite(&film_container, s);
    s = &film_container;
  }
  // Palettes, sounds and script casts have no visual widget in Director.
  if (m && (m->type == 4 || m->type == 6 || m->type == 11 || m->type == 14))
    return;
  if (m && (m->type == 1 || m->type == 2 || m->type == 5 || m->type == 12) && (!m->width || !m->height) &&
      (!d10 || !dg_member_image(d, m->id)))
    return;
  dg_member_t film;
  bool pose = false;
  if (m && m->type == 2 && m->film_count &&
      (!d10 || (!m->film_frames && !m->film_track_count && !driven))) {
    film = *m;
    film.asset = dg_film_asset(m, s);
    film.type = 1;
    m = &film;
    pose = true;
  }
  unsigned opacity = dg_sprite_opacity(d, s);
  if (!s->visible || !s->value.type || !opacity)
    return;
  int l, t, r, b;
  dg_sprite_bounds(d, s, &l, &t, &r, &b);
  l += ox; r += ox;
  t += oy; b += oy;
  if (r <= l || b <= t || (
      (!d10 || !c->film_transform_count) &&
      (r <= 0 || b <= 0 || l >= (int)c->width || t >= (int)c->height)))
    return;
  if ((!d10 || !c->film_transform_count) &&
      !(m && (m->type == 3 || m->type == 7 || m->flash_field_count)) &&
      (r <= c->clip_l || b <= c->clip_t || l >= c->clip_r || t >= c->clip_b))
    return;
  if (modern && m && (m->type == 3 || m->type == 7) &&
      (s->value.rotation || s->value.skew || s->flip_h || s->flip_v || s->custom_quad)) {
    draw_transformed_text(c,d,i,s,l,t,r,b,ox,oy); return;
  }
  if (d10 && m && m->type==2 && m->flash_clip_count) {
    wc_flash_context_t context={c,d};
    dg_flash_raster_host_t host={.context=&context,.scale=1.0f,
      .asset=wc_flash_asset,.text=wc_flash_text};
    dg_flash_raster_t plane;
    if(dg_flash_render(d,i,&host,&plane)&&plane.pixels) {
      wc_image_t image={.width=plane.width,.height=plane.height,.pixels=plane.pixels,.follow_alpha=true};
      image_coverage(&image);
      // Director 10.1.1r16 (native Windows probe): Background Transparent
      // (ink 36) makes a Flash member's stage background transparent while
      // keeping interior white vector fills opaque.
      unsigned flash_ink = s->value.ink == 36 ? 0 : s->value.ink;
      draw_bitmap(c,d,s,&image,l,t,r,b,flash_ink,opacity,ox,oy);
    }
    free(plane.pixels);return;
  }
  if (d10 && m && m->type == 2 && (m->film_frames || m->film_track_count || driven)) {
    unsigned width, height;
    width = m->width; height = m->height;
    if (!width || !height || (size_t)width * height > 16u * 1024u * 1024u || c->film_depth >= 8) {
      lv_fail(values, "film loop render dimensions or nesting exceeded"); return;
    }
    dg_film_frame_t driven_frame;
    bool resolve = driven || m->film_track_count;
    dg_film_layer_t *driven_layers = resolve ? dg_film_frame_resolve(d, i, film_source, m, &driven_frame) : NULL;
    if (resolve && !driven_layers) return;
    const dg_film_frame_t *frame = resolve ? &driven_frame : &m->film_frames[dg_film_storage_pose(m, s)];
    dg_film_transform_t placement;
    dg_film_transform_init(d,s,m,ox,oy,1.0f,&placement);
    if (dg_film_container_effects(d, m) &&
        (c->film_transform_count || !dg_film_transform_raster_aligned(&placement) ||
         !dg_film_isolated_safe(d,i,m,frame,wc_film_leaf_safe,c,0))) {
      if (!values->failed) draw_film_direct(c,d,i,s,m,frame,ox,oy);
      free(driven_layers); return;
    }
    unsigned film_ink = m->source_xtra == 1 && s->value.ink == 36 ? 0 : s->value.ink;
    wc_film_key_t key=film_key(d,i,film_source,m,frame);
    const wc_image_t *cached=key.valid ? plane_find(c,2,key.data,key.count) : NULL;
    if (cached) {
      draw_bitmap(c,d,s,cached,l,t,r,b,film_ink,opacity,ox,oy);
      free(driven_layers); free(key.data); return;
    }
    dg_film_bounds_t crop=dg_film_bounds(d,i,m,frame,width,height);
    if (!crop.width || !crop.height) { free(driven_layers); free(key.data); return; }
    size_t stage_bytes = wc_stage_bytes(c);
    uint32_t *plane=malloc((size_t)crop.width*crop.height*sizeof(*plane));
    if (!c->film_scratch[c->film_depth]) c->film_scratch[c->film_depth]=malloc(WC_MAX_WIDTH * WC_MAX_HEIGHT * sizeof(uint32_t));
    if (!plane || !c->film_scratch[c->film_depth]) {
      free(plane); free(driven_layers); free(key.data);
      lv_fail(values,"film loop framebuffer allocation"); return;
    }
    uint32_t *previous=c->target;
    unsigned previous_transforms=c->film_transform_count;
    int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
    c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
    c->film_transform_count=0;
    c->target=c->film_scratch[c->film_depth++];
    for (unsigned top = 0; top < crop.height && !values->failed; top += c->height)
      for (unsigned left = 0; left < crop.width && !values->failed; left += c->width) {
        memset(target(c), 0, stage_bytes);
        for (unsigned layer = 0; layer < frame->count && !values->failed; layer++) {
          const dg_film_layer_t *item = &frame->layers[layer];
          int offset_x = -m->film_left - ((int)(crop.left+left));
          int offset_y = -m->film_top - ((int)(crop.top+top));
          if (!item->value.member && item->name && *item->name &&
              (!item->asset || !*item->asset)) {
            dg_sprite_t field_parent = {.value = {.member = m->id, .type = 16,
                .x = m->reg_x, .y = m->reg_y, .width = m->width, .height = m->height,
                .blend = 100}, .visible = true, .stretch = true};
            if (item->affine)
              draw_flash_field(c, d, i, m, item, offset_x, offset_y);
            else draw_flash_overlays(c, d, i, &field_parent, m, offset_x, offset_y, item->name, false);
            continue;
          }
          dg_sprite_t child;
          if (!dg_film_layer_sprite(d, i, item, &child)) continue;
          if (item->asset && *item->asset) {
            unsigned iw, ih;
            iw = item->value.width; ih = item->value.height;
            const wc_image_t *image = wc_image(c, values, item->asset, iw, ih, child.value.ink);
            if (!image) continue;
            int cl, ct, cr, cb;
            dg_sprite_bounds(d, &child, &cl, &ct, &cr, &cb);
            cl = (cl + offset_x); cr = (cr + offset_x);
            ct = (ct + offset_y); cb = (cb + offset_y);
            if (cr > cl && cb > ct)
              draw_bitmap(c, d, &child, image, cl, ct, cr, cb, child.value.ink,
                          dg_sprite_opacity(d, &child), offset_x, offset_y);
          } else draw_sprite(c, d, DG_SPRITES, &child, offset_x, offset_y);
        }
        unsigned rows = crop.height - top < c->height ? crop.height - top : c->height;
        unsigned columns = crop.width - left < c->width ? crop.width - left : c->width;
        for (unsigned y = 0; y < rows; y++)
          memcpy(plane + (size_t)(top + y) * crop.width + left,
                 target(c) + (size_t)y * c->width, columns * sizeof(*plane));
      }
    c->film_depth--; c->target=previous;
    c->film_transform_count=previous_transforms;
    c->clip_l=prev_cl;c->clip_t=prev_ct;c->clip_r=prev_cr;c->clip_b=prev_cb;
    if (!values->failed) {
      wc_image_t image = {.width = crop.width, .height = crop.height, .pixels = plane, .follow_alpha = true,
          .source_width=width, .source_height=height, .source_x=(int)crop.left, .source_y=(int)crop.top};
      image_coverage(&image);
      if (s->value.ink == 9) {
        const dg_member_t *mask = dg_member(d, m->id + 1);
        if (mask && mask->type == 1 && mask_pair(d, m, mask)) apply_mask(c, d, m, mask, &image);
      }
      if (key.valid) cached=plane_keep(c,2,key.data,key.count,key.identity_bytes,&image);
      draw_bitmap(c, d, s, cached ? cached : &image, l, t, r, b, film_ink, opacity, ox, oy);
      if (cached) plane=NULL;
    }
    free(plane); free(driven_layers); free(key.data);
    return;
  }
  if ((d5 || d10) && dg_is_video(m)) {
    draw_video(c, d, i, s, l, t, r, b, opacity, ox, oy);
    return;
  }
  if (d10 && m && m->type == 9) {
    unsigned ink = s->value.ink;
    if (ink != 0 && ink != 8 && ink != 32 && ink != 36 && !arithmetic_ink(ink)) {
      lv_fail(values, "unsupported linked movie ink");
      return;
    }
    unsigned width, height;
    width = m->width; height = m->height;
    if (!width || !height || width > c->width || height > c->height) {
      lv_fail(values, "linked movie source rectangle exceeds compositor");
      return;
    }
    size_t stage_bytes = wc_stage_bytes(c);
    uint32_t *plane = malloc(stage_bytes);
    if (!plane) { lv_fail(values, "linked movie framebuffer allocation"); return; }
    dg_runtime_t *child = dg_linked_begin(d, i);
    if (!child) {
      free(plane);
      lv_fail(values, "linked movie runtime unavailable");
      return;
    }
    uint32_t *prev_target = c->target;
    unsigned transforms=c->film_transform_count;
    int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
    c->target = plane;
    c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
    c->film_transform_count=0;
    draw_scene(c, child, -m->linked_left, -m->linked_top, false);
    c->target = prev_target;
    c->film_transform_count=transforms;
    c->clip_l=prev_cl;c->clip_t=prev_ct;c->clip_r=prev_cr;c->clip_b=prev_cb;
    dg_linked_end(d);
    wc_image_t image = {.width = width, .height = height, .stride = c->width,
        .pixels = plane, .cover_r = width, .cover_b = height, .linked_member = m};
    draw_bitmap(c, d, s, &image, l, t, r, b, s->value.ink, opacity, ox, oy);
    free(plane);
    return;
  }
  const dg_pixel_image_t *mutable = d10 && m ? dg_member_image(d, m->id) : NULL;
  if (mutable) {
    unsigned ink = s->value.ink;
    if (ink != 0 && ink != 8 && ink != 9 && ink != 32 && ink != 36 && !arithmetic_ink(ink)) {
      lv_fail(values, "unsupported mutable image ink");
      return;
    }
    wc_image_t image = {.width = mutable->width, .height = mutable->height,
        .depth = mutable->depth,
        .pixels = mutable->pixels, .follow_alpha = mutable->use_alpha,
        .force_opaque = !mutable->use_alpha};
    if (!mutable->use_alpha && !dg_ink_whole_rect_v(d85, ink) && ink != 36) {
      image.coverage = dg_image_matte(d, mutable);
      if (!image.coverage) return;
    }
    // Independent Imaging Lingo planes are not cached decoded assets.
    // Their coverage bounds must reflect the latest pixel mutations.
    if (image.force_opaque) {
      image.cover_l = image.cover_t = 0;
      image.cover_r = image.width; image.cover_b = image.height;
    } else {
      image_coverage(&image);
    }
    uint32_t *masked_pixels = NULL;
    if (ink == 9) {
      const dg_member_t *mask = dg_member(d, m->id + 1);
      if (mask && mask->type == 1 && mask_pair(d, m, mask)) {
        masked_pixels = malloc((size_t)image.width * image.height * sizeof(*masked_pixels));
        if (!masked_pixels) { lv_fail(values, "mutable mask allocation"); return; }
        memcpy(masked_pixels, image.pixels, (size_t)image.width * image.height * sizeof(*masked_pixels));
        image.pixels = masked_pixels; image.force_opaque = false; image.coverage = NULL;
        dg_member_t source = *m;
        source.width = image.width; source.height = image.height;
        source.reg_x = mutable->reg_x; source.reg_y = mutable->reg_y;
        apply_mask(c, d, &source, mask, &image);
      }
    }
    unsigned draw_ink = (m->source_xtra == 1 || m->source_xtra == 2) && s->value.ink == 36
                            ? 0
                            : s->value.ink;
    draw_bitmap(c, d, s, &image, l, t, r, b, draw_ink, opacity, ox, oy);
    free(masked_pixels);
    return;
  }
  if (m && (m->type == 1 || m->type == 5 || m->type == 12)) {
    unsigned ink = s->value.ink;
    if (ink != 0 && ink != 8 && ink != 36 &&
        !(modern && (ink == 32 || arithmetic_ink(ink))) &&
        !(d10 && ink == 9)) {
      lv_fail(values, "unsupported native bitmap ink");
      return;
    }
    unsigned width, height;
    width = m->width; height = m->height;
    // Older profiles use the matte for blended Copy. The original Birthday
    // engine preserves the whole rectangle, including one-bit sources.
    // A background key is applied at draw time, since sprites sharing an
    // asset can choose different keys and change them without reloading.
    unsigned decode_ink = ink == 0 && dg_blended_copy_matte_v(d85, opacity) ? 8 : ink;
    bool alpha_xtra_ink36 = (m->source_xtra == 1 || m->source_xtra == 2) && ink == 36;
    if (modern && ink == 36 && m->type != 12) decode_ink = alpha_xtra_ink36 ? 8 : 0;
    else if (alpha_xtra_ink36) decode_ink = 8;
    if (d10 && ink == 9) decode_ink = 8;
    const wc_image_t *image;
    wc_image_t cropped_pose;
    if (c->width > 640 || c->height > 480) {
      // A film-loop pose cut to its coverage keeps its own size and draws at
      // its offset in the loop's rectangle, by the two registration points.
      image = wc_image(c, values, m->asset, pose ? 0 : width, pose ? 0 : height, decode_ink);
      if (!image)
        return;
      if (pose && (image->width != width || image->height != height) && width && height) {
        cropped_pose = *image;
        cropped_pose.source_width = width; cropped_pose.source_height = height;
        cropped_pose.source_x = m->reg_x - image->reg_x;
        cropped_pose.source_y = m->reg_y - image->reg_y;
        image = &cropped_pose;
      }
    } else {
      image = wc_image(c, values, m->asset, width, height, decode_ink);
      if (!image)
        return;
    }
    if (ink == 0 && image->depth == 1 && dg_blended_copy_matte_v(d85, opacity)) {
      opacity = 100;
      image = wc_image(c, values, m->asset, image->width, image->height, 0);
      if (!image) return;
    }
    wc_image_t masked = {0};
    if (d10 && ink == 9) {
      const dg_member_t *mask = dg_member(d, m->id + 1);
      if (mask && mask->type == 1 && mask_pair(d, m, mask)) {
        image = masked_image(c, d, m, mask, image, &masked);
        if (!image) return;
      }
    }
    draw_bitmap(c, d, s, image, l, t, r, b, alpha_xtra_ink36 ? 0 : ink, opacity, ox, oy);
    if (d10) {
      free(masked.pixels);
      if (m->flash_field_count)
        draw_flash_overlays(c, d, i, s, m, ox, oy, NULL, false);
    }
  } else if (modern && m && dg_button_kind(m)) {
    wc_gpu_prepare_cpu(c, l, t, r, b);
    wc_draw_native_button(c,d,m,opacity*255/100,l,t,r,b);
  } else if (m && (m->type == 3 || m->type == 7)) {
    if (dg_p_cap_text_box(&d->profile))
      wc_draw_text_box(c,d,m,s->value.ink&63u,opacity*255/100,l,t,r,b);
    const char *text = m->text;
    uint32_t color = indexed_color(d, s->value.fore);
    wc_text_style_t authored;
    int scroll;
    const wc_text_style_t *style = wc_member_text_style(d, m, &authored, &scroll);
    if(values->failed)return;
    if (modern) {
      if (m->text_style) {
        uint32_t rgb = m->text_style->color;
        color = opaque_rgb(rgb);
      } else
        color = sprite_color(d, s, false);
    }
    for (unsigned j = 0; j < d->field_count; j++)
      if (d->field_members[j] == m->id) {
        text = lv_cstr(values, values->roots[DG_FIELD_TEXT_ROOT + j]);
        if (modern && d->field_text_changed[j] && m->text_insert_style)
          color = opaque_rgb(m->text_insert_style->color);
        lv_t field_color = values->roots[DG_FIELD_COLOR_ROOT + j];
        if (lv_type(field_color) != LV_VOID) {
          unsigned value = (unsigned)lv_integer(values, field_color);
          color = lv_type(field_color) == LV_COLOR || value > 255
                      ? opaque_rgb(value)
                      : indexed_color(d, value);
        }
      }
    // The authored text in its colour runs (Optik's green link words); a
    // field the scripts rewrote draws in its one colour.
    // The per-pixel run plane holds 254 runs; later ones keep the last.
    static wc_text_run_t runs[254];
    unsigned run_count = 0;
    if (d85) {
      const dg_text_extra_t *extra = wc_member_color_runs(d, m, text);
      if (extra)
        for (; run_count < extra->run_count && run_count < 254; run_count++)
          runs[run_count] = (wc_text_run_t){extra->runs[run_count].offset,
                                            opaque_rgb(extra->runs[run_count].rgb) & 0xffffffu};
    }
    unsigned format_count = 0;
    const dg_text_format_t *formats = modern ? wc_member_text_formats(d,m,text,style,&format_count) : NULL;
    if (formats) {
      if(!wc_draw_formatted_text(c,text,formats,format_count,opacity*255/100,l,t,r,b,scroll))
        lv_fail(d->values,"formatted text rasterization service unavailable or failed");
    } else if(!wc_draw_text(c, text, style, color & 0xffffffu, opacity * 255 / 100, l, t, r, b, runs, run_count, scroll))
      lv_fail(d->values,"text rasterization failed: font, allocation or dimensions");
    if (modern)
      wc_draw_text_selection(c,d,m,text,style,scroll,opacity*255/100,l,t,r,b);
  } else if ((m && m->type == 8) || s->value.type < 16) {
    unsigned thickness = s->value.thickness & 15;
    unsigned line = thickness ? thickness - 1 : 0;
    if (m && !m->filled && !line)
      return; // Invisible Director hit rectangle.
    uint32_t foreground = modern ? sprite_color(d, s, false) : indexed_color(d, s->value.fore);
    uint32_t background = modern ? sprite_color(d, s, true) : indexed_color(d, s->value.back);
    const bool rgb555_fg = dg_p_d7(&d->profile) || d85;
    unsigned kind = m ? m->shape : 1;
    unsigned pattern = dg_member_pattern(d,m);
    bool filled = !m || m->filled;
    const wc_image_t *tile = NULL;
    const char *texture=dg_shape_texture(d,m,pattern);
    if (texture && *texture) tile = wc_image(c, values, texture, 0, 0, 0);
    if (pattern > 56 && !tile) {
      lv_fail(values, "missing shape texture pattern asset");
      return;
    }
    bool transformed = false;
    float shape_quad[8];
    int shape_width = r - l, shape_height = b - t;
    if (modern) {
      transformed = s->value.rotation || s->value.skew || s->flip_h || s->flip_v || s->custom_quad;
      if (transformed) {
        dg_sprite_t flat = *s;
        flat.value.rotation = flat.value.skew = 0;
        flat.flip_h = flat.flip_v = flat.custom_quad = false;
        int fl, ft, fr, fb;
        dg_sprite_bounds(d, &flat, &fl, &ft, &fr, &fb);
        shape_width = fr - fl; shape_height = fb - ft;
        dg_sprite_quad(d, s, shape_quad);
        for (unsigned point = 0; point < 8; point += 2) {
          shape_quad[point] += ox; shape_quad[point + 1] += oy;
        }
      }
    }
    if (c->gpu_scene_open && !c->target && !transformed && !tile &&
        kind == 1 && (filled || line) && pattern <= 1) {
      int fdx = 0, fdy = 0, gl = l, gt = t, gr = r, gb = b;
      bool film_ok = !d10 || !c->film_transform_count ||
                     wc_film_separable_rect(c, l, t, r, b, &fdx, &fdy,
                                            &gl, &gt, &gr, &gb);
      if (film_ok) {
        if (!d10 || !c->film_transform_count)
          wc_clip_rect(c, &gl, &gt, &gr, &gb);
        if (!dg_shape_ink_visible_v(d85, true, s->value.ink, opacity, foreground, background))
          return;
        if (gr <= gl || gb <= gt)
          return;
        unsigned shape_ink = s->value.ink;
        bool solid_ink = opacity >= 100 &&
                         (shape_ink == 0 || shape_ink == 1 || shape_ink == 3 ||
                          shape_ink == 4 || shape_ink == 8 || shape_ink == 9 ||
                          shape_ink == 32 || shape_ink == 36 ||
                          shape_ink == 40 || shape_ink == 41);
        if ((solid_ink && c->gpu.clear_rect) || (opacity < 100 && c->gpu.draw_bitmap)) {
          // For filled kind==1 with pattern<=1, both fill and stroke use
          // foreground_pixel==true so the shape is a single solid rectangle.
          // For unfilled kind==1 with line>0, it splits into up to 4 strips.
          int rects[4][4];
          unsigned rect_count = 0;
          int sl = l + fdx, st = t + fdy, sr = r + fdx, sb = b + fdy;
          if (filled || (int)(line * 2) >= sr - sl || (int)(line * 2) >= sb - st) {
            rects[0][0] = gl; rects[0][1] = gt; rects[0][2] = gr; rects[0][3] = gb;
            rect_count = 1;
          } else {
            int ln = (int)line;
            int cand[4][4] = {
                {sl, st, sr, st + ln},
                {sl, sb - ln, sr, sb},
                {sl, st + ln, sl + ln, sb - ln},
                {sr - ln, st + ln, sr, sb - ln},
            };
            for (unsigned ri = 0; ri < 4; ri++) {
              int rl = cand[ri][0] > gl ? cand[ri][0] : gl;
              int rt = cand[ri][1] > gt ? cand[ri][1] : gt;
              int rr = cand[ri][2] < gr ? cand[ri][2] : gr;
              int rb = cand[ri][3] < gb ? cand[ri][3] : gb;
              if (rr > rl && rb > rt) {
                rects[rect_count][0] = rl; rects[rect_count][1] = rt;
                rects[rect_count][2] = rr; rects[rect_count][3] = rb;
                rect_count++;
              }
            }
          }
          if (!rect_count)
            return;
          if (solid_ink) {
            uint32_t solid = 0xff000000u |
                dg_shape_ink_channel_v(d85, rgb555_fg, true, 0, shape_ink, 100,
                                       foreground & 255, background & 255) |
                (dg_shape_ink_channel_v(d85, rgb555_fg, true, 0, shape_ink, 100,
                                        foreground >> 8 & 255, background >> 8 & 255) << 8) |
                (dg_shape_ink_channel_v(d85, rgb555_fg, true, 0, shape_ink, 100,
                                        foreground >> 16 & 255, background >> 16 & 255) << 16);
            for (unsigned ri = 0; ri < rect_count; ri++)
              fill(c, rects[ri][0], rects[ri][1], rects[ri][2], rects[ri][3], solid);
            return;
          }
          unsigned src_r = foreground & 255u;
          unsigned src_g = (foreground >> 8) & 255u;
          unsigned src_b = (foreground >> 16) & 255u;
          if (shape_ink == 40 || shape_ink == 41) {
            src_r = src_g = src_b = 0u;
          } else if (d85) {
            src_r = dg_ink_colorize_channel(src_r, foreground & 255u, background & 255u);
            src_g = dg_ink_colorize_channel(src_g, (foreground >> 8) & 255u, (background >> 8) & 255u);
            src_b = dg_ink_colorize_channel(src_b, (foreground >> 16) & 255u, (background >> 16) & 255u);
          }
          uint32_t solid = 0xff000000u | src_r | (src_g << 8) | (src_b << 16);
          wc_gpu_flush_cpu(c);
          bool all_ok = true;
          for (unsigned ri = 0; ri < rect_count; ri++) {
            wc_gpu_bitmap_t cmd = {
                .tex_id = 0,
                .pixels = &solid,
                .width = 1,
                .height = 1,
                .stride = 1,
                .source_width = 1,
                .source_height = 1,
                .dst_l = rects[ri][0],
                .dst_t = rects[ri][1],
                .dst_r = rects[ri][2],
                .dst_b = rects[ri][3],
                .clip_l = rects[ri][0],
                .clip_t = rects[ri][1],
                .clip_r = rects[ri][2],
                .clip_b = rects[ri][3],
                .ink = 0,
                .opacity = opacity,
                .fore_rgb = 0u,
                .back_rgb = 0xffffffu,
                .d85 = d85,
                .force_opaque = true,
            };
            if (!c->gpu.draw_bitmap(c->gpu.ctx, &cmd)) {
              all_ok = false;
              break;
            }
          }
          if (all_ok)
            return;
        }
      }
    }
    if (!transformed && !tile && pattern <= 1 && (!d10 || !c->film_transform_count)) {
      if (!dg_shape_ink_visible_v(d85, true, s->value.ink, opacity, foreground, background)) return;
      wc_gpu_prepare_cpu(c, l, t, r, b);
      uint32_t channels[3][256];
      for (unsigned component = 0; component < 3; component++)
        for (unsigned value = 0; value < 256; value++)
          channels[component][value] = dg_shape_ink_channel_v(d85, rgb555_fg, true, value, s->value.ink,
              opacity, foreground >> (component * 8) & 255,
              background >> (component * 8) & 255) << (component * 8);
      int sy0 = t < c->clip_t ? c->clip_t : t;
      int sy1 = b > c->clip_b ? c->clip_b : b;
      for (int y = sy0; y < sy1; y++) {
        int spans[4];
        unsigned count = dg_shape_spans(kind, r-l, b-t, y-t, line, filled,
                                        m && m->line_direction == 6, spans);
        for (unsigned span = 0; span < count; span++) {
          int left = l + spans[span*2], right = l + spans[span*2+1];
          if (left < c->clip_l) left = c->clip_l;
          if (right > c->clip_r) right = c->clip_r;
          for (int x = left; x < right; x++) {
            uint32_t *pixel = &target(c)[(size_t)y * c->width + (size_t)x], old = *pixel;
            *pixel = (old >> 24) == 255 ? 0xff000000u | channels[0][old & 255] |
                channels[1][old >> 8 & 255] | channels[2][old >> 16 & 255] :
                dg_rgba_shape_v(d85, rgb555_fg, old, 0, false, true, s->value.ink, opacity, foreground, background);
          }
        }
      }
      return;
    }
    int shape_l=l,shape_t=t,shape_r=r,shape_b=b;
    if (d10) film_destination_bounds(c,&shape_l,&shape_t,&shape_r,&shape_b);
    else wc_clip_rect(c,&shape_l,&shape_t,&shape_r,&shape_b);
    wc_gpu_prepare_cpu(c, shape_l, shape_t, shape_r, shape_b);
    for (int y = shape_t; y < shape_b; y++) {
      int spans[4] = {shape_l-l, shape_r-l};
      bool mapped_shape = transformed || (d10 && c->film_transform_count);
      unsigned n = mapped_shape ? 1 : dg_shape_spans(kind, r - l, b - t, y - t, line, filled,
                                  m && m->line_direction == 6, spans);
      for (unsigned k = 0; k < n; k++) {
        int left = l + spans[k * 2], right = l + spans[k * 2 + 1];
        if (left < c->clip_l) left = c->clip_l;
        if (right > c->clip_r) right = c->clip_r;
        for (int x = left; x < right; x++) {
          int shape_x = x - l, shape_y = y - t;
          float sample_x=x+0.5f,sample_y=y+0.5f;
          if (d10 && c->film_transform_count) {
            if (!dg_film_transform_point(c->film_transform,c->film_transform_count,
                sample_x,sample_y,&sample_x,&sample_y)) continue;
            if (!transformed) {
              if (sample_x<l || sample_y<t || sample_x>=r || sample_y>=b) continue;
              shape_x=(int)(sample_x-l);shape_y=(int)(sample_y-t);
              if (!dg_shape_contains(kind,shape_width,shape_height,shape_x,shape_y,
                  line,filled,m && m->line_direction==6)) continue;
            }
          }
          if (transformed) {
            float u, v;
            if (!dg_quad_uv(shape_quad, sample_x, sample_y, &u, &v)) continue;
            if (modern && s->custom_quad) {
              if (s->flip_h) u = 1 - u;
              if (s->flip_v) v = 1 - v;
            }
            int sx = (int)(u * shape_width), sy = (int)(v * shape_height);
            if (sx >= shape_width) sx = shape_width - 1;
            if (sy >= shape_height) sy = shape_height - 1;
            shape_x = sx; shape_y = sy;
            if (!dg_shape_contains(kind, shape_width, shape_height, sx, sy, line, filled,
                                   m && m->line_direction == 6)) continue;
          }
          int stage_x = (int)floorf(sample_x) - ox,
              stage_y = (int)floorf(sample_y) - oy;
          bool stroke = filled && line && dg_shape_contains(kind, shape_width, shape_height,
              shape_x, shape_y, line, false, m && m->line_direction == 6);
          bool bit = stroke || dg_shape_pattern(pattern, stage_x, stage_y);
          bool use_tile = tile && !stroke;
          uint32_t sample = 0;
          if (use_tile) {
            unsigned tx = (unsigned)((stage_x % (int)tile->width + (int)tile->width) % (int)tile->width);
            unsigned ty = (unsigned)((stage_y % (int)tile->height + (int)tile->height) % (int)tile->height);
            sample = tile->pixels[(size_t)ty * tile->width + tx];
            if(tile->palette_brush) {
              const uint32_t *palette=dg_stage_palette(d);
              if(!palette){lv_fail(values,"shape texture has no active palette");return;}
              sample=opaque_rgb(palette[sample&255]);
            }
            if (!(sample >> 24) || (s->value.ink == 36 &&
                (sample & 0xffffffu) == (background & 0xffffffu))) continue;
          } else if (!dg_shape_ink_visible_v(d85, bit, s->value.ink, opacity, foreground, background)) continue;
          uint32_t *destination = &target(c)[(size_t)y * c->width + (size_t)x];
          *destination=dg_rgba_shape_v(d85, rgb555_fg, *destination,sample,use_tile,bit,s->value.ink,
                                       opacity,foreground,background);
        }
      }
    }
  } else if (m) {
    static char message[64];
    snprintf(message, sizeof(message), "unsupported visible cast type %u", m->type);
    lv_fail(values, message);
  }
}

// Draws a scene; `ox, oy` shift it (D5's source dialog draws its movie at
// the dialog window's place over the suspended stage).
static void draw_scene(wc_t *c, dg_runtime_t *d, int ox, int oy, bool retained) {
  const bool d10 = dg_p_d10(&d->profile);
  const bool modern = dg_p_modern(&d->profile);
  const dg_pixel_image_t *stage = d10 ? dg_stage_image(d) : NULL;
  if (stage) {
    int dx = ox, dy = oy;
    for (unsigned y = 0; y < c->height; y++)
      for (unsigned x = 0; x < c->width; x++) {
        int sx = (int)x - dx, sy = (int)y - dy;
        target(c)[(size_t)y * c->width + x] = sx >= 0 && sx < (int)c->width && sy >= 0 && sy < (int)c->height
            ? stage->pixels[(size_t)((unsigned)sy * stage->height / c->height) * stage->width +
                            (unsigned)sx * stage->width / c->width] | 0xff000000u
            : opaque_rgb(d->stage_color);
      }
    return;
  }
  lv_runtime_t *values = d->values;
  const uint16_t *order;
  unsigned work_channel=c->work_channel;
  unsigned count = dg_draw_order(d, &order);
  unsigned first = 0;
  unsigned prefix_end = 0;
  bool full_clip = c->clip_l == 0 && c->clip_t == 0 &&
                   c->clip_r == (int)c->width && c->clip_b == (int)c->height;
  wc_film_key_t prefix = {0};
  bool use_prefix = d10 && retained && !ox && !oy && !c->target && !c->gpu_scene_open &&
                    (full_clip || c->prefix_builds);
  if (use_prefix)
    prefix = prefix_key(c, d, order, count, &prefix_end);
  const wc_image_t *cached = prefix.valid ? plane_find(c, 3, prefix.data, prefix.count) : NULL;
  if (cached) {
    if (full_clip) {
      memcpy(target(c), cached->pixels, wc_stage_bytes(c));
    } else if (c->clip_r > c->clip_l) {
      size_t row_bytes = (size_t)(c->clip_r - c->clip_l) * sizeof(uint32_t);
      for (int y = c->clip_t; y < c->clip_b; y++)
        memcpy(&target(c)[(size_t)y * c->width + (size_t)c->clip_l],
               &cached->pixels[(size_t)y * c->width + (size_t)c->clip_l],
               row_bytes);
    }
    c->prefix_hits++;
    first = prefix_end;
  } else {
    fill(c, c->clip_l, c->clip_t, c->clip_r, c->clip_b,
         modern ? opaque_rgb(d->stage_color) : 0xffffffffu);
  }
  for (unsigned direct=0;direct<2;direct++)
  for (unsigned draw = direct ? 0 : first; draw < count && !values->failed; draw++) {
    unsigned i = order[draw];
    if (d10) {
      const dg_member_t *member=dg_member(d,d->sprites[i].value.member);
      if ((member && member->flash_direct_to_stage)!=!!direct) continue;
    } else if (direct) {
      continue;
    }
    for (unsigned pass = 0; pass <= d->trail_count; pass++) {
      if (pass < d->trail_count && d->trails[pass].channel != i)
        continue;
      const dg_sprite_t *s = pass < d->trail_count ? &d->trails[pass].sprite
                                                   : &d->sprites[i];
      c->work_channel=i;
      draw_sprite(c, d, i, s, ox, oy);
    }
    if (d10 && full_clip && !direct && !cached && prefix.valid && draw + 1 == prefix_end && !values->failed)
      prefix_capture(c, &prefix, target(c));
  }
  free(prefix.data);
  c->work_channel=work_channel;
}

void wc_capture_stage(wc_t *c, uint32_t member) {
  wc_image_t *snapshot = &c->stage_snapshot;
  size_t stage_bytes = wc_stage_bytes(c);
  if (!snapshot->pixels || snapshot->width != c->width || snapshot->height != c->height) {
    free(snapshot->pixels);
    snapshot->pixels = malloc(stage_bytes);
    if (!snapshot->pixels)
      return;
    snapshot->bytes = stage_bytes;
    snapshot->width = c->width;
    snapshot->height = c->height;
    // Opaque throughout (below): its cover is the whole stage.
    snapshot->cover_l = snapshot->cover_t = 0;
    snapshot->cover_r = c->width;
    snapshot->cover_b = c->height;
  }
  // Before anything was composited the stage is white.
  if (c->drawn) {
    wc_gpu_materialize_scene(c);
    memcpy(snapshot->pixels, c->scene, stage_bytes);
  } else
    memset(snapshot->pixels, 255, stage_bytes);
  for (size_t i = 0; i < (size_t)c->width * c->height; i++)
    snapshot->pixels[i] |= 0xff000000u;
  c->snapshot_member = member;
}

#include "compositor_transitions.h"

static void restore_cursor_rect(wc_t *c) {
  if (!c->cursor_rect_valid)
    return;
  int l = c->cursor_rect[0], t = c->cursor_rect[1];
  int r = c->cursor_rect[2], b = c->cursor_rect[3];
  if (r > l && b > t) {
    dirty_add(c, l, t, r, b);
    size_t row_bytes = (size_t)(r - l) * sizeof(uint32_t);
    for (int y = t; y < b; y++)
      memcpy(&c->pixels[(size_t)y * c->width + (size_t)l],
             &c->scene[(size_t)y * c->width + (size_t)l], row_bytes);
  }
  c->cursor_rect_valid = false;
}

bool wc_render(wc_t *c, dg_runtime_t *d, int pointer_x, int pointer_y,
               bool pointer_shown, unsigned externals) {
  const bool modern = dg_p_modern(&d->profile);
  const bool d5 = dg_p_d5(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  size_t stage_bytes = wc_stage_bytes(c);
  dg_cursor_t cursor = dg_cursor_current(d);
  dg_update_stage(d);
  bool transition_new=d->transition_active &&
      (c->transition_serial!=d->transition_serial || c->owner!=d);
  bool transition_changed=transition_new ||
      (c->transition_previous && (!d->transition_active || c->transition_tick!=d->ticks));
  if(transition_new) {
    free(c->transition_previous); free(c->transition_next);
    c->transition_previous=malloc(stage_bytes);
    c->transition_next=malloc(stage_bytes);
    if(!c->transition_previous || !c->transition_next) {
      free(c->transition_previous); free(c->transition_next);
      c->transition_previous=c->transition_next=NULL;
      lv_fail(d->values,"transition snapshot allocation failed");
    } else if(c->drawn && c->owner==d) {
      wc_gpu_materialize_scene(c);
      memcpy(c->transition_previous,c->scene,stage_bytes);
    } else memset(c->transition_previous,255,stage_bytes);
    c->transition_serial=d->transition_serial;
  }
  uint32_t background = modern ? d->stage_color : 0;
  if (d5) {
    externals = externals * 31 + (d->ticks < d->alert_until);
    externals = externals * 31 + d->native_dialog;
  }
  // Director does not present a newly entered frame until prepareFrame drains
  // and any queued score/puppet transition starts; holding the last stage image
  // across a mid-prepareFrame budget yield prevents flashing the raw target
  // frame and corrupting transition_previous (e.g. HOF exit black abdecker).
  bool hold_prepare = modern && d->phase == 0 && c->drawn && c->owner == d &&
      !d->transition_active && !d->values->failed &&
      (d->transition_pending || d->event_cursor > 0 || d->values->depth > 0);
  bool same_scene = hold_prepare || (!c->cache_disabled && c->drawn && c->owner == d &&
      c->movie == d->movie && c->revision == d->visual_revision &&
      c->background == background && c->externals == externals);
  if (!transition_changed && same_scene && dg_cursor_equal(c->cursor, cursor) && c->pointer_shown == pointer_shown &&
      (!pointer_shown || (c->pointer_x == pointer_x && c->pointer_y == pointer_y)) &&
      !d->values->failed)
    return false;
  c->serial++;
  c->renders++;
  c->frame_pixels=c->frame_inverse_pixels=0;
  unsigned work_loads=c->loads,work_evictions=c->evictions;
  unsigned work_pressure=c->pressure_evictions,work_scenes=c->scene_renders;
  bool same_movie=c->owner==d && c->movie==d->movie;
  c->work.frames++;
  dirty_reset(c);
  if (same_scene || (c->transition_next && !transition_new && d->transition_active)) {
    if (!d->transition_active && !c->gpu_has_scene) {
      if (c->drawn && c->pixels_synced) {
        restore_cursor_rect(c);
      } else {
        memcpy(target(c), c->scene, stage_bytes);
        c->pixels_synced = true;
        c->cursor_rect_valid = false;
        dirty_full(c);
      }
    }
  } else {
    c->scene_renders++;
    c->work.scene_frames++;
    c->clip_l = 0;
    c->clip_t = 0;
    c->clip_r = (int)c->width;
    c->clip_b = (int)c->height;
    bool damage_eligible = !c->cache_disabled && !d->trail_count &&
        (!d10 || !dg_stage_image(d)) &&
        !(d5 && d->native_dialog && d->suspended_stage) &&
        !(d10 && d->window_visible && d->window_runtime) &&
        !(d5 && d->ticks < d->alert_until) &&
        !d->transition_active;
    if (damage_eligible) {
      const uint16_t *order;
      unsigned count = dg_draw_order(d, &order);
      unsigned cur_count = 0;
      bool snap_ok = damage_snapshot(c, d, order, count, &c->damage_scratch,
                                     &cur_count, &c->damage_scratch_cap);
      const uint32_t *pal = dg_stage_palette(d);
      bool pal_same = (pal != NULL) == c->damage_has_palette &&
          (!pal || !memcmp(pal, c->damage_palette, sizeof(c->damage_palette)));
      wc_rect_t rects[WC_DAMAGE_RECTS];
      unsigned rect_count = 0;
      bool has_damage = snap_ok && !c->damage_disabled && c->damage_valid && c->drawn &&
          c->owner == d && c->movie == d->movie && c->background == background &&
          c->externals == externals && pal_same &&
          damage_diff(c, c->damage_items, c->damage_item_count,
                      c->damage_scratch, cur_count, rects, &rect_count);
      if (c->gpu.begin_scene && c->gpu.begin_scene(c->gpu.ctx, c->width, c->height)) {
        c->gpu_scene_open = true;
        c->gpu_cpu_dirty = false;
        if (has_damage && c->gpu_has_scene) {
          uint64_t area = 0;
          for (unsigned r = 0; r < rect_count && !d->values->failed; r++) {
            c->clip_l = rects[r].l;
            c->clip_t = rects[r].t;
            c->clip_r = rects[r].r;
            c->clip_b = rects[r].b;
            draw_scene(c, d, 0, 0, true);
            wc_gpu_flush_cpu(c);
            area += damage_rect_area(rects[r]);
          }
          c->clip_l = 0;
          c->clip_t = 0;
          c->clip_r = (int)c->width;
          c->clip_b = (int)c->height;
          c->work.damage_frames++;
          c->work.damage_pixels += area;
        } else {
          draw_scene(c, d, 0, 0, true);
          wc_gpu_flush_cpu(c);
        }
        if (c->gpu.end_scene)
          c->gpu.end_scene(c->gpu.ctx);
        c->gpu_scene_open = false;
        c->gpu_has_scene = true;
        c->cpu_scene_valid = false;
        c->pixels_synced = false;
        c->cursor_rect_valid = false;
      } else {
        if (c->gpu_has_scene) {
          wc_gpu_materialize_scene(c);
          c->gpu_has_scene = false;
        }
        if (has_damage) {
          if (c->pixels_synced) {
            restore_cursor_rect(c);
          } else {
            memcpy(target(c), c->scene, stage_bytes);
            c->pixels_synced = true;
            c->cursor_rect_valid = false;
            dirty_full(c);
          }
          uint64_t area = 0;
          for (unsigned r = 0; r < rect_count && !d->values->failed; r++) {
            c->clip_l = rects[r].l;
            c->clip_t = rects[r].t;
            c->clip_r = rects[r].r;
            c->clip_b = rects[r].b;
            draw_scene(c, d, 0, 0, true);
            dirty_add(c, rects[r].l, rects[r].t, rects[r].r, rects[r].b);
            area += damage_rect_area(rects[r]);
            size_t row_bytes = (size_t)(rects[r].r - rects[r].l) * sizeof(uint32_t);
            for (int y = rects[r].t; y < rects[r].b; y++)
              memcpy(&c->scene[(size_t)y * c->width + (size_t)rects[r].l],
                     &target(c)[(size_t)y * c->width + (size_t)rects[r].l],
                     row_bytes);
          }
          c->clip_l = 0;
          c->clip_t = 0;
          c->clip_r = (int)c->width;
          c->clip_b = (int)c->height;
          c->work.damage_frames++;
          c->work.damage_pixels += area;
        } else {
          draw_scene(c, d, 0, 0, true);
          memcpy(c->scene, target(c), stage_bytes);
          c->pixels_synced = true;
          c->cursor_rect_valid = false;
          dirty_full(c);
        }
        c->cpu_scene_valid = true;
      }
      if (snap_ok && !d->values->failed) {
        wc_scene_item_t *swap_items = c->damage_items;
        unsigned swap_cap = c->damage_item_cap;
        c->damage_items = c->damage_scratch;
        c->damage_item_cap = c->damage_scratch_cap;
        c->damage_item_count = cur_count;
        c->damage_scratch = swap_items;
        c->damage_scratch_cap = swap_cap;
        c->damage_has_palette = pal != NULL;
        if (pal) memcpy(c->damage_palette, pal, sizeof(c->damage_palette));
        c->damage_valid = true;
      } else {
        c->damage_valid = false;
      }
    } else {
      c->damage_valid = false;
      c->gpu_has_scene = false;
      if (d5 && d->native_dialog && d->suspended_stage) {
        // The source dialog window (416x240) over the suspended stage.
        static uint32_t stage[WC_MAX_WIDTH * WC_MAX_HEIGHT];
        draw_scene(c, d->suspended_stage, 0, 0, false);
        memcpy(stage, target(c), stage_bytes);
        draw_scene(c, d, 112, 100, false);
        for (unsigned y = 0; y < c->height; y++)
          for (unsigned x = 0; x < c->width; x++)
            if (x < 112 || x >= 528 || y < 100 || y >= 340)
              target(c)[(size_t)y * c->width + x] = stage[(size_t)y * c->width + x];
      } else {
        draw_scene(c, d, 0, 0, true);
      }
      if (d10 && d->window_visible && d->window_runtime) {
        uint32_t *plane = malloc(stage_bytes);
        if (!plane) lv_fail(d->values, "window framebuffer allocation failed");
        else {
          uint32_t *previous = c->target;
          dg_runtime_t *child = dg_window_begin(d);
          if (child) {
            c->target = plane;
            draw_scene(c, child, 0, 0, false);
            c->target = previous;
            dg_window_end(d);
            int left = d->window_rect[0], top = d->window_rect[1];
            int width = d->window_rect[2] - left, height = d->window_rect[3] - top;
            if (width > (int)c->width) width = (int)c->width;
            if (height > (int)c->height) height = (int)c->height;
            for (int y = 0; y < height; y++)
              for (int x = 0; x < width; x++)
                if (left + x >= 0 && left + x < (int)c->width && top + y >= 0 && top + y < (int)c->height)
                  target(c)[(size_t)(top + y) * c->width + (size_t)(left + x)] = plane[(size_t)y * c->width + (size_t)x];
          }
          free(plane);
        }
      }
      if (d5 && d->ticks < d->alert_until && !d->values->failed) {
        // A recovered script alert, in the builtin monospace font.
        fill(c, 48, 180, 592, 290, 0xffffffffu);
        if(!wc_draw_text(c, d->alert_text, NULL, 0, 255, 64, 201, 574, 281, NULL, 0, 0))
          lv_fail(d->values,"alert text rasterization failed");
      }
      memcpy(c->scene, target(c), stage_bytes);
      c->pixels_synced = true;
      c->cursor_rect_valid = false;
      c->cpu_scene_valid = true;
      dirty_full(c);
    }
  }
  if(transition_new && c->transition_previous) {
    wc_gpu_materialize_scene(c);
    memcpy(c->transition_next,c->scene,stage_bytes);
    c->transition_l=0; c->transition_t=0;
    c->transition_r=(int)c->width;c->transition_b=(int)c->height;
    if(d->transition_area) {
      c->transition_l=(int)c->width;c->transition_t=(int)c->height;
      c->transition_r=c->transition_b=0;
      for(int y=0;y<(int)c->height;y++)for(int x=0;x<(int)c->width;x++) {
        unsigned at=(unsigned)y*c->width+(unsigned)x;
        if(c->transition_previous[at]==c->transition_next[at])continue;
        if(x<c->transition_l)c->transition_l=x;
        if(y<c->transition_t)c->transition_t=y;
        if(x>=c->transition_r)c->transition_r=x+1;
        if(y>=c->transition_b)c->transition_b=y+1;
      }
      if(c->transition_r<c->transition_l)c->transition_l=c->transition_r=0;
      if(c->transition_b<c->transition_t)c->transition_t=c->transition_b=0;
      c->transition_l&=~1;c->transition_r=(c->transition_r+1)&~1;
    }
    if(transition_random(d->transition_type) && c->transition_r>c->transition_l && c->transition_b>c->transition_t)
      transition_grid(c,d);
  }
  if(c->transition_previous) {
    if(d->transition_active) {
      transition_compose(c,d);
      c->gpu_has_scene = false;
      c->pixels_synced = false;
      c->cursor_rect_valid = false;
      dirty_full(c);
    } else {
      // The score may already have moved on after the final reveal tick.
      free(c->transition_previous);free(c->transition_next);
      c->transition_previous=c->transition_next=NULL;
    }
  }
  c->transition_tick=d->ticks;
  if (c->gpu_has_scene) {
    if (pointer_shown && !d->values->failed)
      wc_gpu_cursor_build(c, d, cursor, pointer_x, pointer_y, &c->gpu_cursor);
    else
      c->gpu_cursor.active = false;
  } else {
    c->gpu_cursor.active = false;
    if (pointer_shown && !d->values->failed) {
      draw_cursor(c, d, cursor, pointer_x, pointer_y);
      if (c->cursor_rect_valid)
        dirty_add(c, c->cursor_rect[0], c->cursor_rect[1],
                  c->cursor_rect[2], c->cursor_rect[3]);
    }
  }
  if (!hold_prepare) {
    c->drawn = true;
    c->owner = d;
    c->movie = d->movie;
    c->revision = d->visual_revision;
    c->background = background;
    c->externals = externals;
  }
  c->cursor = cursor;
  c->pointer_x = pointer_x;
  c->pointer_y = pointer_y;
  c->pointer_shown = pointer_shown;
  if(c->frame_pixels>c->work.peak_frame_pixels)c->work.peak_frame_pixels=c->frame_pixels;
  if(c->frame_inverse_pixels>c->work.peak_frame_inverse_pixels)
    c->work.peak_frame_inverse_pixels=c->frame_inverse_pixels;
  if(c->loads-work_loads>c->work.peak_frame_loads)c->work.peak_frame_loads=c->loads-work_loads;
  if(c->evictions-work_evictions>c->work.peak_frame_evictions)
    c->work.peak_frame_evictions=c->evictions-work_evictions;
  unsigned pressure=c->pressure_evictions-work_pressure;
  if(pressure>c->work.peak_frame_pressure_evictions)c->work.peak_frame_pressure_evictions=pressure;
  if(c->scene_renders!=work_scenes) {
    c->cache_pressure_run=pressure>32?(same_movie?c->cache_pressure_run+1:1):0;
    if(c->cache_pressure_run>c->work.peak_cache_pressure_run)
      c->work.peak_cache_pressure_run=c->cache_pressure_run;
  }
  if(c->image_bytes>c->work.peak_image_bytes)c->work.peak_image_bytes=c->image_bytes;
  return true;
}

