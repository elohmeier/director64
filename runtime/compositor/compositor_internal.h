#ifndef DIRECTOR64_COMPOSITOR_INTERNAL_H
#define DIRECTOR64_COMPOSITOR_INTERNAL_H

#include "compositor.h"
#include "film_render.h"
#include "ink.h"

// Derived planes share the decoded-image budget. Keys contain the complete
// relevant state, not a hash: collisions cannot reuse the wrong picture.
typedef struct wc_cached_plane {
  struct wc_cached_plane *next;
  struct wc_cached_plane *hash_next;
  wc_image_t image;
  uint64_t key_hash;
  size_t key_bytes;
  unsigned kind;
  unsigned char key[];
} wc_cached_plane_t;

static inline uint32_t *target(wc_t *c) {
  return c->target ? c->target : c->pixels;
}

static inline void wc_clip_rect(const wc_t *c, int *l, int *t, int *r, int *b) {
  int cl = c->clip_l, ct = c->clip_t, cr = c->clip_r, cb = c->clip_b;
  if (*l < cl) *l = cl;
  if (*t < ct) *t = ct;
  if (*r > cr) *r = cr;
  if (*b > cb) *b = cb;
}

static inline uint32_t rgba(unsigned r, unsigned g, unsigned b, unsigned a) {
  return (uint32_t)r | (uint32_t)g << 8 | (uint32_t)b << 16 | (uint32_t)a << 24;
}

static inline unsigned five(unsigned v) { return (v << 3) | (v >> 2); }

static inline uint32_t from5551(uint16_t v) {
  return rgba(five((v >> 11) & 31), five((v >> 6) & 31), five((v >> 1) & 31),
              (v & 1) ? 255 : 0);
}

static inline uint32_t from8888(uint32_t v) {
  return rgba(v >> 24, (v >> 16) & 255, (v >> 8) & 255, v & 255);
}

static inline uint32_t opaque_rgb(uint32_t rgb) {
  return rgba(rgb >> 16, (rgb >> 8) & 255, rgb & 255, 255);
}

static inline void blend(uint32_t *d, uint32_t s, unsigned alpha) {
  *d = dg_rgba_blend(*d, s, alpha);
}

static inline void film_destination_bounds(const wc_t *c, int *l, int *t,
                                           int *r, int *b) {
  if (c->film_transform_count)
    dg_film_transform_bounds(c->film_transform, l, t, r, b);
  wc_clip_rect(c, l, t, r, b);
}

// For a separable (raster-aligned translation) film stack, maps child rect
// [l,t,r,b) to stage coordinates via net integer offset (*dx,*dy) and clips
// it against every ancestor film rect and c->clip_{l,t,r,b}.
static inline bool wc_film_separable_rect(const wc_t *c, int l, int t, int r, int b,
                                          int *dx_out, int *dy_out,
                                          int *cl_out, int *ct_out,
                                          int *cr_out, int *cb_out) {
  if (!c->film_transform_count) {
    *dx_out = *dy_out = 0;
    *cl_out = l; *ct_out = t; *cr_out = r; *cb_out = b;
    wc_clip_rect(c, cl_out, ct_out, cr_out, cb_out);
    return true;
  }
  if (!dg_film_transform_separable(c->film_transform, c->film_transform_count))
    return false;
  int64_t dx = 0, dy = 0;
  int64_t fl = l, ft = t, fr = r, fb = b;
  for (unsigned i = c->film_transform_count; i-- > 0;) {
    const dg_film_transform_t *f = &c->film_transform[i];
    int64_t sx = (int64_t)f->quad[0] - (int64_t)f->left;
    int64_t sy = (int64_t)f->quad[1] - (int64_t)f->top;
    dx += sx; dy += sy;
    fl += sx; fr += sx; ft += sy; fb += sy;
    if (fl < (int64_t)f->quad[0]) fl = (int64_t)f->quad[0];
    if (ft < (int64_t)f->quad[1]) ft = (int64_t)f->quad[1];
    if (fr > (int64_t)f->quad[4]) fr = (int64_t)f->quad[4];
    if (fb > (int64_t)f->quad[5]) fb = (int64_t)f->quad[5];
  }
  if (fl < c->clip_l) fl = c->clip_l;
  if (ft < c->clip_t) ft = c->clip_t;
  if (fr > c->clip_r) fr = c->clip_r;
  if (fb > c->clip_b) fb = c->clip_b;
  *dx_out = (int)dx;
  *dy_out = (int)dy;
  *cl_out = (int)fl;
  *ct_out = (int)ft;
  *cr_out = (int)fr;
  *cb_out = (int)fb;
  return true;
}

// Image decoding, LRU cache, derived plane cache, and Mask9 composition
// (compositor_images.c).
uint32_t wc_alloc_gpu_id(wc_t *c);
void wc_gpu_flush_cpu(wc_t *c);
void wc_gpu_prepare_cpu(wc_t *c, int l, int t, int r, int b);
void wc_evict_image(wc_t *c, wc_image_t *image);
void wc_plane_evict(wc_t *c, wc_cached_plane_t *plane);
const wc_image_t *wc_plane_find(wc_t *c, unsigned kind, const void *key,
                                size_t bytes);
const wc_image_t *wc_plane_keep(wc_t *c, unsigned kind, const void *key,
                                size_t bytes, size_t replace_prefix,
                                const wc_image_t *image);
uint8_t *wc_read_image_bytes(wc_t *c, const char *asset, uint32_t *length);
void wc_image_coverage(wc_image_t *image);
const wc_image_t *wc_image(wc_t *c, lv_runtime_t *values, const char *asset,
                           unsigned width, unsigned height, unsigned ink);
bool wc_mask_pair(const dg_runtime_t *d, const dg_member_t *member,
                  const dg_member_t *mask);
void wc_apply_mask(wc_t *c, dg_runtime_t *d, const dg_member_t *member,
                   const dg_member_t *mask, wc_image_t *image);
const wc_image_t *wc_masked_image(wc_t *c, dg_runtime_t *d,
                                  const dg_member_t *member,
                                  const dg_member_t *mask,
                                  const wc_image_t *source,
                                  wc_image_t *temporary);
bool wc_film_leaf_safe(void *context, dg_runtime_t *d,
                       const dg_sprite_t *sprite, const dg_member_t *member,
                       const dg_film_layer_t *layer);

// Software cursor decoding and compositing (compositor_cursor.c).
void wc_draw_cursor(wc_t *c, dg_runtime_t *d, dg_cursor_t cursor,
                    int pointer_x, int pointer_y);
void wc_gpu_cursor_build(wc_t *c, dg_runtime_t *d, dg_cursor_t cursor,
                         int pointer_x, int pointer_y, wc_gpu_cursor_t *out);

// Text, rich-text, text-box chrome, selection, and native button rendering
// (compositor_text.c).
bool wc_draw_text(wc_t *c, const char *text, const wc_text_style_t *style,
                  uint32_t color, unsigned alpha, int l, int t, int r, int b,
                  const wc_text_run_t *runs, unsigned run_count, int scroll);
const wc_text_style_t *wc_member_text_style(dg_runtime_t *d,
                                            const dg_member_t *m,
                                            wc_text_style_t *authored,
                                            int *scroll);
const dg_text_format_t *wc_member_text_formats(dg_runtime_t *d,
                                               const dg_member_t *m,
                                               const char *text,
                                               const wc_text_style_t *base,
                                               unsigned *count);
void wc_draw_text_box(wc_t *c, dg_runtime_t *d, const dg_member_t *m,
                      unsigned ink, unsigned alpha, int l, int t, int r, int b);
bool wc_draw_formatted_text(wc_t *c, const char *text,
                            const dg_text_format_t *formats, unsigned count,
                            unsigned alpha, int l, int t, int r, int b,
                            int scroll);
void wc_draw_text_selection(wc_t *c, dg_runtime_t *d, const dg_member_t *m,
                            const char *text, const wc_text_style_t *style,
                            int scroll, unsigned alpha, int l, int t, int r,
                            int b);
void wc_draw_native_button(wc_t *c, dg_runtime_t *d, const dg_member_t *m,
                           unsigned alpha, int l, int t, int r, int b);
const dg_text_extra_t *wc_member_color_runs(dg_runtime_t *d,
                                            const dg_member_t *m,
                                            const char *text);

#endif
