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
#include "buttons.h"
#include "compositor_cache.h"
#include "compositor_film.h"
#include "compositor_prefix.h"
#include "compositor_damage.h"

static uint32_t *target(wc_t *c) { return c->target ? c->target : c->pixels; }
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
static void evict(wc_t *c, wc_image_t *image) {
  c->image_bytes -= image->bytes;
  free(image->pixels);
  memset(image, 0, sizeof(*image));
  c->evictions++;
}
void wc_release(wc_t *c) {
  free(c->transition_previous); free(c->transition_next);
  c->transition_previous = c->transition_next = NULL;
  free(c->damage_items); free(c->damage_scratch);
  c->damage_items = c->damage_scratch = NULL;
  c->damage_item_count = c->damage_item_cap = c->damage_scratch_cap = 0;
  c->damage_valid = false;
  for (unsigned i=0;i<8;i++) { free(c->film_scratch[i]); c->film_scratch[i]=NULL; }
  c->target=NULL; c->film_depth=0;
  while (c->planes) plane_evict(c, c->planes);
  free(c->stage_snapshot.pixels);
  memset(&c->stage_snapshot, 0, sizeof(c->stage_snapshot));
  c->snapshot_member = 0;
  for (unsigned i = 0; i < WC_IMAGE_SLOTS; i++)
    if (c->images[i].pixels)
      evict(c, &c->images[i]);
  for (unsigned i = 0; i < WC_TEXT_SLOTS; i++) {
    free(c->texts[i].coverage);
    free(c->texts[i].runs);
    free(c->texts[i].rgba);
  }
  memset(c->texts, 0, sizeof(c->texts));
}
void wc_cache_enabled(wc_t *c, bool enabled) {
  c->cache_disabled = !enabled;
  c->damage_valid = false;
  while (c->planes) plane_evict(c, c->planes);
  // Preserve retained scene/fade history: a validation switch must not erase
  // the previous frame needed by palette transitions and trails.
  c->revision = UINT32_MAX;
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
  if (derived) plane_evict(c, derived);
  else evict(c, oldest);
  c->pressure_evictions++;
  return true;
}

#if defined(DIRECTOR64_WEBP) && DIRECTOR64_WEBP
#include "webp_image.h"
#endif
// An image asset's stored bytes, malloc'd: an image the importer packed as
// WebP ("D64W", webp_image.c) decodes back to exactly them. NULL when the
// asset is missing or damaged.
static uint8_t *read_image(wc_t *c, const char *asset, uint32_t *length) {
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
static void image_coverage(wc_image_t *image) {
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
    data = read_image(c, asset, &length);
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
    data = read_image(c, asset, &length);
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
  else image_coverage(image);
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
static bool mask_pair(const dg_runtime_t *d, const dg_member_t *member, const dg_member_t *mask) {
  return dg_mask_pair_v(dg_p_d85(&d->profile), member->name, mask->name,
                        (int)mask->width - (int)member->width,
                        (int)mask->height - (int)member->height);
}
static void apply_mask(wc_t *c, dg_runtime_t *d, const dg_member_t *member, const dg_member_t *mask,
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
  image_coverage(image);
}

typedef struct {
  char source[40], mask[40];
  unsigned width, height, source_width, source_height;
  int source_x, source_y;
  uint16_t member_width, member_height, mask_width, mask_height;
  int16_t member_x, member_y, mask_x, mask_y;
  bool follow_alpha;
} wc_mask_key_t;

static const wc_image_t *masked_image(wc_t *c, dg_runtime_t *d, const dg_member_t *member,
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
    const wc_image_t *cached = plane_find(c, 1, &key, sizeof(key));
    if (cached) return cached;
  }
  *temporary = *source;
  temporary->pixels = malloc((size_t)source->width * source->height * sizeof(*source->pixels));
  if (!temporary->pixels) { lv_fail(d->values, "mask image allocation"); return NULL; }
  memcpy(temporary->pixels, source->pixels,
         (size_t)source->width * source->height * sizeof(*source->pixels));
  apply_mask(c, d, member, mask, temporary);
  if (d->values->failed) return temporary;
  if (cacheable) {
    const wc_image_t *cached = plane_keep(c, 1, &key, sizeof(key), 0, temporary);
    if (cached) { temporary->pixels = NULL; return cached; }
  }
  return temporary;
}
static bool film_leaf_safe(void *context, dg_runtime_t *d,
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
    if (mask && mask->type == 1 && mask_pair(d, member, mask)) {
      if (dg_member_image(d, mask->id)) return false;
      source = masked_image(c, d, member, mask, source, &temporary);
      if (!source) return false;
    }
  }
  // These records are owned mutable cache entries, even when returned through
  // a const view. Coverage hints avoid the initial scan; qualify binary alpha
  // once if a native-film composition needs this stronger property.
  if (!source->coverage_scanned) image_coverage((wc_image_t *)source);
  bool safe = source->binary_coverage;
  free(temporary.pixels);
  return safe;
}
static void film_destination_bounds(const wc_t *c, int *l, int *t, int *r, int *b) {
  if (c->film_transform_count)
    dg_film_transform_bounds(c->film_transform, l, t, r, b);
  wc_clip_rect(c, l, t, r, b);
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

static inline void blend(uint32_t *d, uint32_t s, unsigned alpha) {
  *d = dg_rgba_blend(*d,s,alpha);
}
static void fill(wc_t *c, int l, int t, int r, int b, uint32_t color) {
  wc_clip_rect(c, &l, &t, &r, &b);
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
#ifdef _OPENMP
#define WC_PARALLEL_PIXELS 32768u
#define WC_PRAGMA(x) _Pragma(#x)
#define WC_PARALLEL_ROWS(area, reductions) \
  WC_PRAGMA(omp parallel for schedule(static) reductions if((area) >= WC_PARALLEL_PIXELS))
static inline uint64_t rect_area(int l, int t, int r, int b) {
  return r > l && b > t ? (uint64_t)(r - l) * (unsigned)(b - t) : 0;
}
#else
#define WC_PARALLEL_ROWS(area, reductions)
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
  if (plain) {
    // The common case: each column's source mapped once, rows and columns
    // outside the image's covered rectangle skipped, opaque pixels stored.
    unsigned columns[WC_MAX_WIDTH];
    int first = cr, last = cl;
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
    WC_PARALLEL_ROWS(first < last ? (uint64_t)(last - first) * (unsigned)(cb > ct ? cb - ct : 0) : 0,
                     reduction(+:scanned))
    for (int y = ct; y < cb; y++) {
      if (first >= last) continue;
      unsigned sy = (unsigned)(((int64_t)(y - t) * 2 + 1) * h / (span_y * 2));
      if (sy >= h)
        sy = h - 1;
      if ((int64_t)sy < (int64_t)source_y + image->cover_t ||
          (int64_t)sy >= (int64_t)source_y + image->cover_b)
        continue;
      sy -= (unsigned)source_y;
      scanned+=(unsigned)(last-first);
      uint32_t *row = &target(c)[(size_t)y * c->width];
      const uint32_t *source = &image->pixels[(size_t)sy * stride];
      for (int x = first; x < last; x++) {
        uint32_t pixel = source[columns[x]];
        unsigned coverage = image->coverage ? image->coverage[(size_t)sy * stride + columns[x]]
                            : image->force_opaque ? 255 : pixel >> 24;
        if (!coverage)
          continue;
        if (coverage == 255 && opacity >= 100)
          row[x] = pixel | 0xff000000u;
        else
          blend(&row[x], pixel & 0xffffffu, coverage * opacity / 100);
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
      float u = (float)(x - l + 0.5f) / span_x;
      unsigned sx = (unsigned)(u * w);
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
  if (axes)
    for (int x = cl; x < cr; x++) {
      unsigned sx = columns[x];
      if (sx == UINT_MAX) continue;
      if (sx >= w) sx = w - 1;
      columns[x] = (int64_t)sx < source_x || (int64_t)sx >= (int64_t)source_x + image->width
          ? UINT_MAX : sx - (unsigned)source_x;
    }
  uint32_t fore = modern ? opaque_rgb(s->value.flags & 16 ? s->value.fore_rgb : dg_stage_palette(d)[s->value.fore & 255]) : 0;
  uint32_t back = modern ? opaque_rgb(s->value.flags & 32 ? s->value.back_rgb : dg_stage_palette(d)[s->value.back & 255]) : 0;
  uint64_t mask_fast = 0, mask_fallback = 0, per_pixel_film = 0;
  WC_PARALLEL_ROWS(rect_area(cl, ct, cr, cb),
                   reduction(+:scanned,sampled,mask_fast,mask_fallback,per_pixel_film))
  for (int y = ct; y < cb; y++) {
    unsigned row_source = 0;
    if (mapped) {
      float v = (float)(y - t + 0.5f) / span_y;
      row_source = (unsigned)(v * h);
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
          if (modern) {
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
      unsigned coverage = image->coverage ? image->coverage[(size_t)sy * stride + sx]
                          : image->force_opaque ? 255 : pixel >> 24;
      if (!coverage) continue;
      if (modern) {
        if (ink == 36 && !image->rich_text) {
          uint32_t key = s->value.flags & 32 ? s->value.back_rgb
                            : dg_stage_palette(d)[s->value.back & 255];
          if (image->rgb555)
            key = five(key >> 19 & 31) << 16 | five(key >> 11 & 31) << 8 | five(key >> 3 & 31);
          if (image->depth == 1) {
            if (pixel & 0xffffffu) continue;
            uint32_t fore_key = s->value.flags & 16 ? s->value.fore_rgb
                                  : dg_stage_palette(d)[s->value.fore & 255];
            pixel = opaque_rgb(fore_key);
          } else if ((pixel & 0xffffffu) == (opaque_rgb(key) & 0xffffffu))
            continue;
        }
        // Full-stage Mask layers (Ghosts' rain) dominate D8.5 scenes.
        if (d85 && ink == 9 && opacity && (row[x] >> 24) == 255) {
          row[x] = dg_rgba_mask_ink(row[x], pixel, coverage, opacity, fore, back);
          mask_fast++;
          continue;
        }
        if (arithmetic_ink(ink) || (d85 && (controlled || ink == 9))) {
          if (d85 && ink == 9 && opacity && (row[x] >> 24) == 255)
            mask_fallback++;
          arithmetic(d85, &row[x], pixel, ink, coverage, opacity, fore, back);
          continue;
        }
      }
      if (!coverage)
        continue;
      blend(&row[x], pixel & 0xffffffu, coverage * opacity / 100);
    }
  }
  c->work.mask_ink_pixels += mask_fast;
  c->work.mask_ink_fallback_pixels += mask_fallback;
  c->work.per_pixel_film_pixels += per_pixel_film;
  bitmap_work(c,d,s,scanned,sampled,inverse,translated,translated_bounds);
}

static bool text_is_utf8(const char *text) {
  const unsigned char *s = (const unsigned char *)text;
  while (*s) {
    if (*s < 0x80) {
      s++;
      continue;
    }
    unsigned extra = (*s & 0xe0) == 0xc0 ? 1 : (*s & 0xf0) == 0xe0 ? 2
                   : (*s & 0xf8) == 0xf0 ? 3 : 0;
    if (!extra)
      return false;
    for (unsigned i = 1; i <= extra; i++)
      if ((s[i] & 0xc0) != 0x80)
        return false;
    s += extra + 1;
  }
  return true;
}
static uint32_t text_key(const char *text, int width, int height,
                         const wc_text_style_t *style) {
  uint32_t hash = 2166136261u;
  for (const unsigned char *p = (const unsigned char *)text; *p; p++)
    hash = (hash ^ *p) * 16777619u;
  hash = (hash ^ (uint32_t)width) * 16777619u;
  hash = (hash ^ (uint32_t)height) * 16777619u;
  if (style) {
    hash = (hash ^ style->font) * 16777619u;
    hash = (hash ^ style->size) * 16777619u;
    hash = (hash ^ style->align) * 16777619u;
    hash = (hash ^ (uint32_t)style->ascent) * 16777619u;
    hash = (hash ^ (uint32_t)style->line_height) * 16777619u;
    hash = (hash ^ style->face) * 16777619u;
  }
  return hash;
}
// Recovered text is UTF-8; legacy FileIO/key strings use Windows1252.
// Preserve its Euro/punctuation mappings rather than treating bytes80..9f as
// Latin1 controls when a selected CAR file contains those characters.
static const char *utf8_text(const char *text) {
  static char converted[8192];
  static const uint16_t western[32]={0x20ac,0x81,0x201a,0x192,0x201e,0x2026,0x2020,0x2021,
    0x2c6,0x2030,0x160,0x2039,0x152,0x8d,0x17d,0x8f,0x90,0x2018,0x2019,0x201c,
    0x201d,0x2022,0x2013,0x2014,0x2dc,0x2122,0x161,0x203a,0x153,0x9d,0x17e,0x178};
  if (text_is_utf8(text))return text;
  size_t at=0;
  for(const unsigned char *p=(const unsigned char *)text;*p && at+3<sizeof(converted);p++) {
    unsigned cp=*p>=0x80 && *p<0xa0?western[*p-0x80]:*p;
    if(cp<0x80)converted[at++]=(char)cp;
    else if(cp<0x800){converted[at++]=(char)(0xc0|cp>>6);converted[at++]=(char)(0x80|(cp&0x3f));}
    else {converted[at++]=(char)(0xe0|cp>>12);converted[at++]=(char)(0x80|(cp>>6&0x3f));converted[at++]=(char)(0x80|(cp&0x3f));}
  }
  converted[at]=0;return converted;
}
// Where the host set each character of a box (x, y, w, h per character).
enum { WC_LAYOUT_CHARS = 4096 };
static int16_t layout_boxes[WC_LAYOUT_CHARS * 4];
static int text_layout(wc_t *c, const char *text, int width, int height,
                       const wc_text_style_t *style) {
  if (!c->host.layout)
    return 0;
  int count = c->host.layout(c->host.ctx, text, width, height, style, layout_boxes,
                             WC_LAYOUT_CHARS);
  return count < 0 ? 0 : count;
}
static bool draw_text(wc_t *c, const char *text, const wc_text_style_t *style,
                      uint32_t color, unsigned alpha, int l, int t, int r, int b,
                      const wc_text_run_t *runs, unsigned run_count, int scroll) {
  int width = r - l, visible_height = b - t;
  if (scroll < 0) scroll = 0;
  if (scroll > 4096) return false;
  int height = visible_height + scroll;
  if (!text || !*text || width <= 0 || height <= 0) return true;
  if (!c->host.text || width > 4096 || height > 4096) return false;
  text = utf8_text(text);
  uint32_t key = text_key(text, width, height, style);
  for (unsigned i = 0; i < run_count; i++) key = (key ^ runs[i].offset) * 16777619u;
  key = (key ^ run_count) * 16777619u;
  wc_text_t *slot = NULL, *oldest = &c->texts[0];
  for (unsigned i = 0; i < WC_TEXT_SLOTS; i++) {
    wc_text_t *entry = &c->texts[i];
    if (entry->coverage && entry->key == key && entry->width == width &&
        entry->height == height) {
      slot = entry;
      break;
    }
    if (!entry->coverage || entry->last < oldest->last)
      oldest = entry;
  }
  if (!slot) {
    slot = oldest;
    free(slot->coverage);
    free(slot->runs);
    free(slot->rgba);slot->rgba=NULL;
    slot->runs = NULL;
    slot->coverage = calloc((size_t)width * height, 1);
    if (!slot->coverage || !c->host.text(c->host.ctx, text, width, height,
                                         style, slot->coverage)) {
      free(slot->coverage);
      slot->coverage = NULL;
      return false;
    }
    slot->key = key;
    slot->width = width;
    slot->height = height;
    // Colour runs: each character's box takes its run's colour.
    int count = run_count ? text_layout(c, text, width, height, style) : 0;
    if (count && (slot->runs = calloc((size_t)width * height, 1))) {
      unsigned run = 0;
      for (int i = 0; i < count; i++) {
        while (run + 1 < run_count && runs[run + 1].offset <= (uint32_t)i)
          run++;
        if (runs[run].offset > (uint32_t)i)
          continue;
        const int16_t *box = &layout_boxes[i * 4];
        for (int y = box[1] < 0 ? 0 : box[1]; y < box[1] + box[3] && y < height; y++)
          for (int x = box[0] < 0 ? 0 : box[0]; x < box[0] + box[2] && x < width; x++)
            slot->runs[y * width + x] = (uint8_t)(run + 1);
      }
    }
  }
  slot->last = c->serial;
  if (c->film_transform_count) {
    int cl=l, ct=t, cr=r, cb=b;
    film_destination_bounds(c, &cl, &ct, &cr, &cb);
    for (int y=ct; y<cb; y++) for (int x=cl; x<cr; x++) {
      float px,py;
      if (!dg_film_transform_point(c->film_transform,c->film_transform_count,
                                  x+0.5f,y+0.5f,&px,&py) ||
          px<l || py<t || px>=r || py>=b) continue;
      unsigned sx=(unsigned)(px-l), sy=(unsigned)(py-t)+scroll;
      unsigned coverage=slot->coverage[(size_t)sy*width+sx];
      unsigned run=slot->runs ? slot->runs[(size_t)sy*width+sx] : 0;
      if (coverage) blend(&target(c)[(size_t)y*c->width+(size_t)x],
          run && run<=run_count ? runs[run-1].rgb : color, coverage*alpha/255);
    }
    return true;
  }
  for (int y = 0; y < visible_height; y++) {
    if (t + y < c->clip_t || t + y >= c->clip_b)
      continue;
    for (int x = 0; x < width; x++) {
      if (l + x < c->clip_l || l + x >= c->clip_r)
        continue;
      unsigned coverage = slot->coverage[(y + scroll) * width + x];
      unsigned run = slot->runs ? slot->runs[(y + scroll) * width + x] : 0;
      if (coverage)
        blend(&target(c)[(size_t)(t + y) * c->width + (size_t)(l + x)],
              run && run <= run_count ? runs[run - 1].rgb : color, coverage * alpha / 255);
    }
  }
  return true;
}

static bool text_font_name(const char *a,const char *b) {
  size_t an=strlen(a),bn=strlen(b);
  while(an && (a[an-1]==' ' || a[an-1]=='*'))an--;
  while(bn && (b[bn-1]==' ' || b[bn-1]=='*'))bn--;
  if(an!=bn)return false;
  for(size_t i=0;i<an;i++)if(tolower((unsigned char)a[i])!=tolower((unsigned char)b[i]))return false;
  return true;
}
static const dg_text_style_t *text_font_style(dg_runtime_t *d,const char *name,unsigned size) {
  const dg_text_style_t *match=NULL;
  unsigned distance=UINT32_MAX;
  for(unsigned file=0;d && file<d->loaded_count;file++) {
    const dg_movie_t *movie=d->loaded[file];
    for(unsigned i=0;movie && i<movie->member_count;i++) {
      const dg_member_t *candidate=&movie->members[i];
      const dg_text_style_t *styles[]={candidate->text_style,candidate->text_insert_style};
      for(unsigned k=0;k<2;k++)if(styles[k] && styles[k]->font_id && styles[k]->font_name &&
          text_font_name(styles[k]->font_name,name)) {
        unsigned delta=styles[k]->size>size?styles[k]->size-size:size-styles[k]->size;
        if(delta<distance){match=styles[k];distance=delta;}
      }
    }
  }
  return match;
}
// The style a text member sets in: its authored one, or NULL for the
// builtin monospace font.
static const wc_text_style_t *member_text_style(dg_runtime_t *d, const dg_member_t *m,
                                                wc_text_style_t *authored, int *scroll) {
  *scroll = 0;
  if (!d || !dg_p_modern(&d->profile)) return NULL;
  const dg_text_style_t *st = m->text_style;
  const char *font = NULL;
  unsigned size = 0, align = 0, face = m->text_format_count ? m->text_formats[0].face : 0;
  for (unsigned j = 0; j < d->field_count; j++)
    if (d->field_members[j] == m->id) {
      *scroll = d->field_scroll[j];
      font = d->field_font_changed[j] ? d->field_fonts[j] : NULL;
      size = d->field_size_changed[j]?(d->field_sizes[j]?d->field_sizes[j]:12):0;
      align = d->field_align[j];
      if(d->field_face_changed[j])face=d->field_faces[j];
      else if(d->field_text_changed[j] && m->text_format_count)face=m->text_formats[m->text_format_count-1].face;
      if (d->field_text_changed[j] && m->text_insert_style)
        st = m->text_insert_style;
      break;
    }
  if (st || font || size || align || face) {
    *authored = st ? (wc_text_style_t){st->font_id, st->size, st->align, st->ascent, st->line_height, face}
                   : (wc_text_style_t){0, 12, 0, 12, 15, face};
    if (size) {
      unsigned old = authored->size ? authored->size : 12;
      authored->ascent = (authored->ascent * size + old / 2) / old;
      authored->line_height = (authored->line_height * size + old / 2) / old;
      authored->size = size;
    }
    if (align) authored->align = align - 1;
    for(unsigned j=0;j<d->field_count;j++)if(d->field_members[j]==m->id&&d->field_line_space[j]>0)
      authored->line_height=d->field_line_space[j];
    if (font && *font) {
      const dg_text_style_t *match=text_font_style(d,font,authored->size);
      // Original8.5 retains an unavailable requested .font while rendering its
      // Windows Arial fallback. Use that recovered face, never an unrelated
      // member's previous font or the host browser's implicit fallback.
      if(!match && dg_p_d85(&d->profile)) {
        match=text_font_style(d,"Arial",authored->size);
        if(match && d->platform.trace) {
          char note[160];snprintf(note,sizeof(note),"TEXT_FONT_FALLBACK requested=%s rendered=Arial",font);
          d->platform.trace(d->context,note);
        }
      }
      if (!match || !match->font_id) {
        char message[160];snprintf(message,sizeof(message),"requested text font is absent from the recovered font inventory: %s",font);
        lv_fail(d->values,message);authored->font=0;
      } else {
        unsigned base=match->size?match->size:12;
        authored->font=match->font_id;
        authored->ascent=(match->ascent*(int)authored->size+(int)base/2)/(int)base;
        authored->line_height=(match->line_height*(int)authored->size+(int)base/2)/(int)base;
      }
    }
    return authored;
  }
  return NULL;
}
// Whole-field style mutations retain the other initial character styles.
// Replacing the text adopts its insertion style and no longer uses the old
// character ranges. Hosts receive the same normalized styles for images,
// stage rendering and character geometry.
static const dg_text_format_t *member_text_formats_base(dg_runtime_t *d,const dg_member_t *m,
                          const char *text,const wc_text_style_t *base,unsigned *count) {
  const dg_text_format_t *live=dg_text_formats(d,m->id,count);if(live)return live;
  *count=m->text_format_count;
  static dg_text_format_t changed[4096];
  if(!m->text_formats || !m->text_format_count || m->text_format_count>4096 ||
      !m->text || !text || strcmp(m->text,text))return NULL;
  for(unsigned j=0;j<d->field_count;j++)if(d->field_members[j]==m->id) {
    if(d->field_text_changed[j])return NULL;
    lv_t color=d->values->roots[DG_FIELD_COLOR_ROOT+j];
    if(!d->field_font_changed[j] && !d->field_size_changed[j] && !d->field_align[j] &&
        !d->field_face_changed[j] && lv_type(color)==LV_VOID)return m->text_formats;
    memcpy(changed,m->text_formats,m->text_format_count*sizeof(*changed));
    for(unsigned i=0;i<m->text_format_count;i++) {
      dg_text_format_t *f=&changed[i];unsigned old=f->size?f->size:12;
      if(d->field_size_changed[j]) {
        f->size=d->field_sizes[j];unsigned effective=f->size?f->size:12;
        f->ascent=(int16_t)((f->ascent*(int)effective+(int)old/2)/(int)old);
        f->line_height=(int16_t)((f->line_height*(int)effective+(int)old/2)/(int)old);
      }
      if(d->field_font_changed[j] && base) {
        unsigned n=base->size?base->size:12;f->font=(uint8_t)base->font;
        unsigned effective=f->size?f->size:12;
        f->ascent=(int16_t)((base->ascent*(int)effective+(int)n/2)/(int)n);
        f->line_height=(int16_t)((base->line_height*(int)effective+(int)n/2)/(int)n);
      }
      if(d->field_align[j])f->align=d->field_align[j]-1;
      if(d->field_face_changed[j])f->face=d->field_faces[j];
      if(lv_type(color)!=LV_VOID) {
        unsigned n=(unsigned)lv_integer(d->values,color);
        f->rgb=lv_type(color)==LV_COLOR || n>255?n:dg_stage_palette(d)[n];
      }
    }
    return changed;
  }
  return m->text_formats;
}
static const dg_text_format_t *member_text_formats(dg_runtime_t *d,const dg_member_t *m,
                          const char *text,const wc_text_style_t *base,unsigned *count) {
  const dg_text_format_t *formats=member_text_formats_base(d,m,text,base,count);
  if (dg_p_cap_text_box(&d->profile)) {
    dg_text_box_settings_t box;
    unsigned flags=m->text_box_present?DG_TEXT_CLASSIC_FIELD:0;
    if(dg_text_box_settings(d,m->id,&box) && !box.wrap)flags|=DG_TEXT_NO_WRAP;
    if(flags && !formats && base && base->font) {
      static dg_text_format_t single;
      const dg_text_style_t *source=m->text_insert_style?m->text_insert_style:m->text_style;
      uint32_t rgb=source?source->color:0;
      for(unsigned i=0;i<d->field_count;i++)if(d->field_members[i]==m->id) {
        lv_t color=d->values->roots[DG_FIELD_COLOR_ROOT+i];
        if(lv_type(color)!=LV_VOID) {
          unsigned n=(unsigned)lv_integer(d->values,color);const uint32_t *palette=dg_stage_palette(d);
          rgb=lv_type(color)==LV_COLOR||n>255||!palette?n:palette[n];
        }
        break;
      }
      single=(dg_text_format_t){.font=(uint8_t)base->font,.size=(uint8_t)base->size,
        .align=(uint8_t)base->align,.face=(uint8_t)base->face,.ascent=(int16_t)base->ascent,
        .line_height=(int16_t)base->line_height,.rgb=rgb};
      formats=&single;*count=1;
    }
    if(flags && formats && *count<=4096) {
      static dg_text_format_t adjusted[4096];memcpy(adjusted,formats,*count*sizeof(*adjusted));
      for(unsigned i=0;i<*count;i++)adjusted[i].layout_flags|=(uint16_t)flags;
      return adjusted;
    }
  }
  return formats;
}
static int member_layout(wc_t *c,dg_runtime_t *d,const dg_member_t *m,const char *text,
                         int width,int height,const wc_text_style_t *style) {
  unsigned format_count=0;const dg_text_format_t *formats=member_text_formats(d,m,text,style,&format_count);
  if(!formats)return text_layout(c,utf8_text(text),width,height,style);
  if(!c->host.rich_layout){lv_fail(d->values,"formatted text layout service unavailable");return 0;}
  int n=c->host.rich_layout(c->host.ctx,utf8_text(text),width,height,formats,format_count,
                           layout_boxes,WC_LAYOUT_CHARS);
  return n<0?0:n>WC_LAYOUT_CHARS?WC_LAYOUT_CHARS:n;
}
static void text_box_plane(wc_t *c, int l, int t, int r, int b, uint32_t rgb,
                           unsigned alpha) {
  int cl = l, ct = t, cr = r, cb = b;
  film_destination_bounds(c, &cl, &ct, &cr, &cb);
  for (int y = ct; y < cb; y++)
    for (int x = cl; x < cr; x++) {
      float px = x + 0.5f, py = y + 0.5f;
      if (c->film_transform_count &&
          !dg_film_transform_point(c->film_transform, c->film_transform_count,
                                   px, py, &px, &py))
        continue;
      if (px >= l && px < r && py >= t && py < b)
        blend(&target(c)[(size_t)y * c->width + (size_t)x], rgb, alpha);
    }
}
static void draw_text_box(wc_t *c, dg_runtime_t *d, const dg_member_t *m,
                          unsigned ink, unsigned alpha, int l, int t, int r,
                          int b) {
  dg_text_box_settings_t box;
  if (!dg_text_box_settings(d, m->id, &box) || !box.present)
    return;
  // The original field's rect/pageHeight measure its text area, independent
  // of chrome. Horizontal gutters surround it; vertical gutter is shared
  // above/below. The border and positive shadow lie outside that area.
  int gl = (int)box.margin, gt = (int)box.margin / 2, gb = (int)box.margin - gt,
      n = (int)box.border, s = (int)box.shadow;
  int left = l - gl - n, top = t - gt - n, right = r + gl + n,
      bottom = b + gb + n;
  if (s)
    text_box_plane(c, left + s, top + s, right + s, bottom + s, 0, alpha);
  if (ink == 0 || ink == 32 || box.bg_rgb != 0xffffff)
    text_box_plane(c, left, top, right, bottom,
                   opaque_rgb(box.bg_rgb) & 0xffffff, alpha);
  if (n) {
    text_box_plane(c, left, top, right, top + n, 0, alpha);
    text_box_plane(c, left, bottom - n, right, bottom, 0, alpha);
    text_box_plane(c, left, top + n, left + n, bottom - n, 0, alpha);
    text_box_plane(c, right - n, top + n, right, bottom - n, 0, alpha);
  }
}
static bool draw_formatted_text(wc_t *c, const char *text,
                                const dg_text_format_t *formats, unsigned count,
                                unsigned alpha, int l, int t, int r, int b,
                                int scroll) {
  int width=r-l,visible=b-t;if(scroll<0)scroll=0;
  if(!text || !*text || width<=0 || visible<=0)return true;
  if(!c->host.rich_text || width>4096 || visible>4096-scroll)return false;
  int height=visible+scroll;const char *utf8=utf8_text(text);
  uint32_t key=text_key(utf8,width,height,NULL)^0x52494348u;
  for(unsigned i=0;i<count;i++) {
    const dg_text_format_t *f=&formats[i];
    const uint32_t parts[]={f->offset,f->rgb,f->font,f->size,f->face,f->align,(uint16_t)f->ascent,(uint16_t)f->line_height,(uint16_t)f->char_spacing,f->layout_flags};
    for(unsigned k=0;k<10;k++)key=(key^parts[k])*16777619u;
  }
  wc_text_t *slot=NULL,*oldest=&c->texts[0];
  for(unsigned i=0;i<WC_TEXT_SLOTS;i++) {
    wc_text_t *e=&c->texts[i];if(e->rgba && e->key==key && e->width==width && e->height==height){slot=e;break;}
    if((!e->coverage&&!e->rgba) || e->last<oldest->last)oldest=e;
  }
  if(!slot) {
    slot=oldest;free(slot->coverage);free(slot->runs);free(slot->rgba);
    slot->coverage=NULL;slot->runs=NULL;slot->rgba=calloc((size_t)width*height,sizeof(*slot->rgba));
    if(!slot->rgba || !c->host.rich_text(c->host.ctx,utf8,width,height,formats,count,slot->rgba)) {
      free(slot->rgba);slot->rgba=NULL;return false;
    }
    slot->key=key;slot->width=width;slot->height=height;
  }
  slot->last=c->serial;
  int cl=l,ct=t,cr=r,cb=b;
  film_destination_bounds(c,&cl,&ct,&cr,&cb);
  for(int y=ct;y<cb;y++)for(int x=cl;x<cr;x++) {
    float px=x+0.5f,py=y+0.5f;
    if(c->film_transform_count && !dg_film_transform_point(c->film_transform,c->film_transform_count,px,py,&px,&py))continue;
    if(px<l||px>=r||py<t||py>=b)continue;
    uint32_t p=slot->rgba[(size_t)((int)(py-t)+scroll)*width+(int)(px-l)];
    if(p>>24)blend(&target(c)[(size_t)y*c->width+(size_t)x],p&0xffffffu,(p>>24)*alpha/255);
  }
  return true;
}
static void selection_plane(wc_t *c,int l,int t,int r,int b,unsigned alpha) {
  int cl=l,ct=t,cr=r,cb=b;
  film_destination_bounds(c,&cl,&ct,&cr,&cb);
  for(int y=ct;y<cb;y++)for(int x=cl;x<cr;x++) {
    float px=x+.5f,py=y+.5f;
    if(c->film_transform_count&&!dg_film_transform_point(c->film_transform,c->film_transform_count,px,py,&px,&py))continue;
    if(px>=l&&px<r&&py>=t&&py<b) {
      uint32_t *pixel=&target(c)[(size_t)y*c->width+(size_t)x];
      blend(pixel,(*pixel^0xffffffu)&0xffffffu,alpha);
    }
  }
}
static void draw_text_selection(wc_t *c,dg_runtime_t *d,const dg_member_t *m,
 const char *text,const wc_text_style_t *style,int scroll,unsigned alpha,int l,int t,int r,int b) {
  if(d->hilite_member!=m->id||d->hilite_start>=d->hilite_end||!text||r<=l||b<=t)return;
  if(scroll<0)scroll=0;
  if(scroll>4096||b-t>4096-scroll)return;
  int count=member_layout(c,d,m,text,r-l,b-t+scroll,style);
  unsigned end=d->hilite_end<(unsigned)count?d->hilite_end:(unsigned)count;
  struct {int l,t,r,b;} rows[WC_LAYOUT_CHARS];unsigned used=0;
  for(unsigned i=d->hilite_start;i<end;i++) {
    const int16_t *box=&layout_boxes[i*4];if(box[3]<=0)continue;
    int left=box[0],right=box[0]+box[2];
    if(right<left){int swap=left;left=right;right=swap;}
    if(right==left)right++;
    if(used&&rows[used-1].t==box[1]) {
      if(left<rows[used-1].l)rows[used-1].l=left;
      if(right>rows[used-1].r)rows[used-1].r=right;
      if(box[1]+box[3]>rows[used-1].b)rows[used-1].b=box[1]+box[3];
    } else {rows[used].l=left;rows[used].t=box[1];rows[used].r=right;rows[used++].b=box[1]+box[3];}
  }
  // A selected paragraph separator extends that row through the field's
  // right edge, as the authored dropdown's line range requests.
  unsigned unit=0;
  for(const unsigned char *p=(const unsigned char *)utf8_text(text);*p&&unit<end;) {
    unsigned char lead=*p++;unsigned units=lead>=0xf0?2:1;
    if((lead=='\r'||lead=='\n')&&unit>=d->hilite_start&&unit>0) {
      int previous=(int)unit-1;while(previous>=0&&layout_boxes[previous*4+3]<=0)previous--;
      if(previous>=0)for(unsigned j=0;j<used;j++)if(rows[j].t==layout_boxes[previous*4+1])rows[j].r=r-l;
    }
    while((*p&0xc0)==0x80)p++;
    unit+=units;
  }
  for(unsigned i=0;i<used;i++) {
    int left=l+rows[i].l,top=t+rows[i].t-scroll,right=l+rows[i].r,bottom=t+rows[i].b-scroll;
    if(left<l)left=l;
    if(top<t)top=t;
    if(right>r)right=r;
    if(bottom>b)bottom=b;
    if(right>left&&bottom>top)selection_plane(c,left,top,right,bottom,alpha);
  }
}
// Portable native controls. Their geometry and state are source/runtime data;
// these pixels do not claim parity with a particular Windows theme.
static void draw_native_button(wc_t *c,dg_runtime_t *d,const dg_member_t *m,
 unsigned alpha,int l,int t,int r,int b) {
  unsigned kind=dg_button_kind(m);bool selected=dg_button_hilite(d,m->id);
  int width=r-l,height=b-t;if(width<=0||height<=0)return;
  int side=height<13?height:13,mark_top=(height-side)/2;
  int cl=l,ct=t,cr=r,cb=b;
  film_destination_bounds(c,&cl,&ct,&cr,&cb);
  for(int y=ct;y<cb;y++)for(int x=cl;x<cr;x++) {
    float px=x+.5f,py=y+.5f;
    if(c->film_transform_count&&!dg_film_transform_point(c->film_transform,c->film_transform_count,px,py,&px,&py))continue;
    if(px<l||px>=r||py<t||py>=b)continue;
    int u=(int)(px-l),v=(int)(py-t);uint32_t color=0;bool paint=true;
    if(kind==DG_BUTTON_PUSH) {
      color=selected?0xa0a0a0:0xc0c0c0;
      if(!u||!v||u==width-1||v==height-1)color=0;
      else if(u==1||v==1)color=selected?0x606060:0xffffff;
      else if(u==width-2||v==height-2)color=selected?0xffffff:0x606060;
    } else if(u>=side||v<mark_top||v>=mark_top+side)paint=false;
    else {
      v-=mark_top;color=0xffffff;
      if(kind==DG_BUTTON_CHECK) {
        if(!u||!v||u==side-1||v==side-1)color=0;
        else if(selected) {
          int a=u*13/side,z=v*13/side;
          if((a>=2&&a<=5&&abs(z-(a+3))<=1)||(a>=5&&a<=10&&abs(z-(13-a))<=1))color=0;
        }
      } else {
        float center=side*.5f,dx=u+.5f-center,dy=v+.5f-center;
        float distance=dx*dx+dy*dy,radius=side*.5f;
        if(distance>radius*radius)paint=false;
        else if(distance>=(radius-1)*(radius-1)||
                (selected&&distance<=radius*radius*.20f))color=0;
      }
    }
    if(paint)blend(&target(c)[(size_t)y*c->width+(size_t)x],color,alpha);
  }
  const char *text=m->text;uint32_t label_color=m->text_style?m->text_style->color:0;
  for(unsigned i=0;i<d->field_count;i++)if(d->field_members[i]==m->id) {
    text=lv_cstr(d->values,d->values->roots[DG_FIELD_TEXT_ROOT+i]);
    lv_t color=d->values->roots[DG_FIELD_COLOR_ROOT+i];
    if(lv_type(color)!=LV_VOID) {
      unsigned n=(unsigned)lv_integer(d->values,color);const uint32_t *palette=dg_stage_palette(d);
      label_color=lv_type(color)==LV_COLOR||n>255||!palette?n:palette[n];
    }
  }
  if(!text||!*text)return;
  wc_text_style_t authored;int scroll;
  const wc_text_style_t *style=member_text_style(d,m,&authored,&scroll);
  if(d->values->failed)return;
  int left=kind==DG_BUTTON_PUSH?l+2:l+side+4;
  int pitch=style&&style->line_height>0?style->line_height:13;
  int top=t+(height>pitch?(height-pitch)/2:0),right=r-(kind==DG_BUTTON_PUSH?2:0);
  if(style){authored=*style;authored.align=kind==DG_BUTTON_PUSH?1:0;style=&authored;}
  if(kind==DG_BUTTON_PUSH&&selected){left++;top++;right++;}
  if(right>left&&!draw_text(c,text,style,label_color,alpha,left,top,right,b,NULL,0,0))
    lv_fail(d->values,"native button label rasterization failed");
}
static const dg_text_extra_t *member_color_runs(dg_runtime_t *d, const dg_member_t *m,
                                                const char *text) {
  if (!m->text || strcmp(text, m->text)) return NULL;
  for (unsigned j = 0; j < d->field_count; j++)
    if (d->field_members[j] == m->id && (d->field_text_changed[j] ||
        lv_type(d->values->roots[DG_FIELD_COLOR_ROOT + j]) != LV_VOID)) return NULL;
  return dg_text_extra(d, m->id);
}
// The character at (x, y) of a text member set in a width x height box, as
// the host laid it out: 0-based in Unicode characters, -1 for none.
int wc_text_char_at(wc_t *c, dg_runtime_t *d, const dg_member_t *m, const char *text, int width, int height,
                    int x, int y) {
  if (!m || !text || !*text || width <= 0 || height <= 0)
    return -1;
  wc_text_style_t authored;
  int scroll;
  const wc_text_style_t *style = member_text_style(d, m, &authored, &scroll);
  text = utf8_text(text);
  if (scroll < 0) scroll = 0;
  if (scroll > 4096 || height > 4096 - scroll) return -1;
  y += scroll;
  int count = dg_p_modern(&d->profile)
      ? member_layout(c,d,m,text,width,height+scroll,style)
      : text_layout(c,text,width,height+scroll,style);
  for (int i = 0; i < count; i++) {
    const int16_t *box = &layout_boxes[i * 4];
    int left=box[0],right=box[0]+box[2];
    if(right<left){int swap=left;left=right;right=swap;}
    if(right==left)right++;
    if (x >= left && x < right && y >= box[1] && y < box[1] + box[3])
      return i;
  }
  return -1;
}
bool wc_text_position(wc_t *c,dg_runtime_t *d,const dg_member_t *m,const char *text,
                        int width,int position,int *x,int *y) {
  if(!m || !text || width<1 || width>4096 || !c->host.layout)return false;
  wc_text_style_t authored;int scroll;
  const wc_text_style_t *style=member_text_style(d,m,&authored,&scroll);
  if(d->values->failed)return false;
  const char *utf8=utf8_text(text);
  int count = dg_p_modern(&d->profile)
      ? member_layout(c,d,m,text,width,4096,style)
      : text_layout(c,utf8,width,4096,style);
  if(*utf8 && !count)return false;
  int index=position>0?position-1:0;
  if(index<count && layout_boxes[index*4+3]>0) {
    *x=layout_boxes[index*4];*y=layout_boxes[index*4+1]+layout_boxes[index*4+3]-1;return true;
  }
  // A caret at/past the final character remains at its final line end.
  // Newline records have no glyph box, so find the preceding visible cell.
  int previous=index<count?index-1:count-1;
  for(;previous>=0;previous--)if(layout_boxes[previous*4+3]>0) {
    *x=layout_boxes[previous*4]+layout_boxes[previous*4+2];*y=layout_boxes[previous*4+1]+layout_boxes[previous*4+3]-1;return true;
  }
  *x=style && style->align==1?width/2:style && style->align==2?width:0;
  *y=style && style->line_height>0?style->line_height-1:12;return true;
}
int wc_text_height(wc_t *c,dg_runtime_t *d,const dg_member_t *m,const char *text,int width) {
  if(!m || !text || width<0 || width>4096 || !c->host.layout)return -1;
  wc_text_style_t authored;int scroll;
  const wc_text_style_t *style=member_text_style(d,m,&authored,&scroll);
  if(d->values->failed)return -1;
  int line=style && style->line_height>0?style->line_height:13;
  if(!width || m->text_box_present) {
    int16_t probe[8]={0};int n=0;
    unsigned count=0;const dg_text_format_t *formats=member_text_formats(d,m,text,style,&count);
    if(formats&&count&&c->host.rich_layout) {
      dg_text_format_t first=formats[0];first.offset=0;
      n=c->host.rich_layout(c->host.ctx,"\nX",4096,4096,&first,1,probe,2);
    } else if(c->host.layout) {
      n=c->host.layout(c->host.ctx,"\nX",4096,4096,style,probe,2);
    }
    if(n==2&&probe[5]>0)line=probe[5];
    if(!width)return line>0&&line<=4096?line:-1;
  }
  const char *utf8=utf8_text(text);
  int count=member_layout(c,d,m,text,width,4096,style),height=line;
  for(int i=0;i<count;i++) {
    const int16_t *box=&layout_boxes[i*4];
    int bottom=box[1]+(m->text_box_present?line:box[3]);
    if(bottom>height)height=bottom;
  }
  size_t end=strlen(utf8);
  while(end && (utf8[end-1]=='\r' || utf8[end-1]=='\n')) {
    char last=utf8[--end];
    if(last=='\n' && end && utf8[end-1]=='\r')end--;
    height+=line;
  }
  return height<=4096?height:-1;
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
bool wc_read_image(wc_t *c, dg_runtime_t *d, uint32_t member, dg_pixel_image_t *out) {
  memset(out, 0, sizeof(*out));
  const dg_member_t *m = member ? dg_member(d, member) : NULL;
  unsigned width = m ? m->width : 800, height = m ? m->height : 600;
  if(m && dg_p_cap_text_box(&d->profile))dg_text_dimensions(d,m->id,false,&width,&height);
  if ((member && !m) || !width || !height || width > 4096 || height > 4096)
    return false;
  uint32_t *pixels = malloc((size_t)width * height * sizeof(*pixels));
  if (!pixels) return false;
  *out = (dg_pixel_image_t){.width = width, .height = height, .depth = 32,
      .pixels = pixels, .use_alpha = true};
  if (!member) {
    wc_render(c, d, 0, 0, false, c->externals);
    for (unsigned y = 0; y < height; y++)
      for (unsigned x = 0; x < width; x++)
        pixels[(size_t)y * width + x] = c->scene[
            (size_t)(y * c->height / height) * c->width + x * c->width / width];
    return !d->values->failed;
  }
  if (m->type == 1 || m->type == 5 || m->type == 12) {
    unsigned sw, sh;
    sw = m->width; sh = m->height;
    const wc_image_t *image = wc_image(c, d->values, m->asset, sw, sh, 8);
    if (image) {
      for (unsigned y = 0; y < height; y++)
        for (unsigned x = 0; x < width; x++)
          pixels[(size_t)y * width + x] = image->pixels[
              (size_t)(y * image->height / height) * image->width + x * image->width / width];
      out->depth = image->depth ? image->depth : 32;
      return true;
    }
  } else if (m->type == 3 || m->type == 7) {
    uint8_t *coverage = calloc((size_t)width * height, 1);
    const char *text = m->text;
    for (unsigned j = 0; j < d->field_count; j++)
      if (d->field_members[j] == member)
        text = lv_cstr(d->values, d->values->roots[DG_FIELD_TEXT_ROOT + j]);
    wc_text_style_t authored;
    int scroll;
    const wc_text_style_t *style = member_text_style(d, m, &authored, &scroll);
    if (dg_p_modern(&d->profile)) {
      unsigned format_count=0;const dg_text_format_t *formats=member_text_formats(d,m,text,style,&format_count);
      if(formats) {
        bool rich_ok=c->host.rich_text && c->host.rich_text(c->host.ctx,utf8_text(text),width,height,
            formats,format_count,pixels);
        free(coverage);if(rich_ok)return true;
        free(pixels);memset(out,0,sizeof(*out));
        lv_fail(d->values,"formatted text rasterization service unavailable or failed");return false;
      }
    }
    bool ok = !d->values->failed && coverage && c->host.text && text &&
        c->host.text(c->host.ctx, utf8_text(text), (int)width, (int)height, style, coverage);
    if (ok) {
      uint32_t rgb = m->text_style ? m->text_style->color : 0;
      for (unsigned j = 0; j < d->field_count; j++)
        if (d->field_members[j] == member) {
          if (d->field_text_changed[j] && m->text_insert_style) rgb = m->text_insert_style->color;
          lv_t value = d->values->roots[DG_FIELD_COLOR_ROOT + j];
          if (lv_type(value) != LV_VOID) {
            unsigned n = (unsigned)lv_integer(d->values, value);
            rgb = lv_type(value) == LV_COLOR || n > 255 ? n : dg_stage_palette(d)[n];
          }
        }
      uint32_t color = opaque_rgb(rgb) & 0xffffffu;
      for (size_t i = 0; i < (size_t)width * height; i++)
        pixels[i] = coverage[i] ? color | (uint32_t)coverage[i] << 24 : 0x00ffffffu;
      if (dg_p_d85(&d->profile)) {
        const dg_text_extra_t *extra = member_color_runs(d, m, text);
        if (extra && extra->run_count) {
          int count = text_layout(c, utf8_text(text), width, height, style);
          unsigned run = 0;
          for (int i = 0; i < count; i++) {
            while (run + 1 < extra->run_count && extra->runs[run + 1].offset <= (unsigned)i) run++;
            if (extra->runs[run].offset > (unsigned)i) continue;
            uint32_t run_rgb = opaque_rgb(extra->runs[run].rgb) & 0xffffffu;
            const int16_t *box = &layout_boxes[i * 4];
            for (int y = box[1] < 0 ? 0 : box[1]; y < box[1] + box[3] && y < (int)height; y++)
              for (int x = box[0] < 0 ? 0 : box[0]; x < box[0] + box[2] && x < (int)width; x++) {
                size_t p = (size_t)y * width + x;
                if (coverage[p]) pixels[p] = run_rgb | (uint32_t)coverage[p] << 24;
              }
          }
        }
      }
    }
    free(coverage);
    if (ok) return true;
  }
  free(pixels);
  memset(out, 0, sizeof(*out));
  return false;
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
    if(!draw_text(c, wrapped, &style, color & 0xffffffu, opacity * 255 / 100, l, t, r, b,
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
  uint32_t *saved = malloc(stage_bytes);
  if (!plane || !saved) { free(plane); free(saved); lv_fail(d->values, "Flash field framebuffer allocation"); return; }
  memcpy(saved, target(c), stage_bytes);
  unsigned transforms=c->film_transform_count;
  int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
  c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
  c->film_transform_count=0;
  dg_member_t local_member = *member;
  local_member.width = (uint16_t)layout.width; local_member.height = (uint16_t)layout.height;
  dg_sprite_t local_sprite = {.value = {.width = layout.width, .height = layout.height,
      .type = 16, .blend = 100}, .visible = true, .stretch = true, .custom_quad = true,
      .quad = {0, 0, (float)layout.width, 0, (float)layout.width, (float)layout.height, 0, (float)layout.height}};
  for (unsigned top = 0; top < height && !d->values->failed; top += c->height)
    for (unsigned left = 0; left < width && !d->values->failed; left += c->width) {
      memset(target(c), 0, stage_bytes);
      draw_flash_overlays(c, d, parent, &local_sprite, &local_member,
          -((int)left), -((int)top), layer->name, true);
      unsigned rows = height - top < c->height ? height - top : c->height;
      unsigned columns = width - left < c->width ? width - left : c->width;
      for (unsigned y = 0; y < rows; y++)
        memcpy(plane + (size_t)(top + y) * width + left,
               target(c) + (size_t)y * c->width, columns * sizeof(*plane));
    }
  memcpy(target(c), saved, stage_bytes); free(saved);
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
  uint32_t *saved=malloc(stage_bytes);
  if(!saved){free(out->pixels);out->pixels=NULL;lv_fail(d->values,"Flash text stage preservation allocation");return false;}
  memcpy(saved,target(c),stage_bytes);
  unsigned transforms=c->film_transform_count;
  int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
  c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
  c->film_transform_count=0;
  dg_member_t member=*view.member;member.width=effective.width;member.height=effective.height;
  member.flash_fields=&effective;member.flash_field_count=1;
  dg_sprite_t sprite={.value={.type=16,.width=effective.width,.height=effective.height,.blend=100},
    .visible=true,.stretch=true,.custom_quad=true,
    .quad={0,0,effective.width,0,effective.width,effective.height,0,effective.height}};
  for(unsigned y=0;y<height&&!d->values->failed;y+=c->height)
    for(unsigned x=0;x<width&&!d->values->failed;x+=c->width) {
      memset(target(c),0,stage_bytes);
      draw_flash_overlays(c,d,DG_SPRITES,&sprite,&member,-((int)x),-((int)y),NULL,true);
      unsigned rows=height-y<c->height?height-y:c->height,cols=width-x<c->width?width-x:c->width;
      for(unsigned row=0;row<rows;row++)memcpy(out->pixels+(size_t)(y+row)*width+x,target(c)+(size_t)row*c->width,cols*4);
    }
  memcpy(target(c),saved,stage_bytes);free(saved);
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
  static uint32_t frame[1024 * 768];
  unsigned w = 0, h = 0;
  if (!c->host.video_frame ||
      !c->host.video_frame(c->host.ctx, owner, sprite, frame, sizeof(frame) / sizeof(*frame), &w, &h) ||
      !w || !h || (size_t)w * h > sizeof(frame) / sizeof(*frame))
    return;
  float quad[8];
  dg_sprite_quad(owner,s,quad);
  for (unsigned at = 0; at < 8; at += 2) { quad[at] += ox; quad[at + 1] += oy; }
  int cl = l, ct = t, cr = r, cb = b;
  if (dg_p_d10(&owner->profile))
    film_destination_bounds(c, &cl, &ct, &cr, &cb);
  else
    wc_clip_rect(c, &cl, &ct, &cr, &cb);
  for (int y = ct; y < cb; y++) {
    for (int x = cl; x < cr; x++) {
      float u,v;
      float px=x+0.5f,py=y+0.5f;
      if (c->film_transform_count &&
          !dg_film_transform_point(c->film_transform,c->film_transform_count,
                                   px,py,&px,&py)) continue;
      if (!dg_quad_uv(quad,px,py,&u,&v)) continue;
      if (s->flip_h) u = 1 - u;
      if (s->flip_v) v = 1 - v;
      unsigned sx = (unsigned)(u*w), sy = (unsigned)(v*h);
      if (sx >= w) sx = w-1;
      if (sy >= h) sy = h-1;
      blend(&target(c)[(size_t)y * c->width + (size_t)x], frame[(size_t)sy * w + sx] & 0xffffffu,
            255 * opacity / 100);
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
  uint32_t *saved = malloc(stage_bytes);
  if (!plane || !saved) {
    free(plane); free(saved); lv_fail(d->values, "transformed text allocation"); return;
  }
  memcpy(saved, target(c), stage_bytes);
  flat.value.x -= left; flat.value.y -= top;
  unsigned transforms=c->film_transform_count;
  int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
  c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
  c->film_transform_count=0;
  for (unsigned y = 0; y < height && !d->values->failed; y += c->height)
    for (unsigned x = 0; x < width && !d->values->failed; x += c->width) {
      memset(target(c), 0, stage_bytes);
      draw_sprite(c,d,channel,&flat,-((int)x),-((int)y));
      unsigned rows = height - y < c->height ? height - y : c->height;
      unsigned columns = width - x < c->width ? width - x : c->width;
      for (unsigned row = 0; row < rows; row++)
        memcpy(plane + (size_t)(y + row) * width + x, target(c) + (size_t)row * c->width,
               columns * sizeof(*plane));
    }
  memcpy(target(c), saved, stage_bytes); free(saved);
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
      draw_bitmap(c,d,s,&image,l,t,r,b,s->value.ink,opacity,ox,oy);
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
         !dg_film_isolated_safe(d,i,m,frame,film_leaf_safe,c,0))) {
      if (!values->failed) draw_film_direct(c,d,i,s,m,frame,ox,oy);
      free(driven_layers); return;
    }
    wc_film_key_t key=film_key(d,i,film_source,m,frame);
    const wc_image_t *cached=key.valid ? plane_find(c,2,key.data,key.count) : NULL;
    if (cached) {
      draw_bitmap(c,d,s,cached,l,t,r,b,s->value.ink,opacity,ox,oy);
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
      draw_bitmap(c, d, s, cached ? cached : &image, l, t, r, b, s->value.ink, opacity, ox, oy);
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
    memcpy(plane, target(c), stage_bytes);
    dg_runtime_t *child = dg_linked_begin(d, i);
    if (!child) {
      free(plane);
      lv_fail(values, "linked movie runtime unavailable");
      return;
    }
    unsigned transforms=c->film_transform_count;
    int prev_cl=c->clip_l,prev_ct=c->clip_t,prev_cr=c->clip_r,prev_cb=c->clip_b;
    c->clip_l=0;c->clip_t=0;c->clip_r=(int)c->width;c->clip_b=(int)c->height;
    c->film_transform_count=0;
    draw_scene(c, child, -m->linked_left, -m->linked_top, false);
    c->film_transform_count=transforms;
    c->clip_l=prev_cl;c->clip_t=prev_ct;c->clip_r=prev_cr;c->clip_b=prev_cb;
    dg_linked_end(d);
    // The temporary plane now keeps the child while the parent's stage
    // returns to the live framebuffer. Shared decoded assets stay cached.
    for (size_t p = 0; p < (size_t)c->width * c->height; p++) {
      uint32_t pixel = target(c)[p]; target(c)[p] = plane[p]; plane[p] = pixel;
    }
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
    image_coverage(&image);
    if (image.force_opaque) {
      image.cover_l = image.cover_t = 0;
      image.cover_r = image.width; image.cover_b = image.height;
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
    draw_bitmap(c, d, s, &image, l, t, r, b, s->value.ink, opacity, ox, oy);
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
    if (modern && ink == 36 && m->type != 12) decode_ink = 0;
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
    draw_bitmap(c, d, s, image, l, t, r, b, ink, opacity, ox, oy);
    if (d10) {
      free(masked.pixels);
      draw_flash_overlays(c, d, i, s, m, ox, oy, NULL, false);
    }
  } else if (modern && m && dg_button_kind(m)) {
    draw_native_button(c,d,m,opacity*255/100,l,t,r,b);
  } else if (m && (m->type == 3 || m->type == 7)) {
    if (dg_p_cap_text_box(&d->profile))
      draw_text_box(c,d,m,s->value.ink&63u,opacity*255/100,l,t,r,b);
    const char *text = m->text;
    uint32_t color = indexed_color(d, s->value.fore);
    wc_text_style_t authored;
    int scroll;
    const wc_text_style_t *style = member_text_style(d, m, &authored, &scroll);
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
      const dg_text_extra_t *extra = member_color_runs(d, m, text);
      if (extra)
        for (; run_count < extra->run_count && run_count < 254; run_count++)
          runs[run_count] = (wc_text_run_t){extra->runs[run_count].offset,
                                            opaque_rgb(extra->runs[run_count].rgb) & 0xffffffu};
    }
    unsigned format_count = 0;
    const dg_text_format_t *formats = modern ? member_text_formats(d,m,text,style,&format_count) : NULL;
    if (formats) {
      if(!draw_formatted_text(c,text,formats,format_count,opacity*255/100,l,t,r,b,scroll))
        lv_fail(d->values,"formatted text rasterization service unavailable or failed");
    } else if(!draw_text(c, text, style, color & 0xffffffu, opacity * 255 / 100, l, t, r, b, runs, run_count, scroll))
      lv_fail(d->values,"text rasterization failed: font, allocation or dimensions");
    if (modern)
      draw_text_selection(c,d,m,text,style,scroll,opacity*255/100,l,t,r,b);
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
    if (!transformed && !tile && pattern <= 1 && (!d10 || !c->film_transform_count)) {
      if (!dg_shape_ink_visible_v(d85, true, s->value.ink, opacity, foreground, background)) return;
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
            if (modern) {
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
  if (d10 && retained && !ox && !oy && !c->target)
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

// ---- Pointer ----

static bool native_cursor_plane(wc_t *, lv_runtime_t *, const dg_member_t *, uint16_t [256]);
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
  uint8_t *data = m ? read_image(c, m->asset, &length) : NULL;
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
    uint8_t *data=read_image(c,asset,&length);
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
static void draw_cursor(wc_t *c, dg_runtime_t *d, dg_cursor_t cursor,
                        int pointer_x, int pointer_y) {
  if (!cursor.image && cursor.resource == 200)
    return; // Director's hidden cursor.
  if (!cursor.image && cursor.resource >= 0 && cursor.resource < 32 &&
      (d->profile.source_cursor_mask & (UINT32_C(1) << (unsigned)cursor.resource))) {
    const wc_resource_cursor_t *source=wc_source_cursor(c,d->values,(unsigned)cursor.resource);
    if (!source) return;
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
  if (c->drawn)
    memcpy(snapshot->pixels, c->scene, stage_bytes);
  else
    memset(snapshot->pixels, 255, stage_bytes);
  for (size_t i = 0; i < (size_t)c->width * c->height; i++)
    snapshot->pixels[i] |= 0xff000000u;
  c->snapshot_member = member;
}

#include "compositor_transitions.h"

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
    } else if(c->drawn && c->owner==d)memcpy(c->transition_previous,c->scene,stage_bytes);
    else memset(c->transition_previous,255,stage_bytes);
    c->transition_serial=d->transition_serial;
  }
  uint32_t background = modern ? d->stage_color : 0;
  if (d5) {
    externals = externals * 31 + (d->ticks < d->alert_until);
    externals = externals * 31 + d->native_dialog;
  }
  bool same_scene = !c->cache_disabled && c->drawn && c->owner == d && c->movie == d->movie &&
      c->revision == d->visual_revision && c->background == background &&
      c->externals == externals;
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
  if (same_scene || (c->transition_next && !transition_new && d->transition_active)) {
    memcpy(target(c), c->scene, stage_bytes);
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
      if (snap_ok && !c->damage_disabled && c->damage_valid && c->drawn &&
          c->owner == d && c->movie == d->movie && c->background == background &&
          c->externals == externals && pal_same &&
          damage_diff(c, c->damage_items, c->damage_item_count,
                      c->damage_scratch, cur_count, rects, &rect_count)) {
        memcpy(target(c), c->scene, stage_bytes);
        uint64_t area = 0;
        for (unsigned r = 0; r < rect_count && !d->values->failed; r++) {
          c->clip_l = rects[r].l;
          c->clip_t = rects[r].t;
          c->clip_r = rects[r].r;
          c->clip_b = rects[r].b;
          draw_scene(c, d, 0, 0, true);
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
        if(!draw_text(c, d->alert_text, NULL, 0, 255, 64, 201, 574, 281, NULL, 0, 0))
          lv_fail(d->values,"alert text rasterization failed");
      }
      memcpy(c->scene, target(c), stage_bytes);
    }
  }
  if(transition_new && c->transition_previous) {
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
    if(d->transition_active)transition_compose(c,d);
    else {
      // The score may already have moved on after the final reveal tick.
      free(c->transition_previous);free(c->transition_next);
      c->transition_previous=c->transition_next=NULL;
    }
  }
  c->transition_tick=d->ticks;
  if (pointer_shown && !d->values->failed)
    draw_cursor(c, d, cursor, pointer_x, pointer_y);
  c->drawn = true;
  c->owner = d;
  c->movie = d->movie;
  c->revision = d->visual_revision;
  c->cursor = cursor;
  c->pointer_x = pointer_x;
  c->pointer_y = pointer_y;
  c->pointer_shown = pointer_shown;
  c->background = background;
  c->externals = externals;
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

// ---- The probe state's cursor (platforms/native/image.c) ----

static bool native_cursor_plane(wc_t *c, lv_runtime_t *v, const dg_member_t *m,
                                uint16_t out[256]) {
  if (!m || !m->asset || !*m->asset) {
    lv_fail(v, "native cursor bitmap missing");
    return false;
  }
  uint32_t length;
  uint8_t *data = read_image(c, m->asset, &length);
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
