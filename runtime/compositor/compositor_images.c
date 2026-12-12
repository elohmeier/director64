// Image decoding (FDI/FDIA/FDIC/WebP), LRU/plane cache, and Mask9 composition.
#include "compositor_internal.h"
#include "bitmap_tiles.h"
#include "image_plan.h"
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

bool wc_decode_v(bool d85, bool d7, bool modern, const uint8_t *data,
                 uint32_t length, unsigned width, unsigned height, unsigned ink,
                 uint32_t *out, bool *follow_alpha) {
  if (length < 32 || !width || !height || width > UINT16_MAX ||
      height > UINT16_MAX)
    return false;
  bool rgba32 = !memcmp(data, "FDI2", 4), planes = !memcmp(data, "FDIA", 4);
  bool indexed = !memcmp(data, "FDIC", 4), plain = !memcmp(data, "FDI1", 4);
  uint32_t alpha_offset = 0, index_offset = 0;
  unsigned bits = 0, colors = 0;
  uint64_t pixels = bitmap_plane_pixels(width, height);
  bool valid;
  if (planes)
    valid = dg_fdia_valid(data, length, width, height, &alpha_offset);
  else if (indexed)
    valid = dg_fdic_valid(data, length, width, height, &bits, &colors,
                          &index_offset);
  else
    valid = (plain || rgba32) &&
            32u + pixels * (rgba32 ? 4u : 2u) == (uint64_t)length &&
            dg_fdi_be32(data + 4) == length &&
            dg_fdi_be16(data + 8) == width && dg_fdi_be16(data + 10) == height;
  if (!valid)
    return false;
  bool follow = dg_fdi_follow_alpha(data);
  bool rich = dg_fdi_rich_text(data);
  // Coverage-carrying images are a D7-and-later form; plain D6 reads the
  // matte bit only.
  if (!modern) follow = false;
  if (rich) follow = ink == 36;
  *follow_alpha = follow;
  // Multi-bit Director 7 Blend retains the bitmap's exterior matte. Keeping
  // the whole rectangle turns LZ4's cropped star overlay into a white band.
  // One-bit Blend remains rectangular. Behavioral reference: clean ScummVM
  // 41ac2b31847622d0662d22c03fe6979e3b43cfbc, channel.cpp getMask (no code copied).
  if (d7 && !rich && ink == 32 && data[19] > 1) ink = 8;
  bool tiled = bitmap_needs_tiles(width, height);
  for (unsigned y = 0; y < height; y++)
    for (unsigned x = 0; x < width; x++) {
      uint64_t i = tiled ? bitmap_tile_index(width, x, y)
                         : (uint64_t)y * width + x;
      uint32_t pixel;
      if (indexed && dg_fdi_palette_brush(data)) {
        pixel=0xff000000u|dg_fdic_index(data,bits,index_offset,width,height,x,y);
      } else if (indexed) {
        uint16_t word = dg_fdic_texel(data, bits, index_offset, width, height,
                                      x, y);
        pixel = from5551(rich ? word : dg_bitmap_ink16_v(d85, word, ink, follow));
      } else if (rgba32) {
        uint32_t raw = dg_fdi_be32(data + 32 + i * 4);
        pixel = from8888(rich ? raw : dg_bitmap_ink32_v(d85, raw, ink, follow));
      } else if (planes) {
        uint16_t word = (uint16_t)dg_fdi_be16(data + 32 + i * 2);
        uint8_t alpha = rich ? data[alpha_offset + i] : dg_bitmap_alpha16(word, data[alpha_offset + i], ink);
        pixel = (from5551(word) & 0xffffffu) | (uint32_t)alpha << 24;
      } else {
        uint16_t word = (uint16_t)dg_fdi_be16(data + 32 + i * 2);
        pixel = from5551(rich ? word : dg_bitmap_ink16_v(d85, word, ink, follow));
      }
      if (rich) {
        uint32_t packed = (pixel & 255) << 24 | (pixel & 0xff00) << 8 |
                          (pixel >> 16 & 255) << 8 | pixel >> 24;
        pixel = from8888(dg_rich_pixel32(packed, data, ink));
      }
      out[(size_t)y * width + x] = pixel;
    }
  return true;
}


static unsigned image_hash_key(const char *asset, unsigned ink) {
  uint32_t h = 2166136261u ^ ink;
  for (const unsigned char *p = (const unsigned char *)asset; *p; p++)
    h = (h ^ *p) * 16777619u;
  return h & (WC_IMAGE_HASH_SLOTS - 1u);
}

static void image_hash_insert(wc_t *c, unsigned slot) {
  unsigned mask = WC_IMAGE_HASH_SLOTS - 1u;
  unsigned idx = image_hash_key(c->images[slot].name, c->images[slot].ink);
  while (c->image_hash[idx])
    idx = (idx + 1u) & mask;
  c->image_hash[idx] = (uint16_t)(slot + 1u);
}

static void image_hash_remove(wc_t *c, unsigned slot) {
  unsigned mask = WC_IMAGE_HASH_SLOTS - 1u;
  unsigned idx = image_hash_key(c->images[slot].name, c->images[slot].ink);
  while (c->image_hash[idx]) {
    if (c->image_hash[idx] == (uint16_t)(slot + 1u)) {
      unsigned hole = idx;
      for (unsigned next = (hole + 1u) & mask; c->image_hash[next];
           next = (next + 1u) & mask) {
        unsigned s = c->image_hash[next] - 1u;
        unsigned home = image_hash_key(c->images[s].name, c->images[s].ink);
        if (((next - home) & mask) >= ((next - hole) & mask)) {
          c->image_hash[hole] = c->image_hash[next];
          hole = next;
        }
      }
      c->image_hash[hole] = 0;
      return;
    }
    idx = (idx + 1u) & mask;
  }
}

static wc_image_t *image_hash_find(wc_t *c, const char *asset, unsigned ink) {
  unsigned mask = WC_IMAGE_HASH_SLOTS - 1u;
  unsigned idx = image_hash_key(asset, ink);
  while (c->image_hash[idx]) {
    wc_image_t *image = &c->images[c->image_hash[idx] - 1u];
    if (image->ink == ink && !strcmp(image->name, asset))
      return image;
    idx = (idx + 1u) & mask;
  }
  return NULL;
}

static uint64_t plane_key_hash(const void *key, size_t bytes) {
  const uint8_t *p = (const uint8_t *)key;
  uint64_t h = UINT64_C(14695981039346656037);
  for (size_t i = 0; i < bytes; i++)
    h = (h ^ p[i]) * UINT64_C(1099511628211);
  return h;
}

uint32_t wc_alloc_gpu_id(wc_t *c) {
  uint32_t id = ++c->next_gpu_id;
  if (!id) id = ++c->next_gpu_id;
  return id;
}

void wc_evict_image(wc_t *c, wc_image_t *image) {
  unsigned slot = (unsigned)(image - c->images);
  if (slot < WC_IMAGE_SLOTS && image->pixels)
    image_hash_remove(c, slot);
  if (image->gpu_id && c->gpu.evict_texture)
    c->gpu.evict_texture(c->gpu.ctx, image->gpu_id);
  c->image_bytes -= image->bytes;
  free(image->pixels);
  memset(image, 0, sizeof(*image));
  c->evictions++;
}

void wc_plane_evict(wc_t *c, wc_cached_plane_t *plane) {
  wc_cached_plane_t **link = &c->planes;
  while (*link && *link != plane)
    link = &(*link)->next;
  if (!*link)
    return;
  *link = plane->next;
  unsigned bucket = (unsigned)(plane->key_hash & (WC_PLANE_HASH_SLOTS - 1u));
  wc_cached_plane_t **hlink = &c->plane_hash[bucket];
  while (*hlink && *hlink != plane)
    hlink = &(*hlink)->hash_next;
  if (*hlink)
    *hlink = plane->hash_next;
  if (plane->image.gpu_id && c->gpu.evict_texture)
    c->gpu.evict_texture(c->gpu.ctx, plane->image.gpu_id);
  c->image_bytes -= plane->image.bytes;
  free(plane->image.pixels);
  free(plane);
  c->evictions++;
}

const wc_image_t *wc_plane_find(wc_t *c, unsigned kind, const void *key,
                                    size_t bytes) {
  if (c->cache_disabled) return NULL;
  uint64_t hash = plane_key_hash(key, bytes);
  unsigned bucket = (unsigned)(hash & (WC_PLANE_HASH_SLOTS - 1u));
  for (wc_cached_plane_t *p = c->plane_hash[bucket]; p; p = p->hash_next)
    if (p->kind == kind && p->key_bytes == bytes && p->key_hash == hash &&
        !memcmp(p->key, key, bytes)) {
      p->image.last = c->serial;
      c->plane_hits++;
      return &p->image;
    }
  return NULL;
}

// A cache is optional. If all admitted pictures are still in use, render the
// new plane normally and release it afterward instead of exceeding its budget.
static bool evict_oldest(wc_t *);
const wc_image_t *wc_plane_keep(wc_t *c, unsigned kind, const void *key,
                                    size_t bytes, size_t replace_prefix,
                                    const wc_image_t *image) {
  if (c->cache_disabled) return NULL;
  size_t pixels = (size_t)image->width * image->height * sizeof(*image->pixels);
  if (bytes > SIZE_MAX - sizeof(wc_cached_plane_t) ||
      pixels > SIZE_MAX - bytes - sizeof(wc_cached_plane_t))
    return NULL;
  size_t total = pixels + bytes + sizeof(wc_cached_plane_t);
  if (total > c->image_budget)
    return NULL;
  // Animated instances retain their latest surface, not every historical
  // revision. Mask pairs have no replacement prefix and remain ordinary LRU.
  for (wc_cached_plane_t *p = c->planes, *next; p; p = next) {
    next = p->next;
    if (replace_prefix && p->kind == kind && p->key_bytes >= replace_prefix &&
        !memcmp(p->key, key, replace_prefix))
      wc_plane_evict(c, p);
  }
  while (c->image_bytes > c->image_budget - total && evict_oldest(c)) {
  }
  if (c->image_bytes > c->image_budget - total)
    return NULL;
  wc_cached_plane_t *p = malloc(sizeof(*p) + bytes);
  if (!p)
    return NULL;
  uint64_t hash = plane_key_hash(key, bytes);
  unsigned bucket = (unsigned)(hash & (WC_PLANE_HASH_SLOTS - 1u));
  *p = (wc_cached_plane_t){
      .next = c->planes, .hash_next = c->plane_hash[bucket], .image = *image,
      .key_hash = hash, .key_bytes = bytes, .kind = kind};
  p->image.last = c->serial;
  p->image.bytes = total;
  p->image.gpu_id = wc_alloc_gpu_id(c);
  memcpy(p->key, key, bytes);
  c->planes = p;
  c->plane_hash[bucket] = p;
  c->image_bytes += total;
  c->plane_builds++;
  return &p->image;
}

// Least recently used, never an image the composite in progress has drawn.
static bool evict_oldest(wc_t *c) {
  wc_image_t *oldest = NULL;
  wc_cached_plane_t *derived = NULL;
  for (wc_cached_plane_t *p = c->planes; p; p = p->next)
    // Derived planes are consumed immediately by draw_bitmap, which cannot
    // load another asset. They need no frame-long pin after that CPU draw.
    if (!oldest || p->image.last < oldest->last) {
      oldest = &p->image; derived = p;
    }
  for (unsigned i = 0; i < WC_IMAGE_SLOTS; i++) {
    wc_image_t *image = &c->images[i];
    if (image->pixels && image->last != c->serial &&
        (!oldest || image->last < oldest->last)) {
      oldest = image; derived = NULL;
    }
  }
  if (!oldest)
    return false;
  if (derived) wc_plane_evict(c, derived);
  else wc_evict_image(c, oldest);
  c->pressure_evictions++;
  return true;
}

#if defined(DIRECTOR64_WEBP) && DIRECTOR64_WEBP
#include "webp_image.h"
#endif
// An image asset's stored bytes, malloc'd: an image the importer packed as
// WebP ("D64W", webp_image.c) decodes back to exactly them. NULL when the
// asset is missing or damaged.
uint8_t *wc_read_image_bytes(wc_t *c, const char *asset, uint32_t *length) {
  *length = 0;
  uint32_t n = asset && *asset ? c->host.read(c->host.ctx, asset, NULL, 0) : 0;
  uint8_t *data = n ? malloc(n) : NULL;
  if (!data || c->host.read(c->host.ctx, asset, data, n) != n) {
    free(data);
    return NULL;
  }
#if defined(DIRECTOR64_WEBP) && DIRECTOR64_WEBP
  if (dg_webp_packed(data, n)) {
    uint8_t *fdi = dg_webp_fdi(data, n, length);
    free(data);
    return fdi;
  }
#endif
  *length = n;
  return data;
}
void wc_image_coverage(wc_image_t *image) {
  image->coverage_scanned = true;
  image->binary_coverage = true;
  image->cover_l = image->width;
  image->cover_t = image->height;
  image->cover_r = image->cover_b = 0;
  for (unsigned y = 0; y < image->height; y++)
    for (unsigned x = 0; x < image->width; x++) {
      unsigned alpha = image->pixels[(size_t)y * (image->stride ? image->stride : image->width) + x] >> 24;
      if (alpha && alpha != 255) image->binary_coverage = false;
      if (alpha) {
        if (x < image->cover_l) image->cover_l = x;
        if (x >= image->cover_r) image->cover_r = x + 1;
        if (y < image->cover_t) image->cover_t = y;
        image->cover_b = y + 1;
      }
    }
}

#if defined(DIRECTOR64_WEBP) && DIRECTOR64_WEBP
static bool wc_decode_webp_direct(bool d85, bool d7, bool modern,
                                  const uint8_t *raw, uint32_t raw_length,
                                  const uint8_t *header, uint32_t stored_length,
                                  unsigned width, unsigned height, unsigned ink,
                                  uint32_t *out, bool *follow_alpha) {
  if (stored_length < 32 || !width || !height || width > UINT16_MAX ||
      height > UINT16_MAX)
    return false;
  bool rgba32 = !memcmp(header, "FDI2", 4);
  bool planes = !memcmp(header, "FDIA", 4);
  bool plain = !memcmp(header, "FDI1", 4);
  uint32_t alpha_offset = 0;
  uint64_t plane_pixels = bitmap_plane_pixels(width, height);
  bool valid;
  if (planes)
    valid = dg_fdia_valid(header, stored_length, width, height, &alpha_offset);
  else
    valid = (plain || rgba32) &&
            32u + plane_pixels * (rgba32 ? 4u : 2u) == (uint64_t)stored_length &&
            dg_fdi_be32(header + 4) == stored_length &&
            dg_fdi_be16(header + 8) == width && dg_fdi_be16(header + 10) == height;
  if (!valid)
    return false;
  if (!dg_webp_decode_rgba(raw, raw_length, (uint8_t *)out, width, height))
    return false;
  bool follow = dg_fdi_follow_alpha(header);
  bool rich = dg_fdi_rich_text(header);
  if (!modern) follow = false;
  if (rich) follow = ink == 36;
  *follow_alpha = follow;
  if (d7 && !rich && ink == 32 && header[19] > 1) ink = 8;
  size_t count = (size_t)width * height;
  if (rgba32 && !rich) {
    bool whole = dg_ink_whole_rect_v(d85, ink) && !follow;
#if defined(__BYTE_ORDER__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
    if (ink != 36 && !whole)
      return true;
    if (ink != 36 && whole) {
      for (size_t i = 0; i < count; i++)
        out[i] |= 0xff000000u;
      return true;
    }
#endif
    const uint8_t *bytes = (const uint8_t *)out;
    for (size_t i = 0; i < count; i++) {
      const uint8_t *p = bytes + i * 4;
      uint32_t raw32 = (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 |
                       (uint32_t)p[2] << 8 | p[3];
      out[i] = from8888(dg_bitmap_ink32_v(d85, raw32, ink, follow));
    }
    return true;
  }
  const uint8_t *bytes = (const uint8_t *)out;
  for (size_t i = 0; i < count; i++) {
    const uint8_t *p = bytes + i * 4;
    uint32_t pixel;
    if (rgba32) {
      uint32_t raw32 = (uint32_t)p[0] << 24 | (uint32_t)p[1] << 16 |
                       (uint32_t)p[2] << 8 | p[3];
      pixel = from8888(raw32);
    } else if (planes) {
      uint16_t word = (uint16_t)((unsigned)(p[0] >> 3) << 11 |
                                 (unsigned)(p[1] >> 3) << 6 |
                                 (unsigned)(p[2] >> 3) << 1 | (p[3] > 0));
      uint8_t alpha = rich ? p[3] : dg_bitmap_alpha16(word, p[3], ink);
      pixel = (from5551(word) & 0xffffffu) | (uint32_t)alpha << 24;
    } else {
      uint16_t word = (uint16_t)((unsigned)(p[0] >> 3) << 11 |
                                 (unsigned)(p[1] >> 3) << 6 |
                                 (unsigned)(p[2] >> 3) << 1 | (p[3] > 0));
      pixel = from5551(rich ? word : dg_bitmap_ink16_v(d85, word, ink, follow));
    }
    if (rich) {
      uint32_t packed = (pixel & 255) << 24 | (pixel & 0xff00) << 8 |
                        (pixel >> 16 & 255) << 8 | pixel >> 24;
      pixel = from8888(dg_rich_pixel32(packed, header, ink));
    }
    out[i] = pixel;
  }
  return true;
}
#endif

const wc_image_t *wc_image(wc_t *c, lv_runtime_t *values, const char *asset,
                           unsigned width, unsigned height, unsigned ink) {
  if (!asset || !*asset || strlen(asset) >= sizeof(c->images[0].name)) {
    lv_fail(values, "missing native image file");
    return NULL;
  }
  wc_image_t *hit = image_hash_find(c, asset, ink);
  if (hit) {
    hit->last = c->serial;
    return hit;
  }
  wc_image_t *free_slot = NULL;
  for (unsigned i = 0; i < WC_IMAGE_SLOTS; i++) {
    if (!c->images[i].pixels) {
      free_slot = &c->images[i];
      break;
    }
  }
  // Prefer a zero-copy view into mmap'd assets when the host provides one.
  const uint8_t *raw = NULL;
  uint8_t *owned = NULL;
  uint32_t raw_length = 0;
  if (c->host.view)
    raw = c->host.view(c->host.ctx, asset, &raw_length);
  if (!raw) {
    uint32_t n = c->host.read(c->host.ctx, asset, NULL, 0);
    owned = n ? malloc(n) : NULL;
    if (!owned || c->host.read(c->host.ctx, asset, owned, n) != n) {
      free(owned);
      lv_fail(values, "missing native image file");
      return NULL;
    }
    raw = owned;
    raw_length = n;
  }
  bool webp = false;
  const uint8_t *header = raw;
  uint32_t header_length = raw_length;
#if defined(DIRECTOR64_WEBP) && DIRECTOR64_WEBP
  if (dg_webp_packed(raw, raw_length)) {
    unsigned hw = 0, hh = 0;
    header = dg_webp_header(raw, raw_length, &header_length, &hw, &hh);
    if (!header) {
      free(owned);
      lv_fail(values, "missing native image file");
      return NULL;
    }
    webp = true;
    if (!width && !height) {
      width = hw;
      height = hh;
    }
  } else
#endif
  if (!width && !height) {
    if (raw_length < 32) {
      free(owned);
      lv_fail(values, "missing native image file");
      return NULL;
    }
    width = dg_fdi_be16(raw + 8);
    height = dg_fdi_be16(raw + 10);
  }
  size_t bytes = (size_t)width * height * 4;
  while ((c->image_bytes + bytes > c->image_budget || !free_slot) &&
         evict_oldest(c))
    if (!free_slot)
      for (unsigned i = 0; i < WC_IMAGE_SLOTS && !free_slot; i++)
        if (!c->images[i].pixels)
          free_slot = &c->images[i];
  if (!free_slot) {
    free(owned);
    lv_fail(values, "image cache handles exhausted");
    return NULL;
  }
  uint32_t *pixels = malloc(bytes ? bytes : 4);
  bool follow = false;
  bool d85 = values && dg_p_d85(&values->profile);
  bool d7 = values && dg_p_d7(&values->profile);
  bool modern = !values || dg_p_modern(&values->profile);
  bool ok = false;
  if (pixels) {
#if defined(DIRECTOR64_WEBP) && DIRECTOR64_WEBP
    if (webp)
      ok = wc_decode_webp_direct(d85, d7, modern, raw, raw_length, header,
                                 header_length, width, height, ink, pixels, &follow);
    else
#endif
      ok = wc_decode_v(d85, d7, modern, raw, raw_length, width, height, ink, pixels, &follow);
  }
  (void)webp;
  int reg_x = ok ? (int16_t)dg_fdi_be16(header + 12) : 0;
  int reg_y = ok ? (int16_t)dg_fdi_be16(header + 14) : 0;
  unsigned depth = ok ? dg_fdi_depth(header) : 0;
  bool rgb555 = ok && memcmp(header, "FDI2", 4);
  bool rich_text = ok && dg_fdi_rich_text(header);
  bool palette_brush = ok && dg_fdi_palette_brush(header);
  unsigned cover_l=0, cover_t=0, cover_r=0, cover_b=0;
  bool planned = ok && dg_image_coverage_hint_v(d85, header, header_length, ink, follow, &cover_l, &cover_t, &cover_r, &cover_b);
  free(owned);
  if (!ok) {
#ifdef DIRECTOR64_DEV_LENIENT
    dev_print( "DEV invalid native image %s %ux%u ink %u length %u\n", asset, width, height, ink, header_length);
#endif
    free(pixels);
    if (pixels) {
      char message[160];
      snprintf(message,sizeof(message),"invalid native image: %.40s expected=%ux%u bytes=%u",asset,width,height,header_length);
      lv_fail(values,message);
    } else lv_fail(values,"native image allocation");
    return NULL;
  }
  wc_image_t *image = free_slot;
  memcpy(image->name, asset, strlen(asset) + 1);
  image->ink = ink;
  image->width = width;
  image->height = height;
  image->depth = depth;
  image->rgb555 = rgb555;
  image->rich_text = rich_text;
  image->palette_brush = palette_brush;
  image->follow_alpha = follow;
  image->pixels = pixels;
  image->bytes = bytes;
  image->gpu_id = wc_alloc_gpu_id(c);
  image->last = c->serial;
  image->reg_x = reg_x;
  image->reg_y = reg_y;
  if (planned) { image->cover_l=cover_l; image->cover_t=cover_t; image->cover_r=cover_r; image->cover_b=cover_b; }
  else wc_image_coverage(image);
  image_hash_insert(c, (unsigned)(image - c->images));
  c->image_bytes += bytes;
  c->loads++;
  return image;
}


bool wc_hit(wc_t *c, lv_runtime_t *values, const dg_member_t *m, unsigned ink,
            int x, int y) {
  // Director only uses the bitmap matte for matte ink. Background-transparent
  // sprites still receive input throughout their rectangular bounds.
  if (ink != 8)
    return true;
  if (x < 0 || y < 0 || x >= m->width || y >= m->height)
    return false;
  const wc_image_t *image = wc_image(c, values, m->asset, m->width, m->height, ink);
  return image && (image->pixels[(size_t)y * image->width + (unsigned)x] >> 24);
}

// Director's mask ink: the cast member after the sprite's is its mask, and
// light mask pixels make the image transparent; a neighbour that is no mask
// leaves the image as it is (ink.h dg_mask_pair_v).
bool wc_mask_pair(const dg_runtime_t *d, const dg_member_t *member, const dg_member_t *mask) {
  return dg_mask_pair_v(dg_p_d85(&d->profile), member->name, mask->name,
                        (int)mask->width - (int)member->width,
                        (int)mask->height - (int)member->height);
}
void wc_apply_mask(wc_t *c, dg_runtime_t *d, const dg_member_t *member, const dg_member_t *mask,
                       wc_image_t *image) {
  unsigned width, height;
  width = mask->width; height = mask->height;
  const dg_pixel_image_t *mutable = dg_member_image(d, mask->id);
  dg_member_t mask_info;
  const uint32_t *mask_pixels;
  if (mutable) {
    mask_info = *mask; mask = &mask_info;
    mask_info.width = width = mutable->width; mask_info.height = height = mutable->height;
    mask_info.reg_x = mutable->reg_x; mask_info.reg_y = mutable->reg_y;
    mask_pixels = mutable->pixels;
  } else {
    const wc_image_t *mask_image = wc_image(c, d->values, mask->asset, width, height, 8);
    if (!mask_image) return;
    mask_pixels = mask_image->pixels;
  }
  // Director 8.5 masks are trimmed to their own bounds and placed by
  // registration point; the trimmed-away white is transparent.
  bool d85 = dg_p_d85(&d->profile);
  int offset_x = d85 ? member->reg_x - mask->reg_x : 0;
  int offset_y = d85 ? member->reg_y - mask->reg_y : 0;
  bool trimmed = d85 && (mask->width != member->width || mask->height != member->height ||
                         offset_x || offset_y);
  // Authored masks can differ by a pixel from their image; sampling clamps
  // over the overlap, like the original.
  unsigned full_width = image->source_width ? image->source_width : image->width;
  unsigned full_height = image->source_height ? image->source_height : image->height;
  // Precompute horizontal mask coordinate mapping once outside the y loop
  // (avoids W*H 64-bit integer divisions on 32-bit ARM).
  unsigned mx_stack[1024];
  unsigned *mx_map = image->width <= 1024 ? mx_stack
                                          : malloc((size_t)image->width * sizeof(unsigned));
  if (mx_map) {
    for (unsigned x = 0; x < image->width; x++) {
      int64_t px = (int64_t)x + (image->source_width ? image->source_x : 0);
      if (trimmed) {
        int64_t ax = px * member->width / full_width - offset_x;
        mx_map[x] = (ax < 0 || ax >= mask->width)
                        ? UINT_MAX
                        : (unsigned)(ax * width / mask->width);
      } else {
        mx_map[x] = px >= 0 && px < width ? (unsigned)px : width - 1;
      }
    }
  }
  for (unsigned y = 0; y < image->height; y++) {
    int64_t py = (int64_t)y + (image->source_height ? image->source_y : 0);
    unsigned my = py >= 0 && py < height ? (unsigned)py : height - 1;
    // Preserve both original integer sampling stages: full-plane pixel to
    // authored member coordinate, then authored mask coordinate to texel.
    // Combining the divisions changes phase for nonintegral prescaling.
    int64_t ay = py * member->height / full_height - offset_y;
    uint32_t *dst_row = &image->pixels[(size_t)y * image->width];
    if (trimmed && (ay < 0 || ay >= mask->height)) {
      for (unsigned x = 0; x < image->width; x++)
        dst_row[x] &= 0x00ffffffu;
      continue;
    }
    if (trimmed)
      my = (unsigned)(ay * height / mask->height);
    const uint32_t *mask_row = &mask_pixels[(size_t)my * width];
    if (mx_map) {
      for (unsigned x = 0; x < image->width; x++) {
        unsigned mx = mx_map[x];
        if (mx == UINT_MAX) {
          dst_row[x] &= 0x00ffffffu;
          continue;
        }
        uint32_t mask_pixel = mask_row[mx];
        unsigned alpha = dg_mask_alpha_v(d85, mask_pixel, dst_row[x] >> 24, image->follow_alpha);
        dst_row[x] = (dst_row[x] & 0x00ffffffu) | (uint32_t)alpha << 24;
      }
    } else {
      for (unsigned x = 0; x < image->width; x++) {
        int64_t px = (int64_t)x + (image->source_width ? image->source_x : 0);
        unsigned mx = px >= 0 && px < width ? (unsigned)px : width - 1;
        if (trimmed) {
          int64_t ax = px * member->width / full_width - offset_x;
          if (ax < 0 || ax >= mask->width) {
            dst_row[x] &= 0x00ffffffu;
            continue;
          }
          mx = (unsigned)(ax * width / mask->width);
        }
        uint32_t mask_pixel = mask_row[mx];
        unsigned alpha = dg_mask_alpha_v(d85, mask_pixel, dst_row[x] >> 24, image->follow_alpha);
        dst_row[x] = (dst_row[x] & 0x00ffffffu) | (uint32_t)alpha << 24;
      }
    }
  }
  if (mx_map && mx_map != mx_stack) free(mx_map);
  wc_image_coverage(image);
}

typedef struct {
  char source[40], mask[40];
  unsigned width, height, source_width, source_height;
  int source_x, source_y;
  uint16_t member_width, member_height, mask_width, mask_height;
  int16_t member_x, member_y, mask_x, mask_y;
  bool follow_alpha;
} wc_mask_key_t;

const wc_image_t *wc_masked_image(wc_t *c, dg_runtime_t *d, const dg_member_t *member,
    const dg_member_t *mask, const wc_image_t *source, wc_image_t *temporary) {
  wc_mask_key_t key = {0};
  bool cacheable = source->name[0] && !source->palette_brush && mask->asset &&
      strlen(mask->asset) < sizeof(key.mask) && !dg_member_image(d, mask->id);
  if (cacheable) {
    memcpy(key.source, source->name, sizeof(key.source));
    memcpy(key.mask, mask->asset, strlen(mask->asset) + 1);
    key.width=source->width; key.height=source->height;
    key.source_width=source->source_width; key.source_height=source->source_height;
    key.source_x=source->source_x; key.source_y=source->source_y;
    key.member_width=member->width; key.member_height=member->height;
    key.mask_width=mask->width; key.mask_height=mask->height;
    key.member_x=member->reg_x; key.member_y=member->reg_y;
    key.mask_x=mask->reg_x; key.mask_y=mask->reg_y;
    key.follow_alpha=source->follow_alpha;
    const wc_image_t *cached = wc_plane_find(c, 1, &key, sizeof(key));
    if (cached) return cached;
  }
  *temporary = *source;
  temporary->gpu_id = 0;
  temporary->pixels = malloc((size_t)source->width * source->height * sizeof(*source->pixels));
  if (!temporary->pixels) { lv_fail(d->values, "mask image allocation"); return NULL; }
  memcpy(temporary->pixels, source->pixels,
         (size_t)source->width * source->height * sizeof(*source->pixels));
  wc_apply_mask(c, d, member, mask, temporary);
  if (d->values->failed) return temporary;
  if (cacheable) {
    const wc_image_t *cached = wc_plane_keep(c, 1, &key, sizeof(key), 0, temporary);
    if (cached) { temporary->pixels = NULL; return cached; }
  }
  return temporary;
}
bool wc_film_leaf_safe(void *context, dg_runtime_t *d,
    const dg_sprite_t *sprite, const dg_member_t *member,
    const dg_film_layer_t *layer) {
  wc_t *c = context;
  dg_member_t direct;
  if (layer->asset && *layer->asset) {
    direct = (dg_member_t){.type = 1, .asset = layer->asset,
        .width = layer->value.width, .height = layer->value.height};
    member = &direct;
  }
  if (!member) return sprite->value.type < 16;
  if (member->source_xtra || member->flash_field_count || member->flash_clip_count ||
      dg_member_image(d, member->id)) return false;
  if (member->type == 4 || member->type == 6 || member->type == 11 || member->type == 14)
    return true;
  unsigned ink = sprite->value.ink, width, height;
  const char *asset = member->asset;
  if (member->type == 8) {
    asset = dg_shape_texture(d, member, dg_member_pattern(d, member));
    if (!asset || !*asset) return true;
    width = height = ink = 0;
  } else if (member->type == 1 || member->type == 5 || member->type == 12) {
    width = member->width; height = member->height;
    if (ink == 36 && member->type != 12) ink = 0;
  } else if (member->type == 2) {
    asset = dg_film_asset(member, sprite);
    width = height = 0;
  } else return false;
  // Mask starts from the same matte-decoded bitmap as the actual draw path.
  if (ink == 9) ink = 8;
  const wc_image_t *source = wc_image(c, d->values, asset, width, height, ink);
  if (!source) return false;
  wc_image_t temporary = {0};
  if (sprite->value.ink == 9) {
    const dg_member_t *mask = dg_member(d, member->id + 1);
    if (mask && mask->type == 1 && wc_mask_pair(d, member, mask)) {
      if (dg_member_image(d, mask->id)) return false;
      source = wc_masked_image(c, d, member, mask, source, &temporary);
      if (!source) return false;
    }
  }
  // These records are owned mutable cache entries, even when returned through
  // a const view. Coverage hints avoid the initial scan; qualify binary alpha
  // once if a native-film composition needs this stronger property.
  if (!source->coverage_scanned) wc_image_coverage((wc_image_t *)source);
  bool safe = source->binary_coverage;
  free(temporary.pixels);
  return safe;
}

bool wc_member_resident(wc_t *c,dg_runtime_t *d,uint32_t member,bool load) {
  const dg_member_t *m=dg_member(d,member);
  if(!m || (m->type!=1 && m->type!=5 && m->type!=12) || !m->asset || !*m->asset)return false;
  for(unsigned i=0;i<WC_IMAGE_SLOTS;i++)if(c->images[i].pixels && !strcmp(c->images[i].name,m->asset))return true;
  if(!load)return false;
  if(!c->host.read || !c->host.read(c->host.ctx,m->asset,NULL,0)) {
    char message[160];snprintf(message,sizeof(message),"preload image asset unavailable: %s",m->asset);
    lv_fail(d->values,message);return false;
  }
  return wc_image(c,d->values,m->asset,m->width,m->height,8)!=NULL;
}
