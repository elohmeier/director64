// Imaging Lingo uses owned surfaces rather than member-ID aliases. Consulted
// ScummVM 41ac2b31847622d0662d22c03fe6979e3b43cfbc (clean): its keyword tables
// list these services but it does not implement them. API contracts follow the
// Macromedia Director MX 2004 Scripting Reference, Image methods/properties.
// All raster algorithms here are original implementations.
#include "director_internal.h"
#include "ink.h"
#include "palette.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
struct dg_imaging { dg_image_entry_t *head; uint32_t serial; };
static dg_runtime_t *imaging_host(const dg_runtime_t *d) {
  while (d->linked_parent || d->window_parent)
    d = d->linked_parent ? d->linked_parent : d->window_parent;
  return (dg_runtime_t *)d;
}
static dg_imaging_t *imaging_store(const dg_runtime_t *d) { return imaging_host(d)->imaging; }
static size_t imaging_bytes(const dg_runtime_t *d) {
  size_t used = 0;
  dg_imaging_t *store = imaging_store(d);
  for (const dg_image_entry_t *p = store ? store->head : NULL; p; p = p->next)
    used += (size_t)p->image.width * p->image.height * (sizeof(uint32_t) + (p->matte ? 1 : 0)) +
            (size_t)p->vertex_count * 2 * sizeof(double) +
            (p->handles ? (size_t)p->vertex_count * (4 * sizeof(double) + 1) : 0);
  return used;
}

void dg_images_dispose(dg_runtime_t *d) {
  dg_imaging_t *store = imaging_store(d);
  if (!store) return;
  if (d->linked_parent || d->window_parent) {
    // A shared global may retain an image after its creating child is removed.
    // Detach stage/member bindings; ordinary handle collection owns its pixels.
    for (dg_image_entry_t *p = store->head; p; p = p->next)
      if (p->owner == d) { p->owner = NULL; p->member = 0; p->stage = false; }
    return;
  }
  dg_image_entry_t *p = store->head;
  while (p) { dg_image_entry_t *next = p->next; free(p->image.pixels); free(p->matte); free(p->vertices); free(p->handles); free(p->handle_flags); free(p); p = next; }
  free(d->imaging);
  d->imaging = NULL;
}
dg_image_entry_t *dg_imaging_member(const dg_runtime_t *d, uint32_t member) {
  for (dg_image_entry_t *p = imaging_store(d) ? imaging_store(d)->head : NULL; p; p = p->next)
    if (p->owner == d && p->member == member && member) return p;
  return NULL;
}
const dg_pixel_image_t *dg_member_image(const dg_runtime_t *d, uint32_t member) {
  dg_image_entry_t *p = dg_imaging_member(d, member);
  return p && p->changed ? &p->image : NULL;
}
// The projector derives a matte from white pixels connected to the outer
// edge when a mutable bitmap disables alpha. Interior white remains opaque.
// Cache once until pixels/useAlpha change; both rendering and hits share it.
const uint8_t *dg_image_matte(dg_runtime_t *d, const dg_pixel_image_t *image) {
  dg_image_entry_t *p = imaging_store(d) ? imaging_store(d)->head : NULL;
  while (p && &p->image != image) p = p->next;
  if (!p || !image->width || !image->height) return NULL;
  if (p->matte) return p->matte;
  size_t count = (size_t)image->width * image->height;
  if (count * 5 + imaging_bytes(d) > 64u * 1024u * 1024u) {
    lv_fail(d->values, "image matte memory budget exhausted"); return NULL;
  }
  uint8_t *matte = malloc(count);
  uint32_t *queue = malloc(count * sizeof(uint32_t));
  if (!matte || !queue) {
    free(matte); free(queue); lv_fail(d->values, "image matte allocation failed"); return NULL;
  }
  memset(matte, 255, count);
  size_t head = 0, tail = 0;
  for (unsigned y = 0; y < image->height; y++) for (unsigned x = 0; x < image->width; x++) {
    if (x && y && x + 1 < image->width && y + 1 < image->height) continue;
    size_t at = (size_t)y * image->width + x;
    if ((image->pixels[at] & 0xffffffu) == 0xffffffu) { matte[at] = 0; queue[tail++] = (uint32_t)at; }
  }
  while (head < tail) {
    size_t at = queue[head++];
    unsigned x = at % image->width, y = at / image->width;
    size_t neighbor[4] = {x ? at-1 : at, x+1 < image->width ? at+1 : at,
      y ? at-image->width : at, y+1 < image->height ? at+image->width : at};
    for (unsigned i = 0; i < 4; i++) {
      size_t n = neighbor[i];
      if (matte[n] && (image->pixels[n] & 0xffffffu) == 0xffffffu) { matte[n] = 0; queue[tail++] = (uint32_t)n; }
    }
  }
  free(queue); p->matte = matte; return matte;
}
const dg_pixel_image_t *dg_stage_image(const dg_runtime_t *d) {
  for (dg_image_entry_t *p = imaging_store(d) ? imaging_store(d)->head : NULL; p; p = p->next)
    if (p->owner == d && p->stage && p->changed && p->revision == d->visual_revision) return &p->image;
  return NULL;
}
static void imaging_collect(dg_runtime_t *d) {
  dg_imaging_t *store = imaging_store(d);
  if (!store) return;
  dg_image_entry_t **link = &store->head;
  while (*link) {
    dg_image_entry_t *p = *link;
    // Native expressions keep untabled operands until the step boundary.
    // Member storage survives even when no script currently holds its image.
    if (!p->member && !(p->stage && p->owner && p->revision == p->owner->visual_revision) &&
        p->step != d->values->steps &&
        !lv_has_reference(d->values, LV_IMAGE, (int32_t)p->id)) {
      *link = p->next;
      free(p->image.pixels); free(p->matte); free(p->vertices); free(p->handles); free(p->handle_flags); free(p);
    } else link = &p->next;
  }
}
dg_image_entry_t *dg_imaging_new(dg_runtime_t *d, int w, int h, unsigned depth) {
  if (w < 0 || h < 0 || w > 65535 || h > 65535 ||
      (uint64_t)(unsigned)w * (unsigned)h > 16u * 1024u * 1024u) {
    lv_fail(d->values, "invalid image dimensions"); return NULL;
  }
  if (depth != 1 && depth != 2 && depth != 4 && depth != 8 && depth != 16 && depth != 32) {
    lv_fail(d->values, "invalid image depth"); return NULL;
  }
  imaging_collect(d);
  size_t used = imaging_bytes(d);
  // Bound host allocations too: overcommit must not turn malformed dimensions
  // or a runaway imaging loop into an operating-system OOM kill.
  if ((uint64_t)(unsigned)w * (unsigned)h * 4 + used > 64u * 1024u * 1024u) {
    lv_fail(d->values, "image memory budget exhausted"); return NULL;
  }
  dg_runtime_t *host = imaging_host(d);
  if (!host->imaging) host->imaging = calloc(1, sizeof(*host->imaging));
  dg_imaging_t *store = host->imaging;
  dg_image_entry_t *p = store ? calloc(1, sizeof(*p)) : NULL;
  if (!p) { lv_fail(d->values, "image allocation failed"); return NULL; }
  size_t count = (size_t)w * (unsigned)h;
  p->image.pixels = count ? malloc(count * sizeof(uint32_t)) : NULL;
  if (count && !p->image.pixels) {
    free(p); lv_fail(d->values, "image pixel allocation failed"); return NULL;
  }
  for (size_t i = 0; i < count; i++) p->image.pixels[i] = UINT32_MAX;
  p->image.reg_x = w / 2; p->image.reg_y = h / 2;
  p->image.width = (unsigned)w; p->image.height = (unsigned)h; p->image.depth = depth;
  p->id = 0x80000000u | ++store->serial;
  p->owner = d;
  p->step = d->values->steps;
  p->next = store->head; store->head = p;
  return p;
}
static lv_t imaging_value(const dg_image_entry_t *p) {
  return p ? lv_make(LV_IMAGE, (int32_t)p->id) : (lv_t)0;
}
dg_image_entry_t *dg_imaging_read(dg_runtime_t *d, uint32_t member) {
  dg_image_entry_t *p = dg_imaging_member(d, member);
  if (!member) {
    for (dg_image_entry_t *stage = imaging_store(d) ? imaging_store(d)->head : NULL; stage; stage = stage->next)
      if (stage->owner == d && stage->stage && stage->revision == d->visual_revision) { stage->step = d->values->steps; return stage; }
  }
  const dg_member_t *m = member ? dg_member(d, member) : NULL;
  if (p && (p->changed || !m || (m->type != 3 && m->type != 7) || p->revision == d->visual_revision)) {
    p->step = d->values->steps; return p;
  }
  dg_pixel_image_t image = {0};
  if (!d->platform.read_image || !d->platform.read_image(d->context, member, &image)) {
    free(image.pixels);
    lv_fail(d->values, "image pixels unavailable from platform"); return NULL;
  }
  if ((image.width && image.height && !image.pixels) || image.width > 65535 || image.height > 65535) {
    free(image.pixels); lv_fail(d->values, "invalid platform image"); return NULL;
  }
  imaging_collect(d);
  size_t previous = p ? (size_t)p->image.width * p->image.height * 4 : 0;
  if ((uint64_t)image.width * image.height * 4 + imaging_bytes(d) - previous > 64u * 1024u * 1024u) {
    free(image.pixels); lv_fail(d->values, "image memory budget exhausted"); return NULL;
  }
  if (!p) p = dg_imaging_new(d, 0, 0, image.depth ? image.depth : 32);
  if (!p) { free(image.pixels); return NULL; }
  free(p->image.pixels); free(p->matte); p->matte = NULL; p->image = image;
  p->image.reg_x = m ? m->reg_x : (int)image.width / 2;
  p->image.reg_y = m ? m->reg_y : (int)image.height / 2;
  if (!p->image.depth) p->image.depth = 32;
  p->member = member; p->stage = member == 0; p->revision = d->visual_revision; p->step = d->values->steps;
  return p;
}
static dg_image_entry_t *imaging_resolve(dg_runtime_t *d, lv_t value) {
  if (lv_type(value) == LV_MEMBER) return dg_imaging_read(d, (uint32_t)lv_id(value));
  if (lv_type(value) != LV_IMAGE) { lv_fail(d->values, "expected image object"); return NULL; }
  uint32_t id = (uint32_t)lv_id(value);
  for (dg_image_entry_t *p = imaging_store(d) ? imaging_store(d)->head : NULL; p; p = p->next)
    if (p->id == id) { p->step = d->values->steps; return p; }
  // Compatibility with image references created by hand-written native clients.
  if (!(id & 0x80000000u)) return dg_imaging_read(d, id);
  lv_fail(d->values, "expired image object"); return NULL;
}
dg_image_entry_t *dg_imaging_copy(dg_runtime_t *d, dg_image_entry_t *source,
                                     int l, int t, int r, int b) {
  if (!source) return NULL;
  dg_image_entry_t *copy = dg_imaging_new(d, r > l ? r - l : 0, b > t ? b - t : 0,
                                      source->image.depth);
  if (!copy) return NULL;
  copy->image.use_alpha = source->image.use_alpha;
  copy->image.grayscale = source->image.grayscale;
  for (unsigned y = 0; y < copy->image.height; y++)
    for (unsigned x = 0; x < copy->image.width; x++) {
      int sx = l + (int)x, sy = t + (int)y;
      if (sx >= 0 && sy >= 0 && (unsigned)sx < source->image.width && (unsigned)sy < source->image.height)
        copy->image.pixels[(size_t)y * copy->image.width + x] =
            source->image.pixels[(size_t)sy * source->image.width + (unsigned)sx];
    }
  return copy;
}
void dg_imaging_changed(dg_runtime_t *d, dg_image_entry_t *p) {
  free(p->matte); p->matte = NULL;
  p->changed = true;
  if (p->owner) d = p->owner;
  d->mouse_hit_valid = false;
  if (p->stage) { d->visual_revision++; p->revision = d->visual_revision; }
  if (p->member) {
    d->visual_revision++;
    for (unsigned i = 1; i < DG_SPRITES; i++)
      if (d->sprites[i].value.member == p->member) dg_sprite_changed(d, i);
  }
  if (p->member || p->stage)
    for (dg_runtime_t *host = d->linked_parent; host; host = host->linked_parent) {
      host->visual_revision++;
      host->mouse_hit_valid = false;
    }
}
static uint32_t imaging_rgb(dg_runtime_t *d, lv_t color) {
  uint32_t c;
  if (lv_type(color) == LV_COLOR) c = (uint32_t)lv_id(color);
  else {
    int n = lv_integer(d->values, color);
    c = d->movie && dg_stage_palette(d) && n >= 0 && n <= 255
            ? dg_stage_palette(d)[n] : (uint32_t)n;
  }
  return 0xff000000u | (c >> 16 & 255u) | (c & 0xff00u) | (c & 255u) << 16;
}
static unsigned imaging_gray(uint32_t pixel) {
  return ((pixel & 255u) * 77u + (pixel >> 8 & 255u) * 150u + (pixel >> 16 & 255u) * 29u) >> 8;
}
static uint32_t imaging_quantize(const dg_pixel_image_t *im, uint32_t pixel) {
  if (im->grayscale || im->depth == 1) {
    unsigned gray = imaging_gray(pixel);
    if (im->depth < 8) {
      unsigned levels = (1u << im->depth) - 1;
      gray = ((gray * levels + 127) / 255) * 255 / levels;
    }
    return (pixel & 0xff000000u) | gray * 0x010101u;
  }
  if (im->depth == 16) {
    uint32_t result = pixel & 0xff000000u;
    for (unsigned shift = 0; shift < 24; shift += 8) {
      unsigned c = pixel >> shift & 255u;
      c >>= 3; result |= ((c << 3) | (c >> 2)) << shift;
    }
    return result;
  }
  return pixel;
}
static lv_t imaging_option(dg_runtime_t *d, lv_t options, const char *name) {
  return lv_type(options) == LV_PROPLIST ? lv_get(d->values, NULL, name, options) : (lv_t)0;
}
static bool imaging_rect(dg_runtime_t *d, lv_t v, int rect[4]) {
  if (lv_type(v) != LV_LIST || lv_count(d->values, v) != 4 ||
      lv_type(lv_at(d->values, v, 1)) == LV_LIST) {
    lv_fail(d->values, "expected image rectangle"); return false;
  }
  for (unsigned i = 0; i < 4; i++) rect[i] = lv_integer(d->values, lv_at(d->values, v, i + 1));
  for (unsigned i = 0; i < 4; i++)
    if (rect[i] < -65535 || rect[i] > 65535) { lv_fail(d->values, "image coordinate range"); return false; }
  return true;
}
static void imaging_put(dg_image_entry_t *p, int x, int y, uint32_t pixel) {
  if (x >= 0 && y >= 0 && (unsigned)x < p->image.width && (unsigned)y < p->image.height)
    p->image.pixels[(size_t)y * p->image.width + (unsigned)x] = imaging_quantize(&p->image, pixel);
}
// Live vector polygons & cubic Bezier paths use retained source style, not
// recolored or stretched raster artwork. Compound/gradient descriptors remain
// explicit errors when an authored script attempts to edit them.
static bool imaging_vector_get(dg_runtime_t *d, uint32_t member, lv_t *out) {
  const dg_member_t *m = dg_member(d, member);
  if (!m || m->source_xtra != 2) return false;
  dg_image_entry_t *live = dg_imaging_member(d, member);
  const dg_vector_shape_t *v = m->vector_shape;
  const double *points = live && live->vertices ? live->vertices : v ? v->vertices : NULL;
  const double *handles = live && live->vertices ? live->handles : v ? v->handles : NULL;
  const uint8_t *hflags = live && live->vertices ? live->handle_flags : v ? v->handle_flags : NULL;
  unsigned count = live && live->vertices ? live->vertex_count : v ? v->vertex_count : 0;
  if (!points) { lv_fail(d->values, "vector vertexList requires retained polygon metadata"); return true; }
  lv_t vertices[1024];
  for (unsigned i = 0; i < count; i++) {
    lv_t pairs[6];
    unsigned n = 0;
    pairs[n++] = lv_symbol(d->values, "vertex");
    pairs[n++] = lv_point(d->values, points[i*2], points[i*2+1]);
    if (handles && hflags && (hflags[i] & 1)) {
      pairs[n++] = lv_symbol(d->values, "handle1");
      pairs[n++] = lv_point(d->values, handles[i*4], handles[i*4+1]);
    }
    if (handles && hflags && (hflags[i] & 2)) {
      pairs[n++] = lv_symbol(d->values, "handle2");
      pairs[n++] = lv_point(d->values, handles[i*4+2], handles[i*4+3]);
    }
    vertices[i] = lv_list(d->values, n, pairs, true);
  }
  *out = lv_list(d->values, count, vertices, false);
  return true;
}
static bool imaging_polygon_inside(const double *points, unsigned count, double x, double y) {
  bool inside = false;
  for (unsigned i = 0, j = count - 1; i < count; j = i++) {
    double xi = points[i*2], yi = points[i*2+1], xj = points[j*2], yj = points[j*2+1];
    if ((yi > y) != (yj > y) && x < xi + (y-yi) * (xj-xi) / (yj-yi)) inside = !inside;
  }
  return inside;
}
static bool imaging_polygon_stroke(const double *points, unsigned count, bool closed,
                                    double radius, double x, double y) {
  if (radius <= 0) return false;
  for (unsigned i = 0; i < count - (closed ? 0 : 1); i++) {
    unsigned j = (i + 1) % count;
    double ax = points[i*2], ay = points[i*2+1], dx = points[j*2]-ax, dy = points[j*2+1]-ay;
    double length = dx*dx + dy*dy;
    double along = length ? ((x-ax)*dx + (y-ay)*dy) / length : 0;
    if (along < 0) along = 0;
    if (along > 1) along = 1;
    double ex = x-ax-along*dx, ey = y-ay-along*dy;
    if (ex*ex + ey*ey <= radius*radius) return true;
  }
  return false;
}
static double *imaging_vector_flatten(const double *points, const double *handles,
                                      const uint8_t *hflags, unsigned count,
                                      bool closed, unsigned *out_count) {
  if (!handles || !hflags) { *out_count = count; return NULL; }
  bool any_curve = false;
  unsigned segs = closed ? count : count - 1;
  for (unsigned i = 0; i < segs; i++) {
    unsigned j = (i + 1) % count;
    if (((hflags[i] & 1) && (handles[i*4] != 0 || handles[i*4+1] != 0)) ||
        ((hflags[j] & 2) && (handles[j*4+2] != 0 || handles[j*4+3] != 0))) {
      any_curve = true;
      break;
    }
  }
  if (!any_curve) { *out_count = count; return NULL; }
  enum { STEPS = 16 };
  unsigned cap = segs * STEPS + 1;
  double *flat = malloc((size_t)cap * 2 * sizeof(*flat));
  if (!flat) { *out_count = 0; return NULL; }
  unsigned n = 0;
  for (unsigned i = 0; i < segs; i++) {
    unsigned j = (i + 1) % count;
    double x0 = points[i*2], y0 = points[i*2+1];
    double x3 = points[j*2], y3 = points[j*2+1];
    bool curved = ((hflags[i] & 1) && (handles[i*4] != 0 || handles[i*4+1] != 0)) ||
                  ((hflags[j] & 2) && (handles[j*4+2] != 0 || handles[j*4+3] != 0));
    if (!curved) {
      flat[n*2] = x0; flat[n*2+1] = y0; n++;
    } else {
      double x1 = x0 + ((hflags[i] & 1) ? handles[i*4] : 0.0);
      double y1 = y0 + ((hflags[i] & 1) ? handles[i*4+1] : 0.0);
      double x2 = x3 + ((hflags[j] & 2) ? handles[j*4+2] : 0.0);
      double y2 = y3 + ((hflags[j] & 2) ? handles[j*4+3] : 0.0);
      for (unsigned s = 0; s < STEPS; s++) {
        double t = (double)s / (double)STEPS;
        double u = 1.0 - t;
        double b0 = u * u * u, b1 = 3.0 * u * u * t, b2 = 3.0 * u * t * t, b3 = t * t * t;
        flat[n*2] = b0*x0 + b1*x1 + b2*x2 + b3*x3;
        flat[n*2+1] = b0*y0 + b1*y1 + b2*y2 + b3*y3;
        n++;
      }
    }
  }
  if (!closed) {
    flat[n*2] = points[(count-1)*2];
    flat[n*2+1] = points[(count-1)*2+1];
    n++;
  }
  *out_count = n;
  return flat;
}
static bool imaging_vector_render(dg_runtime_t *d,uint32_t member,double *points,
 double *handles,uint8_t *hflags,unsigned count,uint32_t stroke_rgb,uint32_t fill_rgb) {
  const dg_member_t *mem = dg_member(d, member);
  const dg_vector_shape_t *v = mem->vector_shape;
  dg_image_entry_t *old = dg_imaging_member(d, member);
  unsigned rcount = count;
  double *flat = imaging_vector_flatten(points, handles, hflags, count, v->closed, &rcount);
  if (rcount == 0) {
    free(points); free(handles); free(hflags);
    lv_fail(d->values, "vector curve allocation failed");
    return true;
  }
  const double *rpts = flat ? flat : points;
  double l=rpts[0],r=l,t=rpts[1],b=t;
  for(unsigned i=1;i<rcount;i++){l=fmin(l,rpts[i*2]);r=fmax(r,rpts[i*2]);t=fmin(t,rpts[i*2+1]);b=fmax(b,rpts[i*2+1]);}
  // Original8.5.1r104 reserves a full stroke width of exterior padding,
  // although the centered stroke itself extends by half that width.
  double pad = v->stroke_width;
  int left = (int)floor(l-pad), top = (int)floor(t-pad);
  int right = (int)ceil(r+pad), bottom = (int)ceil(b+pad);
  if ((uint64_t)(right-left) * (unsigned)(bottom-top) * 4 +
      imaging_bytes(d) + (size_t)count * 2 * sizeof(*points) > 64u * 1024u * 1024u) {
    free(flat); free(points); free(handles); free(hflags);
    lv_fail(d->values, "vector image memory budget exhausted"); return true;
  }
  dg_image_entry_t *p = dg_imaging_new(d, right-left, bottom-top, 32);
  if (!p) { free(flat); free(points); free(handles); free(hflags); return true; }
  p->image.use_alpha = true;
  if (v->fixed_reg_point) {
    p->image.reg_x = old ? old->image.reg_x : mem->reg_x;
    p->image.reg_y = old ? old->image.reg_y : mem->reg_y;
  } else {
    p->image.reg_x = (right-left)/2; p->image.reg_y = (bottom-top)/2;
  }
  p->vertices = points; p->handles = handles; p->handle_flags = hflags; p->vertex_count = count;
  p->vector_stroke=stroke_rgb;p->vector_fill=fill_rgb;p->vector_colored=true;
  uint32_t fill = imaging_rgb(d, lv_make(LV_COLOR, fill_rgb));
  uint32_t stroke = imaging_rgb(d, lv_make(LV_COLOR, stroke_rgb));
  // Four subpixels in each dimension preserve edge coverage for extractAlpha
  // and the subsequent copyPixels/setAlpha chain used by imaging puzzles.
  for (unsigned y = 0; y < p->image.height; y++) for (unsigned x = 0; x < p->image.width; x++) {
    unsigned sums[4] = {0};
    for (unsigned sy = 0; sy < 4; sy++) for (unsigned sx = 0; sx < 4; sx++) {
      double px = (double)left+x+(sx+.5)/4, py = (double)top+y+(sy+.5)/4;
      bool edge = imaging_polygon_stroke(rpts,rcount,v->closed,v->stroke_width/2,px,py);
      bool inside = v->filled && imaging_polygon_inside(rpts,rcount,px,py);
      if (!edge && !inside) continue;
      uint32_t pixel = edge ? stroke : fill;
      sums[3]++;
      for (unsigned k = 0; k < 3; k++) sums[k] += (pixel >> (k*8)) & 255u;
    }
    uint32_t pixel = 0xffffffu;
    if (sums[3]) {
      pixel = ((sums[3]*255+8)/16) << 24;
      for (unsigned k = 0; k < 3; k++) pixel |= ((sums[k]+sums[3]/2)/sums[3]) << (k*8);
    }
    p->image.pixels[(size_t)y*p->image.width+x] = pixel;
  }
  free(flat);
  if (old) old->member = 0;
  p->member = member;
  dg_imaging_changed(d,p);
  return true;
}
static bool imaging_parse_point(dg_runtime_t *d, lv_t point, double *ox, double *oy) {
  if (lv_type(point) != LV_LIST || lv_count(d->values, point) != 2) return false;
  double x = lv_number(d->values, lv_at(d->values, point, 1));
  double y = lv_number(d->values, lv_at(d->values, point, 2));
  if (!isfinite(x) || !isfinite(y) || fabs(x) > 65535 || fabs(y) > 65535) return false;
  *ox = x; *oy = y;
  return true;
}
static bool imaging_vector_set(dg_runtime_t *d, uint32_t member, lv_t value) {
  const dg_member_t *m = dg_member(d, member);
  if (!m || m->source_xtra != 2) { lv_fail(d->values, "vertexList requires a vector shape member"); return true; }
  const dg_vector_shape_t *v = m->vector_shape;
  if (!v) { lv_fail(d->values, "vector vertexList edit requires retained polygon metadata"); return true; }
  unsigned raw_count = lv_count(d->values, value);
  if (lv_type(value) != LV_LIST || raw_count < 1 || raw_count > 1024) {
    lv_fail(d->values, "invalid vector vertexList"); return true;
  }
  double *points = malloc((size_t)raw_count * 2 * sizeof(*points));
  double *handles = calloc((size_t)raw_count * 4, sizeof(*handles));
  uint8_t *hflags = calloc((size_t)raw_count, sizeof(*hflags));
  if (!points || !handles || !hflags) {
    free(points); free(handles); free(hflags);
    lv_fail(d->values, "vector vertex allocation failed"); return true;
  }
  bool any_handles = false;
  unsigned count = 0;
  for (unsigned i = 0; i < raw_count; i++) {
    lv_t vertex = lv_at(d->values, value, i+1);
    if (lv_type(vertex) == LV_LIST && lv_count(d->values, vertex) == 1 &&
        dg_eq(lv_cstr(d->values, lv_at(d->values, vertex, 1)), "newcurve"))
      continue;
    unsigned props = lv_type(vertex) == LV_PROPLIST ? lv_count(d->values, vertex) : 0;
    if (props < 1 || props > 3) {
      free(points); free(handles); free(hflags);
      lv_fail(d->values, "invalid vector vertex entry"); return true;
    }
    lv_t point = imaging_option(d, vertex, "vertex");
    if (!imaging_parse_point(d, point, &points[count*2], &points[count*2+1])) {
      free(points); free(handles); free(hflags);
      lv_fail(d->values, "invalid vector vertex coordinate"); return true;
    }
    unsigned matched = 1;
    lv_t h1 = imaging_option(d, vertex, "handle1");
    if (lv_type(h1) != LV_VOID) {
      if (!imaging_parse_point(d, h1, &handles[count*4], &handles[count*4+1])) {
        free(points); free(handles); free(hflags);
        lv_fail(d->values, "invalid vector handle1 coordinate"); return true;
      }
      hflags[count] |= 1; any_handles = true; matched++;
    }
    lv_t h2 = imaging_option(d, vertex, "handle2");
    if (lv_type(h2) != LV_VOID) {
      if (!imaging_parse_point(d, h2, &handles[count*4+2], &handles[count*4+3])) {
        free(points); free(handles); free(hflags);
        lv_fail(d->values, "invalid vector handle2 coordinate"); return true;
      }
      hflags[count] |= 2; any_handles = true; matched++;
    }
    if (matched != props) {
      free(points); free(handles); free(hflags);
      lv_fail(d->values, "unknown property in vector vertexList"); return true;
    }
    count++;
  }
  if (count < 2) {
    free(points); free(handles); free(hflags);
    lv_fail(d->values, "invalid vector vertexList"); return true;
  }
  if (!any_handles) { free(handles); free(hflags); handles = NULL; hflags = NULL; }
  dg_image_entry_t *old=dg_imaging_member(d,member);
  return imaging_vector_render(d,member,points,handles,hflags,count,
    old&&old->vector_colored?old->vector_stroke:v->stroke,
    old&&old->vector_colored?old->vector_fill:v->fill);
}

static bool imaging_vector_color_get(dg_runtime_t *d,uint32_t member,unsigned property,lv_t *out) {
  if(property!=LN_STROKECOLOR&&property!=LN_FILLCOLOR)return false;
  const dg_member_t *m=dg_member(d,member);if(!m||m->source_xtra!=2)return false;
  if(!m->vector_shape){lv_fail(d->values,"vector color query requires retained editable descriptor");return true;}
  dg_image_entry_t *old=dg_imaging_member(d,member);
  uint32_t rgb=property==LN_STROKECOLOR?
    (old&&old->vector_colored?old->vector_stroke:m->vector_shape->stroke):
    (old&&old->vector_colored?old->vector_fill:m->vector_shape->fill);
  *out=lv_make(LV_COLOR,rgb);return true;
}
static bool imaging_vector_color_set(dg_runtime_t *d,uint32_t member,unsigned property,lv_t value) {
  lv_t previous;if(!imaging_vector_color_get(d,member,property,&previous))return false;
  if(d->values->failed)return true;
  uint32_t pixel=imaging_rgb(d,value);
  uint32_t rgb=((pixel&255)<<16)|(pixel&0xff00)|((pixel>>16)&255);
  if(rgb==(uint32_t)lv_integer(d->values,previous))return true;
  const dg_vector_shape_t *v=dg_member(d,member)->vector_shape;
  dg_image_entry_t *old=dg_imaging_member(d,member);
  unsigned count=old&&old->vertices?old->vertex_count:v->vertex_count;
  const double *source=old&&old->vertices?old->vertices:v->vertices;
  const double *src_h=old&&old->vertices?old->handles:v->handles;
  const uint8_t *src_hf=old&&old->vertices?old->handle_flags:v->handle_flags;
  double *points=malloc((size_t)count*2*sizeof(*points));
  double *handles=src_h&&src_hf?malloc((size_t)count*4*sizeof(*handles)):NULL;
  uint8_t *hflags=src_h&&src_hf?malloc((size_t)count*sizeof(*hflags)):NULL;
  if(!points||(src_h&&src_hf&&(!handles||!hflags))){
    free(points);free(handles);free(hflags);
    lv_fail(d->values,"vector color geometry allocation failed");return true;
  }
  memcpy(points,source,(size_t)count*2*sizeof(*points));
  if(handles&&hflags){
    memcpy(handles,src_h,(size_t)count*4*sizeof(*handles));
    memcpy(hflags,src_hf,(size_t)count*sizeof(*hflags));
  }
  uint32_t stroke=old&&old->vector_colored?old->vector_stroke:v->stroke;
  uint32_t fill=old&&old->vector_colored?old->vector_fill:v->fill;
  if(property==LN_STROKECOLOR)stroke=rgb;else fill=rgb;
  return imaging_vector_render(d,member,points,handles,hflags,count,stroke,fill);
}
bool dg_imaging_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out) {
  unsigned ln = lv_name_id(d->values, name);
  if(lv_type(owner)==LV_MEMBER&&imaging_vector_color_get(d,(uint32_t)lv_id(owner),ln,out))return true;
  if (lv_type(owner) == LV_MEMBER && ln == LN_VERTEXLIST)
    return imaging_vector_get(d, (uint32_t)lv_id(owner), out);
  if (lv_type(owner) == LV_MEMBER && ln == LN_CENTERREGPOINT) {
    uint32_t id = (uint32_t)lv_id(owner);
    dg_image_entry_t *live = dg_imaging_member(d, id);
    const dg_member_t *m = dg_member(d, id);
    bool centered = live ? (live->image.reg_x == (int)live->image.width / 2 &&
                            live->image.reg_y == (int)live->image.height / 2)
                         : (m && m->reg_x == (int)m->width / 2 && m->reg_y == (int)m->height / 2);
    *out = lv_num(centered);
    return true;
  }
  if (lv_type(owner) == LV_MEMBER && (ln == LN_DEPTH || ln == LN_BITDEPTH)) {
    uint32_t id = (uint32_t)lv_id(owner);
    dg_image_entry_t *live = dg_imaging_member(d, id);
    const dg_member_t *m = dg_member(d, id);
    *out = lv_num((int32_t)(live ? live->image.depth : (m && m->palette_count ? 8u : 32u)));
    return true;
  }
  if (lv_type(owner) == LV_MEMBER && (ln == LN_IMAGE || ln == LN_PICTURE)) {
    *out = imaging_value(dg_imaging_read(d, (uint32_t)lv_id(owner))); return true;
  }
  dg_image_entry_t *p = NULL;
  if (lv_type(owner) == LV_IMAGE) p = imaging_resolve(d, owner);
  else if (lv_type(owner) == LV_MEMBER) {
    p = dg_imaging_member(d, (uint32_t)lv_id(owner));
    if (!p || !p->changed) return false;
  } else return false;
  if (!p) return true;
  if (ln == LN_RECT) *out = lv_rect(d->values, 0, 0, (int)p->image.width, (int)p->image.height);
  else if (ln == LN_WIDTH) *out = lv_num((int32_t)p->image.width);
  else if (ln == LN_HEIGHT) *out = lv_num((int32_t)p->image.height);
  else if (ln == LN_REGPOINT) *out = lv_point(d->values, p->image.reg_x, p->image.reg_y);
  else if (ln == LN_USEALPHA) *out = lv_num(p->image.use_alpha);
  else if (dg_eq(name, "depth") || dg_eq(name, "bitdepth")) *out = lv_num((int32_t)p->image.depth);
  else if (dg_eq(name, "alphadepth")) *out = lv_num(p->image.use_alpha ? 8 : 0);
  else if (dg_eq(name, "palette")) *out = lv_symbol(d->values, p->image.grayscale ? "grayscale" : "systemwin");
  else return false;
  return true;
}
bool dg_imaging_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value) {
  unsigned ln = lv_name_id(d->values, name);
  if(lv_type(owner)==LV_MEMBER&&imaging_vector_color_set(d,(uint32_t)lv_id(owner),ln,value))return true;
  if (ln == LN_VERTEXLIST && lv_type(owner) == LV_MEMBER)
    return imaging_vector_set(d, (uint32_t)lv_id(owner), value);
  if (ln == LN_CENTERREGPOINT && lv_type(owner) == LV_MEMBER) {
    if (lv_truth(d->values, value)) {
      dg_image_entry_t *p = dg_imaging_read(d, (uint32_t)lv_id(owner));
      if (p) {
        p->image.reg_x = (int)p->image.width / 2;
        p->image.reg_y = (int)p->image.height / 2;
        dg_imaging_changed(d, p);
      }
    }
    return true;
  }
  if (ln == LN_REGPOINT && lv_type(owner) == LV_MEMBER) {
    dg_image_entry_t *p = dg_imaging_read(d, (uint32_t)lv_id(owner));
    if (p && lv_type(value) == LV_LIST && lv_count(d->values, value) == 2) {
      p->image.reg_x = lv_integer(d->values, lv_at(d->values, value, 1));
      p->image.reg_y = lv_integer(d->values, lv_at(d->values, value, 2));
      dg_imaging_changed(d, p);
    } else if (p) lv_fail(d->values, "invalid member registration point");
    return true;
  }
  if (ln == LN_USEALPHA && (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_IMAGE)) {
    dg_image_entry_t *p = imaging_resolve(d, owner);
    if (p) { p->image.use_alpha = lv_integer(d->values, value) != 0; dg_imaging_changed(d, p); }
    return true;
  }
  if (lv_type(owner) != LV_MEMBER || (ln != LN_IMAGE && ln != LN_PICTURE)) return false;
  dg_image_entry_t *source = imaging_resolve(d, value);
  if (!source) return true;
  uint32_t member = (uint32_t)lv_id(owner);
  if (source->owner == d && source->member == member) { dg_imaging_changed(d, source); return true; }
  dg_image_entry_t *p = dg_imaging_copy(d, source, 0, 0, (int)source->image.width, (int)source->image.height);
  if (!p) return true;
  dg_image_entry_t *old = dg_imaging_member(d, member);
  if (old) old->member = 0;
  p->member = member; dg_imaging_changed(d, p);
  return true;
}
static bool imaging_shape(dg_runtime_t *d, dg_image_entry_t *p, bool filled,
                           unsigned argc, const lv_t *a) {
  lv_runtime_t *r = d->values;
  int box[4]; lv_t color = 0, options = 0;
  if (argc >= 3 && lv_type(a[1]) == LV_LIST && lv_count(r, a[1]) == 4) {
    if (!imaging_rect(d, a[1], box)) return true;
    color = a[2]; if (argc > 3) options = a[3];
  } else if (argc >= 4 && lv_type(a[1]) == LV_LIST && lv_type(a[2]) == LV_LIST &&
             lv_count(r, a[1]) == 2 && lv_count(r, a[2]) == 2) {
    for (unsigned i = 0; i < 2; i++) {
      box[i] = lv_integer(r, lv_at(r, a[1], i + 1));
      box[i + 2] = lv_integer(r, lv_at(r, a[2], i + 1));
    }
    color = a[3]; if (argc > 4) options = a[4];
  } else if (argc == 6 || argc == 7) {
    for (unsigned i = 0; i < 4; i++) box[i] = lv_integer(r, a[i + 1]);
    color = a[5]; if (argc == 7) options = a[6];
  } else { lv_fail(r, "invalid image drawing arguments"); return true; }
  for (unsigned i = 0; i < 4; i++)
    if (box[i] < -65535 || box[i] > 65535) { lv_fail(r, "image coordinate range"); return true; }
  if (lv_type(color) == LV_PROPLIST) { options = color; color = imaging_option(d, options, "color"); }
  if (!color) color = lv_make(LV_COLOR, 0);
  lv_t shape_value = imaging_option(d, options, "shapetype");
  const char *shape = shape_value ? lv_cstr(r, shape_value) : filled ? "rect" : "line";
  bool line = dg_eq(shape, "line"), oval = dg_eq(shape, "oval"), rounded = dg_eq(shape, "roundrect");
  if (!line && !oval && !rounded && !dg_eq(shape, "rect")) {
    lv_fail(r, "unsupported image shape"); return true;
  }
  lv_t size_value = imaging_option(d, options, "linesize");
  int size = size_value ? lv_integer(r, size_value) : 1;
  if (size < 0 || size > 65535) { lv_fail(r, "invalid image line size"); return true; }
  uint32_t pixel = imaging_rgb(d, color);
  int l = box[0] < box[2] ? box[0] : box[2], t = box[1] < box[3] ? box[1] : box[3];
  int rr = box[0] > box[2] ? box[0] : box[2], bb = box[1] > box[3] ? box[1] : box[3];
  double cx = ((double)l + rr) / 2, cy = ((double)t + bb) / 2;
  double rx = ((double)rr - l) / 2, ry = ((double)bb - t) / 2;
  int minx = line ? l - size : l, miny = line ? t - size : t;
  int maxx = line ? rr + size + 1 : rr, maxy = line ? bb + size + 1 : bb;
  if (minx < 0) minx = 0;
  if (miny < 0) miny = 0;
  if (maxx > (int)p->image.width) maxx = (int)p->image.width;
  if (maxy > (int)p->image.height) maxy = (int)p->image.height;
  double dx = (double)box[2] - box[0], dy = (double)box[3] - box[1];
  double length2 = dx * dx + dy * dy;
  for (int y = miny; y < maxy; y++) for (int x = minx; x < maxx; x++) {
    bool include = true;
    if (line) {
      if (!size) continue;
      double u = length2 ? ((x - box[0]) * dx + (y - box[1]) * dy) / length2 : 0;
      if (u < 0) u = 0;
      if (u > 1) u = 1;
      double ex = x - box[0] - u * dx, ey = y - box[1] - u * dy;
      include = ex * ex + ey * ey <= (double)size * size / 4;
    } else if (oval) {
      double ex = x + .5 - cx, ey = y + .5 - cy;
      include = rx > 0 && ry > 0 && ex * ex / (rx * rx) + ey * ey / (ry * ry) <= 1;
      if (include && !filled && rx > size && ry > size)
        include = ex * ex / ((rx - size) * (rx - size)) +
                  ey * ey / ((ry - size) * (ry - size)) >= 1;
    } else if (rounded) {
      double radius = fmin(8, fmin(rx, ry));
      double ex = fmax(0, fabs(x + .5 - cx) - rx + radius);
      double ey = fmax(0, fabs(y + .5 - cy) - ry + radius);
      include = ex * ex + ey * ey <= radius * radius;
      if (include && !filled && x >= l + size && x < rr - size &&
          y >= t + size && y < bb - size) {
        double inner = fmax(0, radius - size);
        include = ex * ex + ey * ey > inner * inner;
      }
    } else if (!filled) include = x < l + size || x >= rr - size || y < t + size || y >= bb - size;
    if (include) imaging_put(p, x, y, pixel);
  }
  dg_imaging_changed(d, p); return true;
}
static unsigned imaging_ink(dg_runtime_t *d, lv_t value) {
  if (!value || lv_type(value) == LV_NUMBER) return value ? (unsigned)lv_integer(d->values, value) : 0;
  static const char *const names[] = {"copy", "transparent", "reverse", "ghost", "notcopy", "nottransparent", "notreverse", "notghost", "matte", "mask"};
  const char *name = lv_cstr(d->values, value);
  for (unsigned i = 0; i < sizeof(names) / sizeof(names[0]); i++) if (dg_eq(name, names[i])) return i;
  static const char *const modern[] = {"blend", "addpin", "add", "subtractpin", "backgroundtransparent", "light", "subtract", "dark", "lighten", "darken", "blendtransparent"};
  for (unsigned i = 0; i < sizeof(modern) / sizeof(modern[0]); i++) if (dg_eq(name, modern[i])) return i + 32;
  lv_fail(d->values, "unsupported image ink"); return 255;
}
static uint32_t imaging_over(uint32_t source, uint32_t destination, unsigned alpha,
                              unsigned dest_alpha, unsigned ink) {
  if (ink == 0) {
    if (alpha == 255u) return source | 0xff000000u;
    if (dest_alpha == 255u) return dg_rgba_blend_opaque(destination, source, alpha);
  }
  unsigned out_alpha = alpha + dg_div255(dest_alpha * (255u - alpha) + 127u);
  uint32_t out = out_alpha << 24;
  if (!out_alpha) return source & 0xffffffu;
  if (dest_alpha == 255u) {
    for (unsigned shift = 0; shift < 24; shift += 8) {
      unsigned s = dg_ink_channel(source >> shift & 255u, destination >> shift & 255u, ink);
      unsigned dest = destination >> shift & 255u;
      unsigned value = dg_div255(s * alpha + dest * (255u - alpha) + 127u);
      out |= value << shift;
    }
    return out;
  }
  for (unsigned shift = 0; shift < 24; shift += 8) {
    unsigned s = dg_ink_channel(source >> shift & 255u, destination >> shift & 255u, ink);
    unsigned dest = destination >> shift & 255u;
    unsigned value = (s * alpha * 255 + dest * dest_alpha * (255 - alpha) + out_alpha * 127) / (out_alpha * 255);
    out |= value << shift;
  }
  return out;
}
static bool imaging_pixels(dg_runtime_t *d, dg_image_entry_t *dest, unsigned argc, const lv_t *a) {
  lv_runtime_t *r = d->values;
  if (argc != 4 && argc != 5) { lv_fail(r, "invalid copyPixels arguments"); return true; }
  dg_image_entry_t *source = imaging_resolve(d, a[1]);
  if (!source) return true;
  int src[4], box[4]; float quad[8]; bool is_quad = false;
  if (!imaging_rect(d, a[3], src)) return true;
  if (lv_type(a[2]) == LV_LIST && lv_count(r, a[2]) == 4 && lv_type(lv_at(r, a[2], 1)) == LV_LIST) {
    is_quad = true;
    for (unsigned i = 0; i < 4; i++) for (unsigned j = 0; j < 2; j++)
      quad[i * 2 + j] = (float)lv_number(r, lv_at(r, lv_at(r, a[2], i + 1), j + 1));
    for (unsigned i = 0; i < 8; i++)
      if (!isfinite(quad[i]) || quad[i] < -65535 || quad[i] > 65535) {
        lv_fail(r, "invalid image quad coordinate"); return true;
      }
    box[0] = box[2] = (int)quad[0]; box[1] = box[3] = (int)quad[1];
    for (unsigned i = 1; i < 4; i++) {
      if (quad[i * 2] < box[0]) box[0] = (int)floorf(quad[i * 2]);
      if (quad[i * 2] > box[2]) box[2] = (int)ceilf(quad[i * 2]);
      if (quad[i * 2 + 1] < box[1]) box[1] = (int)floorf(quad[i * 2 + 1]);
      if (quad[i * 2 + 1] > box[3]) box[3] = (int)ceilf(quad[i * 2 + 1]);
    }
  } else if (!imaging_rect(d, a[2], box)) return true;
  lv_t options = argc == 5 ? a[4] : 0;
  unsigned ink = imaging_ink(d, imaging_option(d, options, "ink"));
  if (ink > 42 || (ink > 9 && ink < 32)) { lv_fail(r, "unsupported image ink"); return true; }
  lv_t blend = imaging_option(d, options, "blendlevel");
  int alpha = blend ? lv_integer(r, blend) : 255;
  if (!blend && (blend = imaging_option(d, options, "blend"))) alpha = lv_integer(r, blend) * 255 / 100;
  if (alpha < 0) alpha = 0;
  if (alpha > 255) alpha = 255;
  lv_t back = imaging_option(d, options, "bgcolor"), fore = imaging_option(d, options, "color");
  uint32_t background = back ? imaging_rgb(d, back) & 0xffffffu : 0xffffffu;
  uint32_t foreground = fore ? imaging_rgb(d, fore) & 0xffffffu : 0;
  dg_image_entry_t *mask = NULL;
  lv_t mask_value = imaging_option(d, options, "maskimage");
  if (mask_value && !source->image.use_alpha) mask = imaging_resolve(d, mask_value);
  if (mask_value && !source->image.use_alpha && !mask) return true;
  int mx = 0, my = 0;
  lv_t offset = imaging_option(d, options, "maskoffset");
  if (offset) { mx = lv_integer(r, lv_at(r, offset, 1)); my = lv_integer(r, lv_at(r, offset, 2)); }
  // Take a stable copy for overlap; a copy from this image never reads pixels
  // that this very operation has already overwritten.
  uint32_t *scratch = NULL; const uint32_t *pixels = source->image.pixels;
  if (source == dest && source->image.width && source->image.height) {
    size_t bytes = (size_t)source->image.width * source->image.height * 4;
    scratch = malloc(bytes);
    if (!scratch) { lv_fail(r, "copyPixels overlap allocation failed"); return true; }
    memcpy(scratch, pixels, bytes); pixels = scratch;
  }
  int l = box[0] < box[2] ? box[0] : box[2], rr = box[0] > box[2] ? box[0] : box[2];
  int t = box[1] < box[3] ? box[1] : box[3], bb = box[1] > box[3] ? box[1] : box[3];
  if (l < 0) l = 0;
  if (t < 0) t = 0;
  if (rr > (int)dest->image.width) rr = (int)dest->image.width;
  if (bb > (int)dest->image.height) bb = (int)dest->image.height;
  // Precompute column mapping for axis-aligned copyPixels (avoid per-pixel float division + floorf).
  int sx_stack[1024];
  int *sx_map = NULL;
  float box_w = (float)(box[2] - box[0]), box_h = (float)(box[3] - box[1]);
  float src_w = (float)(src[2] - src[0]), src_h = (float)(src[3] - src[1]);
  if (!is_quad && rr > l && box[2] != box[0] && box[3] != box[1]) {
    int span = rr - l;
    sx_map = span <= 1024 ? sx_stack : malloc((size_t)span * sizeof(int));
    if (sx_map) {
      for (int x = l; x < rr; x++) {
        float u = (x + .5f - box[0]) / box_w;
        int sx = (int)floorf(src[0] + u * src_w);
        sx_map[x - l] = (sx >= 0 && (unsigned)sx < source->image.width) ? sx : -1;
      }
    }
  }
  for (int y = t; y < bb; y++) {
    int row_sy = -1;
    if (sx_map) {
      float v = (y + .5f - box[1]) / box_h;
      row_sy = (int)floorf(src[1] + v * src_h);
      if (row_sy < 0 || (unsigned)row_sy >= source->image.height) continue;
    }
    for (int x = l; x < rr; x++) {
      int sx, sy;
      if (sx_map) {
        sx = sx_map[x - l];
        if (sx < 0) continue;
        sy = row_sy;
      } else {
        float u, v;
        if (is_quad) { if (!dg_quad_uv(quad, x + .5f, y + .5f, &u, &v)) continue; }
        else { u = (x + .5f - box[0]) / box_w; v = (y + .5f - box[1]) / box_h; }
        sx = (int)floorf(src[0] + u * src_w);
        sy = (int)floorf(src[1] + v * src_h);
        if (sx < 0 || sy < 0 || (unsigned)sx >= source->image.width || (unsigned)sy >= source->image.height) continue;
      }
    uint32_t pixel = pixels[(size_t)sy * source->image.width + (unsigned)sx];
    unsigned coverage = source->image.use_alpha ? pixel >> 24 : 255;
    if (mask) {
      int xx = sx - mx, yy = sy - my;
      coverage = xx >= 0 && yy >= 0 && (unsigned)xx < mask->image.width && (unsigned)yy < mask->image.height
          ? 255 - imaging_gray(mask->image.pixels[(size_t)yy * mask->image.width + (unsigned)xx]) : 0;
    }
    if (alpha == 255 && (ink == 36 || ink == 42) && (pixel & 0xffffffu) == background) coverage = 0;
    if (source->image.depth == 1 && (fore || back)) pixel = (pixel & 0xffffffu) ? background : foreground;
    if (alpha == 255 && (ink == 40 || ink == 41)) {
      uint32_t tinted = pixel & 0xff000000u;
      for (unsigned shift = 0; shift < 24; shift += 8)
        tinted |= (ink == 40
            ? dg_ink_lighten_channel(pixel >> shift & 255u, foreground >> shift & 255u, background >> shift & 255u)
            : dg_ink_tint_channel(pixel >> shift & 255u, foreground >> shift & 255u, background >> shift & 255u)) << shift;
      pixel = tinted;
    }
    if (!coverage || !alpha) continue;
    size_t at = (size_t)y * dest->image.width + (unsigned)x;
    uint32_t old = dest->image.pixels[at];
    unsigned operation = ink;
    if (alpha < 255) {
      // Birthday original projector (8.5.1r104 engine, MX9 launcher) under
      // Wine8: partial blend bypasses ink, bitwise-colorizes, then uses an
      // eight-bit fixed weight. Confirmed by 260 independent RGB observations.
      unsigned weight = (unsigned)alpha + ((unsigned)alpha >> 7);
      uint32_t colored = (pixel & background) | ((~pixel) & foreground);
      uint32_t mixed = pixel & 0xff000000u;
      for (unsigned shift = 0; shift < 24; shift += 8)
        mixed |= ((((colored >> shift & 255u) * weight +
                    (old >> shift & 255u) * (256 - weight)) >> 8) << shift);
      pixel = mixed;
      operation = 0;
    }
    dest->image.pixels[at] = imaging_quantize(&dest->image,
        imaging_over(pixel, old, coverage, dest->image.use_alpha ? old >> 24 : 255, operation));
    }
  }
  if (sx_map && sx_map != sx_stack) free(sx_map);
  free(scratch); dg_imaging_changed(d, dest); return true;
}
bool dg_imaging_call(dg_runtime_t *d, const char *name, unsigned argc,
                          const lv_t *a, lv_t *out) {
  lv_runtime_t *r = d->values;
  unsigned ln = lv_name_id(r, name);
  if (ln == LN_IMAGE && argc >= 2 && argc <= 5 && lv_type(a[0]) != LV_IMAGE && lv_type(a[0]) != LV_MEMBER) {
    unsigned depth = argc >= 3 ? (unsigned)lv_integer(r, a[2]) : 32;
    dg_image_entry_t *p = dg_imaging_new(d, lv_integer(r, a[0]), lv_integer(r, a[1]), depth);
    if (p) {
      if (argc >= 4 && lv_type(a[3]) == LV_NUMBER && depth == 32) {
        int alpha = lv_integer(r, a[3]);
        if (alpha != 0 && alpha != 8) { lv_fail(r, "invalid image alpha depth"); return true; }
        p->image.use_alpha = alpha == 8;
      }
      lv_t palette = argc >= 5 ? a[4] : argc >= 4 ? a[3] : 0;
      p->image.grayscale = lv_type(palette) == LV_SYMBOL && dg_eq(lv_cstr(r, palette), "grayscale");
    }
    *out = imaging_value(p); return true;
  }
  if (argc >= 3 && argc <= 5 && lv_type(a[0]) == LV_MEMBER && ln == LN_ADDVERTEX) {
    uint32_t member = (uint32_t)lv_id(a[0]);
    const dg_member_t *m = dg_member(d, member);
    if (!m || m->source_xtra != 2 || !m->vector_shape) {
      lv_fail(r, "addVertex requires a vector shape member");
      return true;
    }
    const dg_vector_shape_t *v = m->vector_shape;
    dg_image_entry_t *old = dg_imaging_member(d, member);
    unsigned count = old && old->vertices ? old->vertex_count : v->vertex_count;
    if (count >= 1024) {
      lv_fail(r, "vector vertexList capacity exceeded");
      return true;
    }
    double vx = 0, vy = 0, h1x = 0, h1y = 0, h2x = 0, h2y = 0;
    if (!imaging_parse_point(d, a[2], &vx, &vy)) {
      lv_fail(r, "invalid vector vertex coordinate");
      return true;
    }
    uint8_t new_flag = 0;
    if (argc >= 4 && lv_type(a[3]) != LV_VOID) {
      if (!imaging_parse_point(d, a[3], &h1x, &h1y)) {
        lv_fail(r, "invalid vector handle1 coordinate");
        return true;
      }
      new_flag |= 1;
    }
    if (argc >= 5 && lv_type(a[4]) != LV_VOID) {
      if (!imaging_parse_point(d, a[4], &h2x, &h2y)) {
        lv_fail(r, "invalid vector handle2 coordinate");
        return true;
      }
      new_flag |= 2;
    }
    long raw_idx = lv_integer(r, a[1]);
    unsigned insert = raw_idx <= 1 ? 0u : (unsigned)(raw_idx - 1);
    if (insert > count) insert = count;
    const double *src_pts = old && old->vertices ? old->vertices : v->vertices;
    const double *src_h = old && old->vertices ? old->handles : v->handles;
    const uint8_t *src_hf = old && old->vertices ? old->handle_flags : v->handle_flags;
    bool keep_handles = (src_h && src_hf) || new_flag != 0;
    unsigned next_count = count + 1;
    double *points = malloc((size_t)next_count * 2 * sizeof(*points));
    double *handles = keep_handles ? calloc((size_t)next_count * 4, sizeof(*handles)) : NULL;
    uint8_t *hflags = keep_handles ? calloc((size_t)next_count, sizeof(*hflags)) : NULL;
    if (!points || (keep_handles && (!handles || !hflags))) {
      free(points); free(handles); free(hflags);
      lv_fail(r, "vector vertex allocation failed");
      return true;
    }
    if (insert > 0 && src_pts)
      memcpy(points, src_pts, (size_t)insert * 2 * sizeof(*points));
    points[insert * 2] = vx;
    points[insert * 2 + 1] = vy;
    if (insert < count && src_pts)
      memcpy(points + (insert + 1) * 2, src_pts + insert * 2,
             (size_t)(count - insert) * 2 * sizeof(*points));
    if (keep_handles) {
      if (src_h && src_hf) {
        if (insert > 0) {
          memcpy(handles, src_h, (size_t)insert * 4 * sizeof(*handles));
          memcpy(hflags, src_hf, (size_t)insert * sizeof(*hflags));
        }
        if (insert < count) {
          memcpy(handles + (insert + 1) * 4, src_h + insert * 4,
                 (size_t)(count - insert) * 4 * sizeof(*handles));
          memcpy(hflags + insert + 1, src_hf + insert,
                 (size_t)(count - insert) * sizeof(*hflags));
        }
      }
      handles[insert * 4] = h1x;
      handles[insert * 4 + 1] = h1y;
      handles[insert * 4 + 2] = h2x;
      handles[insert * 4 + 3] = h2y;
      hflags[insert] = new_flag;
    }
    imaging_vector_render(d, member, points, handles, hflags, next_count,
                          old && old->vector_colored ? old->vector_stroke : v->stroke,
                          old && old->vector_colored ? old->vector_fill : v->fill);
    *out = lv_num(1);
    return true;
  }
  if (argc == 1 && lv_type(a[0]) == LV_MEMBER && ln == LN_COPYTOCLIPBOARD) {
    d->clipboard_member = (uint32_t)lv_id(a[0]);
    *out = lv_num(1);
    return true;
  }
  if (argc == 1 && lv_type(a[0]) == LV_MEMBER && ln == LN_PASTECLIPBOARDINTO) {
    if (d->clipboard_member) {
      const dg_member_t *src_m = dg_member(d, d->clipboard_member);
      uint32_t dst_id = (uint32_t)lv_id(a[0]);
      if (src_m && (src_m->type == 3 || src_m->type == 7)) {
        lv_t txt = lv_get(r, NULL, "text", lv_make(LV_MEMBER, (int32_t)d->clipboard_member));
        lv_set(r, NULL, "text", a[0], txt);
      } else {
        dg_image_entry_t *src_im = dg_imaging_read(d, d->clipboard_member);
        if (src_im) {
          dg_image_entry_t *copy = dg_imaging_copy(
              d, src_im, 0, 0, (int)src_im->image.width, (int)src_im->image.height);
          if (copy) {
            dg_image_entry_t *old = dg_imaging_member(d, dst_id);
            if (old) old->member = 0;
            copy->member = dst_id;
            dg_imaging_changed(d, copy);
          }
        }
      }
    }
    *out = lv_num(1);
    return true;
  }
  if (argc && lv_type(a[0]) == LV_MEMBER && ln == LN_CROP && argc == 2) {
    uint32_t member = (uint32_t)lv_id(a[0]);
    dg_image_entry_t *src = dg_imaging_read(d, member);
    if (!src) return true;
    int box[4];
    if (!imaging_rect(d, a[1], box)) return true;
    dg_image_entry_t *p = dg_imaging_copy(d, src, box[0], box[1], box[2], box[3]);
    if (!p) return true;
    dg_image_entry_t *old = dg_imaging_member(d, member);
    if (old) old->member = 0;
    p->member = member;
    dg_imaging_changed(d, p);
    *out = lv_num(1);
    return true;
  }
  if (argc && lv_type(a[0]) == LV_MEMBER && ln == LN_DUPLICATE && (argc == 1 || argc == 2)) {
    uint32_t src_id = (uint32_t)lv_id(a[0]);
    unsigned file = DG_ID_FILE(src_id), cast = DG_ID_CAST(src_id), number = 0;
    if (argc == 2) {
      if (lv_type(a[1]) == LV_MEMBER) {
        uint32_t tid = (uint32_t)lv_id(a[1]);
        file = DG_ID_FILE(tid);
        cast = DG_ID_CAST(tid);
        number = tid & 65535u;
      } else {
        long n = lv_integer(r, a[1]);
        if (n < 1 || n > 65535) {
          lv_fail(r, "invalid duplicate member number");
          return true;
        }
        number = (unsigned)n;
      }
    } else {
      const dg_movie_t *movie = dg_loaded(d, file);
      if (movie) {
        for (unsigned i = 0; i < movie->member_count; i++)
          if (movie->members[i].cast == cast && number < movie->members[i].number)
            number = movie->members[i].number;
      }
      for (unsigned i = 0; i < d->dynamic_count; i++) {
        const dg_member_t *dm = &d->dynamic_members[i].member;
        if (dm->type && DG_ID_FILE(dm->id) == file && dm->cast == cast && number < dm->number)
          number = dm->number;
      }
      number++;
    }
    if (number < 1 || number > 65535) {
      lv_fail(r, "invalid duplicate member number");
      return true;
    }
    uint32_t target_id = DG_ID(file, cast, number);
    unsigned slot = 32;
    for (unsigned i = 0; i < d->dynamic_count; i++) {
      if (d->dynamic_members[i].member.id == target_id && d->dynamic_members[i].member.type) {
        slot = i;
        break;
      }
    }
    if (slot == 32) {
      for (unsigned i = 0; i < d->dynamic_count; i++) {
        if (!d->dynamic_members[i].member.type) { slot = i; break; }
      }
      if (slot == 32 && d->dynamic_count < 32) slot = d->dynamic_count++;
    }
    if (slot == 32) {
      lv_fail(r, "dynamic member capacity exceeded");
      return true;
    }
    const dg_member_t *src_m = dg_member(d, src_id);
    dg_member_t *dst_m = &d->dynamic_members[slot].member;
    d->dynamic_members[slot].name[0] = 0;
    if (src_m && src_m->name && src_m->name[0])
      snprintf(d->dynamic_members[slot].name, sizeof(d->dynamic_members[slot].name), "%s", src_m->name);
    *dst_m = (dg_member_t){
      .id = target_id,
      .number = number,
      .cast = cast,
      .type = src_m && src_m->type ? src_m->type : 1,
      .name = d->dynamic_members[slot].name,
      .width = src_m ? src_m->width : 0,
      .height = src_m ? src_m->height : 0,
      .reg_x = src_m ? src_m->reg_x : 0,
      .reg_y = src_m ? src_m->reg_y : 0,
      .text = "",
      .asset = "",
    };
    dg_image_entry_t *src_img = dg_imaging_read(d, src_id);
    if (src_img) {
      dg_image_entry_t *copy = dg_imaging_copy(
          d, src_img, 0, 0, (int)src_img->image.width, (int)src_img->image.height);
      if (copy) {
        dg_image_entry_t *old = dg_imaging_member(d, target_id);
        if (old) old->member = 0;
        copy->member = target_id;
        dg_imaging_changed(d, copy);
      }
    }
    *out = lv_num((int)number);
    return true;
  }
  if (!argc || lv_type(a[0]) != LV_IMAGE) return false;
  bool mask_op = dg_eq(name, "createmask"), matte_op = dg_eq(name, "creatematte");
  if (ln != LN_DUPLICATE && ln != LN_CROP && ln != LN_GETPIXEL && ln != LN_SETPIXEL &&
      ln != LN_FILL && ln != LN_DRAW && ln != LN_COPYPIXELS && ln != LN_SETALPHA &&
      ln != LN_EXTRACTALPHA && ln != LN_FLOODFILL && ln != LN_TRIMWHITESPACE &&
      !mask_op && !matte_op) return false;
  dg_image_entry_t *p = imaging_resolve(d, a[0]);
  if (!p) return true;
  *out = lv_num(1);
  if ((ln == LN_DUPLICATE && argc == 1) || (ln == LN_CROP && (argc == 2 || argc == 3))) {
    int box[4] = {0, 0, (int)p->image.width, (int)p->image.height};
    if (ln == LN_CROP) {
      if (argc == 2) { if (!imaging_rect(d, a[1], box)) return true; }
      else if (lv_type(a[1]) == LV_LIST && lv_count(r, a[1]) == 2 &&
               lv_type(a[2]) == LV_LIST && lv_count(r, a[2]) == 2) {
        for (unsigned i = 0; i < 2; i++) {
          box[i] = lv_integer(r, lv_at(r, a[1], i + 1));
          box[i + 2] = lv_integer(r, lv_at(r, a[2], i + 1));
        }
      } else { lv_fail(r, "invalid image crop points"); return true; }
    }
    *out = imaging_value(dg_imaging_copy(d, p, box[0], box[1], box[2], box[3])); return true;
  }
  if (ln == LN_GETPIXEL || ln == LN_SETPIXEL) {
    bool set = ln == LN_SETPIXEL;
    int x, y; unsigned used;
    if (argc >= 2 && lv_type(a[1]) == LV_LIST && lv_count(r, a[1]) == 2) {
      x = lv_integer(r, lv_at(r, a[1], 1)); y = lv_integer(r, lv_at(r, a[1], 2)); used = 2;
    } else if (argc >= 3) { x = lv_integer(r, a[1]); y = lv_integer(r, a[2]); used = 3; }
    else { lv_fail(r, "invalid image pixel coordinates"); return true; }
    if ((set && argc != used + 1) || (!set && argc != used && argc != used + 1)) {
      lv_fail(r, "invalid image pixel arguments"); return true;
    }
    if (set) { imaging_put(p, x, y, imaging_rgb(d, a[used])); dg_imaging_changed(d, p); }
    else {
      if (x < 0 || y < 0 || (unsigned)x >= p->image.width || (unsigned)y >= p->image.height) { *out = 0; return true; }
      uint32_t pixel = p->image.pixels[(size_t)y * p->image.width + (unsigned)x];
      uint32_t rgb = (pixel & 255u) << 16 | (pixel & 0xff00u) | (pixel >> 16 & 255u);
      if (argc > used && dg_eq(lv_cstr(r, a[used]), "integer")) {
        if (p->image.depth <= 8 && p->image.grayscale) rgb = 255 - imaging_gray(pixel);
        else if (p->image.depth == 1) rgb = imaging_gray(pixel) < 128;
        else if (p->image.depth == 32) rgb |= (255 - (pixel >> 24)) << 24;
        *out = lv_num((int32_t)rgb);
      } else *out = lv_make(LV_COLOR, (int32_t)rgb);
    }
    return true;
  }
  if ((ln == LN_EXTRACTALPHA && argc == 1) || mask_op || matte_op) {
    if ((ln == LN_EXTRACTALPHA && p->image.depth != 32) || argc > 2) { *out = 0; return true; }
    dg_image_entry_t *alpha = dg_imaging_new(d, (int)p->image.width, (int)p->image.height, 8);
    if (!alpha) return true;
    alpha->image.grayscale = true;
    unsigned threshold = argc == 2 ? (unsigned)lv_integer(r, a[1]) : 0;
    for (size_t i = 0, n = (size_t)p->image.width * p->image.height; i < n; i++) {
      unsigned gray;
      if (mask_op) gray = imaging_gray(p->image.pixels[i]);
      else if (matte_op && !p->image.use_alpha) gray = (p->image.pixels[i] & 0xffffffu) == 0xffffffu ? 255 : 0;
      else { unsigned coverage = p->image.pixels[i] >> 24; gray = matte_op && coverage <= threshold ? 255 : 255 - coverage; }
      alpha->image.pixels[i] = 0xff000000u | gray * 0x010101u;
    }
    *out = imaging_value(alpha); return true;
  }
  if (ln == LN_SETALPHA && argc == 2) {
    if (p->image.depth != 32) { *out = lv_num(0); return true; }
    dg_image_entry_t *alpha = NULL;
    int scalar = 0;
    if (lv_type(a[1]) == LV_IMAGE) {
      alpha = imaging_resolve(d, a[1]);
      if (!alpha) return true;
      if (alpha->image.depth != 8 || alpha->image.width != p->image.width || alpha->image.height != p->image.height) {
        *out = lv_num(0); return true;
      }
    } else {
      scalar = lv_integer(r, a[1]);
      if (scalar < 0 || scalar > 255) { *out = lv_num(0); return true; }
    }
    for (size_t i = 0, n = (size_t)p->image.width * p->image.height; i < n; i++) {
      unsigned coverage = alpha ? 255 - imaging_gray(alpha->image.pixels[i]) : (unsigned)scalar;
      p->image.pixels[i] = (p->image.pixels[i] & 0xffffffu) | coverage << 24;
    }
    dg_imaging_changed(d, p); return true;
  }
  if (ln == LN_FLOODFILL && (argc == 3 || argc == 4)) {
    int sx = 0, sy = 0;
    lv_t color_val = {0};
    if (argc == 3 && lv_type(a[1]) == LV_LIST && lv_count(r, a[1]) == 2) {
      sx = lv_integer(r, lv_at(r, a[1], 1));
      sy = lv_integer(r, lv_at(r, a[1], 2));
      color_val = a[2];
    } else if (argc == 4) {
      sx = lv_integer(r, a[1]);
      sy = lv_integer(r, a[2]);
      color_val = a[3];
    } else {
      lv_fail(r, "invalid floodFill arguments");
      return true;
    }
    unsigned w = p->image.width, h = p->image.height;
    if (sx < 0 || sy < 0 || (unsigned)sx >= w || (unsigned)sy >= h) {
      *out = lv_num(0);
      return true;
    }
    uint32_t fill_px = imaging_quantize(&p->image, imaging_rgb(d, color_val));
    size_t start = (size_t)sy * w + (unsigned)sx;
    uint32_t seed = p->image.pixels[start];
    if (seed == fill_px) {
      *out = lv_num(1);
      return true;
    }
    size_t count = (size_t)w * h;
    uint32_t *queue = malloc(count * sizeof(uint32_t));
    if (!queue) {
      lv_fail(r, "floodFill queue allocation failed");
      return true;
    }
    size_t head = 0, tail = 0;
    p->image.pixels[start] = fill_px;
    queue[tail++] = (uint32_t)start;
    while (head < tail) {
      size_t at = queue[head++];
      unsigned cx = (unsigned)(at % w), cy = (unsigned)(at / w);
      if (cx > 0 && p->image.pixels[at - 1] == seed) {
        p->image.pixels[at - 1] = fill_px;
        queue[tail++] = (uint32_t)(at - 1);
      }
      if (cx + 1 < w && p->image.pixels[at + 1] == seed) {
        p->image.pixels[at + 1] = fill_px;
        queue[tail++] = (uint32_t)(at + 1);
      }
      if (cy > 0 && p->image.pixels[at - w] == seed) {
        p->image.pixels[at - w] = fill_px;
        queue[tail++] = (uint32_t)(at - w);
      }
      if (cy + 1 < h && p->image.pixels[at + w] == seed) {
        p->image.pixels[at + w] = fill_px;
        queue[tail++] = (uint32_t)(at + w);
      }
    }
    free(queue);
    dg_imaging_changed(d, p);
    *out = lv_num(1);
    return true;
  }
  if (ln == LN_TRIMWHITESPACE && argc == 1) {
    unsigned w = p->image.width, h = p->image.height;
    unsigned min_x = w, min_y = h, max_x = 0, max_y = 0;
    bool found = false;
    for (unsigned y = 0; y < h; y++) {
      const uint32_t *row = p->image.pixels + (size_t)y * w;
      for (unsigned x = 0; x < w; x++) {
        if ((row[x] & 0xffffffu) != 0xffffffu) {
          if (!found) {
            min_x = max_x = x;
            min_y = max_y = y;
            found = true;
          } else {
            if (x < min_x) min_x = x;
            if (x > max_x) max_x = x;
            if (y < min_y) min_y = y;
            if (y > max_y) max_y = y;
          }
        }
      }
    }
    dg_image_entry_t *trimmed =
        found ? dg_imaging_copy(d, p, (int)min_x, (int)min_y, (int)max_x + 1, (int)max_y + 1)
              : dg_imaging_copy(d, p, 0, 0, 0, 0);
    *out = imaging_value(trimmed);
    return true;
  }
  if (ln == LN_FILL || ln == LN_DRAW) return imaging_shape(d, p, ln == LN_FILL, argc, a);
  if (ln == LN_COPYPIXELS) return imaging_pixels(d, p, argc, a);
  lv_fail(r, "invalid image operation arguments"); return true;
}


static unsigned img_u16(const unsigned char *p) { return (unsigned)p[0] << 8 | p[1]; }
static void img_put16(unsigned char *p, unsigned n) { p[0] = (unsigned char)(n >> 8); p[1] = (unsigned char)n; }
// Mutable bitmap casts use native, bounded records, never serialized pointers
// or executable Director cast bytes. Text-only archives retain D6TF version1.
unsigned dg_cast_images_count(dg_runtime_t *d, const dg_cast_t *cast) {
  unsigned count = 0;
  for (dg_image_entry_t *p = imaging_store(d) ? imaging_store(d)->head : NULL;
       p; p = p->next)
    if (p->owner == d && p->member && p->changed &&
        DG_ID_FILE(p->member) == cast->file &&
        DG_ID_CAST(p->member) == cast->cast) {
      const dg_member_t *m = dg_member(d, p->member);
      if (m && m->type == 1)
        count++;
    }
  return count;
}
void dg_cast_images_erase(dg_runtime_t *d, uint32_t member) {
  dg_image_entry_t *p = dg_imaging_member(d, member);
  if (p)
    p->member = 0;
}
bool dg_cast_images_write(dg_runtime_t *d, const dg_cast_t *cast,
                              uint8_t *data, unsigned capacity,
                              unsigned *offset) {
  unsigned count = dg_cast_images_count(d, cast), at = *offset;
  if (!count)
    return true;
  if (count > 32 || at > capacity || capacity - at < 8)
    return false;
  memcpy(data + at, "D8IM\1\0", 6);
  img_put16(data + at + 6, count);
  at += 8;
  for (dg_image_entry_t *p = imaging_store(d)->head; p; p = p->next) {
    if (p->owner != d || !p->member || !p->changed ||
        DG_ID_FILE(p->member) != cast->file ||
        DG_ID_CAST(p->member) != cast->cast)
      continue;
    const dg_member_t *m = dg_member(d, p->member);
    if (!m || m->type != 1)
      continue;
    const dg_pixel_image_t *im = &p->image;
    unsigned n = m ? (unsigned)strlen(m->name) : 0;
    uint64_t bytes = (uint64_t)im->width * im->height * 4u;
    if (!m || m->type != 1 || n > 63 || !im->width || !im->height ||
        im->width > 4096 || im->height > 4096 || bytes > 32u * 1024u * 1024u ||
        at > capacity || 16u + n + bytes > capacity - at)
      return false;
    img_put16(data + at, m->number);
    img_put16(data + at + 2, im->width);
    img_put16(data + at + 4, im->height);
    img_put16(data + at + 6, n);
    img_put16(data + at + 8, (uint16_t)im->reg_x);
    img_put16(data + at + 10, (uint16_t)im->reg_y);
    img_put16(data + at + 12,
             (im->use_alpha ? 1u : 0u) | (im->grayscale ? 2u : 0u));
    img_put16(data + at + 14, im->depth);
    at += 16;
    memcpy(data + at, m->name, n);
    at += n;
    for (uint64_t i = 0; i < bytes / 4; i++) {
      uint32_t pixel = im->pixels[i];
      for (unsigned c = 0; c < 4; c++)
        data[at++] = (uint8_t)(pixel >> (24 - 8 * c));
    }
  }
  *offset = at;
  return true;
}
bool dg_cast_images_restore(dg_runtime_t *d, const dg_cast_t *cast,
                                const uint8_t *data, unsigned length,
                                unsigned at, unsigned reserved, bool apply) {
  if (at > length || length - at < 8 || memcmp(data + at, "D8IM\1\0", 6))
    return false;
  unsigned count = img_u16(data + at + 6);
  at += 8;
  if (count > 32)
    return false;
  unsigned numbers[32], name_at[32], names[32], new_members = 0;
  uint64_t bytes = 0;
  for (unsigned i = 0; i < count; i++) {
    if (at > length || length - at < 16)
      return false;
    unsigned number = img_u16(data + at), width = img_u16(data + at + 2),
             height = img_u16(data + at + 4), n = img_u16(data + at + 6);
    int reg_x = (int16_t)img_u16(data + at + 8),
        reg_y = (int16_t)img_u16(data + at + 10);
    unsigned flags = img_u16(data + at + 12), depth = img_u16(data + at + 14);
    at += 16;
    uint64_t pixels = (uint64_t)width * height, body = n + pixels * 4u;
    if (!number || !width || !height || width > 4096 || height > 4096 ||
        n > 63 || flags > 3 ||
        (depth != 1 && depth != 2 && depth != 4 && depth != 8 && depth != 16 &&
         depth != 32) ||
        pixels * 4 > 32u * 1024u * 1024u || body > length - at ||
        memchr(data + at, 0, n))
      return false;
    unsigned field_at = 8;
    for (unsigned f = 0; f < img_u16(data + 6); f++) {
      unsigned field_number = img_u16(data + field_at),
               field_name = img_u16(data + field_at + 4),
               field_size = img_u16(data + field_at + 6);
      if (field_number == number ||
          (n && field_name == n && !memcmp(data + field_at + 8, data + at, n)))
        return false;
      field_at += 8 + field_name + field_size;
    }
    for (unsigned j = 0; j < i; j++)
      if (numbers[j] == number ||
          (n && names[j] == n && !memcmp(data + name_at[j], data + at, n)))
        return false;
    numbers[i] = number;
    name_at[i] = at;
    names[i] = n;
    uint32_t id = DG_ID(cast->file, cast->cast, number);
    const dg_member_t *existing = dg_member(d, id);
    if (existing && existing->type != 0 && existing->type != 1)
      return false;
    bool dynamic = false;
    for (unsigned j = 0; j < d->dynamic_count; j++)
      dynamic |= d->dynamic_members[j].member.id == id;
    new_members += !dynamic;
    bytes += pixels * 4;
    if (bytes > 64u * 1024u * 1024u)
      return false;
    if (apply) {
      dg_member_t *m = NULL;
      unsigned slot = 32;
      for (unsigned j = 0; j < d->dynamic_count; j++)
        if (d->dynamic_members[j].member.id == id) {
          slot = j;
          break;
        }
      if (slot == 32) {
        for (unsigned j = 0; j < d->dynamic_count; j++)
          if (!d->dynamic_members[j].member.type) {
            slot = j;
            break;
          }
      }
      if (slot == 32) {
        if (d->dynamic_count == 32)
          return false;
        slot = d->dynamic_count++;
      }
      m = &d->dynamic_members[slot].member;
      *m = (dg_member_t){.id = id,
                         .number = number,
                         .cast = cast->cast,
                         .type = 1,
                         .name = d->dynamic_members[slot].name,
                         .text = "",
                         .asset = "",
                         .width = (uint16_t)width,
                         .height = (uint16_t)height,
                         .reg_x = (int16_t)reg_x,
                         .reg_y = (int16_t)reg_y};
      memcpy(d->dynamic_members[slot].name, data + at, n);
      d->dynamic_members[slot].name[n] = 0;
      dg_image_entry_t *old = dg_imaging_member(d, id);
      if (old)
        old->member = 0;
      dg_image_entry_t *image = dg_imaging_new(d, (int)width, (int)height, depth);
      if (!image)
        return false;
      unsigned pos = at + n;
      for (uint64_t p = 0; p < pixels; p++) {
        uint32_t pixel = 0;
        for (unsigned c = 0; c < 4; c++)
          pixel = pixel << 8 | data[pos++];
        image->image.pixels[p] = pixel;
      }
      image->member = id;
      image->image.reg_x = reg_x;
      image->image.reg_y = reg_y;
      image->image.use_alpha = flags & 1;
      image->image.grayscale = flags & 2;
      dg_imaging_changed(d, image);
    }
    at += (unsigned)body;
  }
  unsigned free_slots = 32 - d->dynamic_count;
  for (unsigned i = 0; i < d->dynamic_count; i++)
    free_slots += !d->dynamic_members[i].member.type;
  return at == length && (apply || (new_members + reserved <= free_slots));
}
