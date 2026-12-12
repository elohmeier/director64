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


void wc_evict_image(wc_t *c, wc_image_t *image) {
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
  c->image_bytes -= plane->image.bytes;
  free(plane->image.pixels);
  free(plane);
  c->evictions++;
}

const wc_image_t *wc_plane_find(wc_t *c, unsigned kind, const void *key,
                                    size_t bytes) {
  if (c->cache_disabled) return NULL;
  for (wc_cached_plane_t *p = c->planes; p; p = p->next)
    if (p->kind == kind && p->key_bytes == bytes &&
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
  *p = (wc_cached_plane_t){
      .next = c->planes, .image = *image, .key_bytes = bytes, .kind = kind};
  p->image.last = c->serial;
  p->image.bytes = total;
  memcpy(p->key, key, bytes);
  c->planes = p;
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

const wc_image_t *wc_image(wc_t *c, lv_runtime_t *values, const char *asset,
                           unsigned width, unsigned height, unsigned ink) {
  if (!asset || !*asset || strlen(asset) >= sizeof(c->images[0].name)) {
    lv_fail(values, "missing native image file");
    return NULL;
  }
  wc_image_t *free_slot = NULL;
  for (unsigned i = 0; i < WC_IMAGE_SLOTS; i++) {
    wc_image_t *image = &c->images[i];
    if (!image->pixels) {
      if (!free_slot)
        free_slot = image;
      continue;
    }
    if (image->ink == ink && !strcmp(image->name, asset)) {
      image->last = c->serial;
      return image;
    }
  }
  // A pose cut to its coverage (film.rs trim) gives its own size.
  uint8_t *data = NULL;
  uint32_t length = 0;
  if (!width && !height) {
    data = wc_read_image_bytes(c, asset, &length);
    if (!data || length < 32) {
      free(data);
      lv_fail(values, "missing native image file");
      return NULL;
    }
    width = dg_fdi_be16(data + 8);
    height = dg_fdi_be16(data + 10);
  }
  size_t bytes = (size_t)width * height * 4;
  while ((c->image_bytes + bytes > c->image_budget || !free_slot) &&
         evict_oldest(c))
    if (!free_slot)
      for (unsigned i = 0; i < WC_IMAGE_SLOTS && !free_slot; i++)
        if (!c->images[i].pixels)
          free_slot = &c->images[i];
  if (!free_slot) {
    free(data);
    lv_fail(values, "image cache handles exhausted");
    return NULL;
  }
  // The base-image budget is a soft target: assets used by this render stay
  // pinned until it completes. Preserve that working-set policy when every
  // remaining image is pinned; optional derived planes never over-admit.
  if (!data) {
    data = wc_read_image_bytes(c, asset, &length);
    if (!data) {
      lv_fail(values, "missing native image file");
      return NULL;
    }
  }
  uint32_t *pixels = malloc(bytes ? bytes : 4);
  bool follow = false;
  bool d85 = values && dg_p_d85(&values->profile);
  bool d7 = values && dg_p_d7(&values->profile);
  bool modern = !values || dg_p_modern(&values->profile);
  bool ok = data && pixels &&
            wc_decode_v(d85, d7, modern, data, length, width, height, ink, pixels, &follow);
  int reg_x = ok ? (int16_t)dg_fdi_be16(data + 12) : 0, reg_y = ok ? (int16_t)dg_fdi_be16(data + 14) : 0;
  unsigned depth = ok ? dg_fdi_depth(data) : 0;
  bool rgb555 = ok && memcmp(data, "FDI2", 4);
  bool rich_text = ok && dg_fdi_rich_text(data);
  bool palette_brush = ok && dg_fdi_palette_brush(data);
  unsigned cover_l=0, cover_t=0, cover_r=0, cover_b=0;
  bool planned = ok && dg_image_coverage_hint_v(d85, data, length, ink, follow, &cover_l, &cover_t, &cover_r, &cover_b);
  free(data);
  if (!ok) {
#ifdef DIRECTOR64_DEV_LENIENT
    dev_print( "DEV invalid native image %s %ux%u ink %u length %u\n", asset, width, height, ink, length);
#endif
    free(pixels);
    if (data && pixels) {
      char message[160];
      snprintf(message,sizeof(message),"invalid native image: %.40s expected=%ux%u bytes=%u",asset,width,height,length);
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
  image->last = c->serial;
  image->reg_x = reg_x;
  image->reg_y = reg_y;
  if (planned) { image->cover_l=cover_l; image->cover_t=cover_t; image->cover_r=cover_r; image->cover_b=cover_b; }
  else wc_image_coverage(image);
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
  for (unsigned y = 0; y < image->height; y++) {
    int64_t py = (int64_t)y + (image->source_height ? image->source_y : 0);
    unsigned my = py >= 0 && py < height ? (unsigned)py : height - 1;
    // Preserve both original integer sampling stages: full-plane pixel to
    // authored member coordinate, then authored mask coordinate to texel.
    // Combining the divisions changes phase for nonintegral prescaling.
    int64_t ay = py * member->height / full_height - offset_y;
    if (trimmed && (ay < 0 || ay >= mask->height)) {
      for (unsigned x = 0; x < image->width; x++)
        image->pixels[(size_t)y * image->width + x] &= 0x00ffffffu;
      continue;
    }
    if (trimmed)
      my = (unsigned)(ay * height / mask->height);
    for (unsigned x = 0; x < image->width; x++) {
      int64_t px = (int64_t)x + (image->source_width ? image->source_x : 0);
      unsigned mx = px >= 0 && px < width ? (unsigned)px : width - 1;
      if (trimmed) {
        int64_t ax = px * member->width / full_width - offset_x;
        if (ax < 0 || ax >= mask->width) {
          image->pixels[(size_t)y * image->width + x] &= 0x00ffffffu;
          continue;
        }
        mx = (unsigned)(ax * width / mask->width);
      }
      uint32_t mask_pixel = mask_pixels[(size_t)my * width + mx];
      uint32_t *pixel = &image->pixels[(size_t)y * image->width + x];
      unsigned alpha = dg_mask_alpha_v(d85, mask_pixel, *pixel >> 24, image->follow_alpha);
      *pixel = (*pixel & 0x00ffffffu) | (uint32_t)alpha << 24;
    }
  }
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
