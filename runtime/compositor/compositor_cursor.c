// Software cursor plane decoding, resource cursors, and stage cursor compositing.
#include "compositor_internal.h"
#include "bitmap_tiles.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static bool native_cursor_plane(wc_t *c, lv_runtime_t *v, const dg_member_t *m,
                                uint16_t out[256]);

static bool cursor_is_color(const dg_member_t *m) {
  return m && m->source_xtra == 5;
}
static bool cursor_plane(wc_t *c, lv_runtime_t *values, const dg_member_t *m,
                         uint16_t out[256]) {
  // A cursor reads the stored RGBA5551 words themselves: its colours are
  // checked for the monochrome form, which the decoded RGBA plane cannot
  // tell from a near-white.
  memset(out, 0, 256 * sizeof(*out));
  uint32_t length = 0;
  uint8_t *data = m ? wc_read_image_bytes(c, m->asset, &length) : NULL;
  bool ok = data && m->width && m->height && !bitmap_needs_tiles(m->width, m->height);
  bool plain = ok && length >= 32 && !memcmp(data, "FDI1", 4) &&
               32u + (uint64_t)m->width * m->height * 2 == length;
  bool wide = ok && length >= 32 && !memcmp(data, "FDI2", 4) &&
              32u + (uint64_t)m->width * m->height * 4 == length;
  ok = ok && (plain || wide);
  for (unsigned y = 0; ok && y < 16 && y < m->height; y++)
    for (unsigned x = 0; ok && x < 16 && x < m->width; x++) {
      size_t i = (size_t)y * m->width + x;
      if (wide) {
        uint32_t rgb = dg_fdi_be32(data + 32 + i * 4) >> 8;
        ok = !rgb || rgb == 0xffffff;
        out[y * 16 + x] = rgb ? 0xffff : 1;
      } else
        out[y * 16 + x] = (uint16_t)dg_fdi_be16(data + 32 + i * 2);
    }
  free(data);
  if (!ok)
    lv_fail(values, "invalid native cursor image");
  return ok;
}
static const dg_cursor_bitmap_t *cursor_bitmap(wc_t *c, dg_runtime_t *d,
                                               dg_cursor_t cursor) {
  static dg_cursor_bitmap_t builtin;
  if (!cursor.image) {
    if (!dg_cursor_builtin(&builtin, cursor.resource)) {
      lv_fail(d->values, "unsupported cursor resource");
      return NULL;
    }
    return &builtin;
  }
  const dg_member_t *m = dg_member(d, cursor.image);
  const dg_member_t *mask = cursor.mask ? dg_member(d, cursor.mask) : NULL;
  if (!m || !m->asset || (cursor.mask && (!mask || !mask->asset))) {
    lv_fail(d->values, "missing cursor bitmap member");
    return NULL;
  }
  const char *mask_asset = mask ? mask->asset : "";
  if (strlen(m->asset) >= sizeof(c->cursors[0].image) ||
      strlen(mask_asset) >= sizeof(c->cursors[0].mask)) {
    lv_fail(d->values, "missing cursor bitmap member");
    return NULL;
  }
  wc_cursor_t *slot = &c->cursors[0];
  for (unsigned i = 0; i < WC_CURSOR_SLOTS; i++) {
    wc_cursor_t *entry = &c->cursors[i];
    if (entry->last && dg_cursor_equal(entry->cursor, cursor) &&
        !strcmp(entry->image, m->asset) && !strcmp(entry->mask, mask_asset)) {
      entry->last = ++c->serial;
      return &entry->bitmap;
    }
    if (entry->last < slot->last)
      slot = entry;
  }
  uint16_t pixels[256], coverage[256];
  bool color_cursor = cursor_is_color(m);
  if (!(color_cursor ? native_cursor_plane(c, d->values, m, pixels) : cursor_plane(c, d->values, m, pixels)) ||
      (mask && !cursor_plane(c, d->values, mask, coverage)))
    return NULL;
  if (!(color_cursor ? dg_cursor_color(&slot->bitmap, pixels, m->width, m->height, m->reg_x, m->reg_y) :
      dg_cursor_compose(&slot->bitmap, pixels, m->width, m->height,
                         mask ? coverage : NULL, mask ? mask->width : 0,
                         mask ? mask->height : 0, m->reg_x, m->reg_y))) {
    lv_fail(d->values, "unsupported color cursor bitmap");
    return NULL;
  }
  slot->cursor = cursor;
  memcpy(slot->image, m->asset, strlen(m->asset) + 1);
  memcpy(slot->mask, mask_asset, strlen(mask_asset) + 1);
  slot->last = ++c->serial;
  return &slot->bitmap;
}
const wc_resource_cursor_t *wc_source_cursor(wc_t *c,lv_runtime_t *values,unsigned resource) {
  uint32_t mask = values ? values->profile.source_cursor_mask : 0u;
  if (resource>=32 || !(mask & (UINT32_C(1)<<resource))) return NULL;
  wc_resource_cursor_t *source=&c->resource_cursor;
  if (!source->loaded || source->resource!=resource) {
    char asset[40];
    snprintf(asset,sizeof(asset),"d64-cursor-%u.dcur",resource);
    uint32_t length=0;
    uint8_t *data=wc_read_image_bytes(c,asset,&length);
    bool ok=wc_resource_cursor_decode(source,resource,data,length);
    free(data);
    if (!ok) { lv_fail(values,"missing or invalid executable cursor resource"); return NULL; }
  }
  return source;
}
int wc_native_cursor(dg_runtime_t *d) {
  dg_cursor_t cursor = dg_cursor_current(d);
  if (cursor.image || cursor.mask) return -1;
  if (cursor.resource >= 0 && cursor.resource < 32 &&
      (d->profile.source_cursor_mask & (UINT32_C(1) << (unsigned)cursor.resource)))
    return -1;
  switch (cursor.resource) {
  case -1: case 0: return 0;
  case 1: case 2: case 3: case 4: case 200: return cursor.resource;
  default: return -1;
  }
}
void wc_draw_cursor(wc_t *c, dg_runtime_t *d, dg_cursor_t cursor,
                        int pointer_x, int pointer_y) {
  c->cursor_rect_valid = false;
  if (!cursor.image && cursor.resource == 200)
    return; // Director's hidden cursor.
  if (!cursor.image && cursor.resource >= 0 && cursor.resource < 32 &&
      (d->profile.source_cursor_mask & (UINT32_C(1) << (unsigned)cursor.resource))) {
    const wc_resource_cursor_t *source=wc_source_cursor(c,d->values,(unsigned)cursor.resource);
    if (!source) return;
    int cl = pointer_x - (int)source->hot_x;
    int ct = pointer_y - (int)source->hot_y;
    int cr = cl + (int)source->width;
    int cb = ct + (int)source->height;
    if (cl < 0) cl = 0;
    if (ct < 0) ct = 0;
    if (cr > (int)c->width) cr = (int)c->width;
    if (cb > (int)c->height) cb = (int)c->height;
    if (cr > cl && cb > ct) {
      c->cursor_rect[0] = cl; c->cursor_rect[1] = ct;
      c->cursor_rect[2] = cr; c->cursor_rect[3] = cb;
      c->cursor_rect_valid = true;
    }
    for (unsigned row=0;row<source->height;row++)
      for (unsigned column=0;column<source->width;column++) {
        int x=pointer_x-(int)source->hot_x+(int)column;
        int y=pointer_y-(int)source->hot_y+(int)row;
        if (x>=0 && y>=0 && x<(int)c->width && y<(int)c->height) {
          uint32_t *pixel=&target(c)[(size_t)y*c->width+(size_t)x];
          *pixel=wc_resource_cursor_pixel(source->pixels[row*source->width+column],*pixel);
        }
      }
    return;
  }
  const dg_cursor_bitmap_t *bitmap = cursor_bitmap(c, d, cursor);
  if (!bitmap)
    return;
  int cl = pointer_x - bitmap->hot_x;
  int ct = pointer_y - bitmap->hot_y;
  int cr = cl + DG_CURSOR_SIZE;
  int cb = ct + DG_CURSOR_SIZE;
  if (cl < 0) cl = 0;
  if (ct < 0) ct = 0;
  if (cr > (int)c->width) cr = (int)c->width;
  if (cb > (int)c->height) cb = (int)c->height;
  if (cr > cl && cb > ct) {
    c->cursor_rect[0] = cl; c->cursor_rect[1] = ct;
    c->cursor_rect[2] = cr; c->cursor_rect[3] = cb;
    c->cursor_rect_valid = true;
  }
  uint16_t pixels[256];
  dg_cursor_pixels(bitmap, pixels);
  for (int row = 0; row < DG_CURSOR_SIZE; row++)
    for (int column = 0; column < DG_CURSOR_SIZE; column++) {
      int px = pointer_x - bitmap->hot_x + column, py = pointer_y - bitmap->hot_y + row;
      uint16_t pixel = pixels[row * DG_CURSOR_SIZE + column];
      if ((pixel & 1) && px >= 0 && py >= 0 && px < (int)c->width && py < (int)c->height)
        target(c)[(size_t)py * c->width + (size_t)px] = from5551(pixel);
    }
}

void wc_gpu_cursor_build(wc_t *c, dg_runtime_t *d, dg_cursor_t cursor,
                         int pointer_x, int pointer_y, wc_gpu_cursor_t *out) {
  out->active = false;
  if (!cursor.image && cursor.resource == 200)
    return;
  if (!cursor.image && cursor.resource >= 0 && cursor.resource < 32 &&
      (d->profile.source_cursor_mask & (UINT32_C(1) << (unsigned)cursor.resource))) {
    const wc_resource_cursor_t *source =
        wc_source_cursor(c, d->values, (unsigned)cursor.resource);
    if (!source || source->width > 64 || source->height > 64)
      return;
    out->active = true;
    out->x = pointer_x - (int)source->hot_x;
    out->y = pointer_y - (int)source->hot_y;
    out->width = source->width;
    out->height = source->height;
    uint64_t key = UINT64_C(0x100000000) | (uint64_t)wc_resource_cursor_hash(source);
    if (out->key != key) {
      out->key = key;
      for (unsigned i = 0; i < source->width * source->height; i++) {
        uint8_t m = source->pixels[i];
        out->pixels[i] = m == 0 ? 0xff000000u
                         : m == 1 ? 0xffffffffu
                         : m == 3 ? 0x80000000u
                                  : 0u;
      }
    }
    return;
  }
  const dg_cursor_bitmap_t *bitmap = cursor_bitmap(c, d, cursor);
  if (!bitmap)
    return;
  out->active = true;
  out->x = pointer_x - bitmap->hot_x;
  out->y = pointer_y - bitmap->hot_y;
  out->width = DG_CURSOR_SIZE;
  out->height = DG_CURSOR_SIZE;
  uint16_t raw[256];
  dg_cursor_pixels(bitmap, raw);
  uint64_t key = UINT64_C(14695981039346656037);
  for (unsigned i = 0; i < 256; i++) {
    key ^= raw[i];
    key *= UINT64_C(1099511628211);
  }
  if (!key) key = 1;
  if (out->key != key) {
    out->key = key;
    for (unsigned i = 0; i < 256; i++)
      out->pixels[i] = (raw[i] & 1u) ? from5551(raw[i]) : 0u;
  }
}


// ---- The probe state's cursor (platforms/native/image.c) ----

static bool native_cursor_plane(wc_t *c, lv_runtime_t *v, const dg_member_t *m,
                                uint16_t out[256]) {
  if (!m || !m->asset || !*m->asset) {
    lv_fail(v, "native cursor bitmap missing");
    return false;
  }
  uint32_t length;
  uint8_t *data = wc_read_image_bytes(c, m->asset, &length);
  if (!data) {
    lv_fail(v, "native cursor image missing");
    return false;
  }
  bool ok = length >= 32;
  bool rgba32 = ok && !memcmp(data, "FDI2", 4);
  bool planes = ok && !memcmp(data, "FDIA", 4);
  unsigned stride = rgba32 ? 4 : 2;
  uint64_t expected = 32u + bitmap_plane_pixels(m->width, m->height) * stride;
  uint32_t alpha_offset;
  ok = ok && m->width && m->height && !bitmap_needs_tiles(m->width, m->height);
  if (ok && planes)
    ok = dg_fdia_valid(data, length, m->width, m->height, &alpha_offset);
  else if (ok)
    ok = (rgba32 || !memcmp(data, "FDI1", 4)) && expected == length &&
         dg_fdi_be32(data + 4) == expected && dg_fdi_be16(data + 8) == m->width &&
         dg_fdi_be16(data + 10) == m->height;
  memset(out, 0, 256 * sizeof(*out));
  unsigned width = m->width < 16 ? m->width : 16;
  bool color_cursor = cursor_is_color(m);
  for (unsigned y = 0; ok && y < 16 && y < m->height; y++)
    for (unsigned x = 0; ok && x < width; x++) {
      const uint8_t *p = data + 32 + ((size_t)y * m->width + x) * stride;
      if (rgba32) {
        uint32_t pixel = dg_fdi_be32(p), rgb = pixel >> 8;
        if (color_cursor)
          out[y * 16 + x] = (uint16_t)(((pixel >> 27) << 11) | (((pixel >> 19) & 31) << 6) |
                                      (((pixel >> 11) & 31) << 1) | ((pixel & 255) >= 128));
        else {
          ok = !rgb || rgb == 0xffffff;
          out[y * 16 + x] = rgb ? 0xffff : 1;
        }
      } else
        out[y * 16 + x] = (uint16_t)dg_fdi_be16(p);
    }
  free(data);
  if (!ok)
    lv_fail(v, "invalid native cursor image");
  return ok;
}
bool wc_cursor_bitmap(wc_t *c, lv_runtime_t *v, const dg_member_t *m,
                      const dg_member_t *mask, dg_cursor_bitmap_t *out) {
  uint16_t pixels[256], coverage[256];
  if (!native_cursor_plane(c, v, m, pixels) ||
      (mask && !native_cursor_plane(c, v, mask, coverage)))
    return false;
  bool color_cursor = cursor_is_color(m);
  bool ok = color_cursor ? dg_cursor_color(out, pixels, m->width, m->height, m->reg_x, m->reg_y) :
      dg_cursor_compose(out, pixels, m->width, m->height, mask ? coverage : NULL,
                              mask ? mask->width : 0, mask ? mask->height : 0,
                              m->reg_x, m->reg_y);
  if (!ok)
    lv_fail(v, "unsupported color cursor bitmap");
  return ok;
}
