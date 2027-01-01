// Real headless Mesa OpenGL ES 3.0 vs CPU compositor parity contract tests.
// Compiles and executes the actual GLSL ES 3.00 shaders in gl_renderer.c against
// Mesa llvmpipe and compares every rendered pixel against the CPU compositor.
#define DIRECTOR64_GL_HEADLESS 1
#include "compositor.h"
#include "director_internal.h"
#include "gl_renderer.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { STAGE_W = 160, STAGE_H = 224 };

static uint32_t synthetic_asset(void *ctx, const char *name, uint8_t *out, uint32_t cap) {
  (void)ctx;
  unsigned w = 24, h = 18;
  unsigned depth = 32;
  if (!strcmp(name, "mono1.fdi")) {
    depth = 1;
  } else if (!strcmp(name, "bg.fdi")) {
    w = 64;
    h = 48;
  } else if (!strcmp(name, "tile.fdi")) {
    w = 20;
    h = 16;
  }
  unsigned bytes = 32u + w * h * 4u;
  if (!out)
    return bytes;
  assert(cap >= bytes);
  memset(out, 0, bytes);
  memcpy(out, "FDI2", 4);
  out[4] = (uint8_t)(bytes >> 24);
  out[5] = (uint8_t)(bytes >> 16);
  out[6] = (uint8_t)(bytes >> 8);
  out[7] = (uint8_t)bytes;
  out[8] = (uint8_t)(w >> 8);
  out[9] = (uint8_t)w;
  out[10] = (uint8_t)(h >> 8);
  out[11] = (uint8_t)h;
  out[16] = 1; // RGBA8888 payload
  out[19] = (uint8_t)depth;

  for (unsigned y = 0; y < h; y++) {
    for (unsigned x = 0; x < w; x++) {
      uint8_t *p = out + 32u + (y * w + x) * 4u;
      if (!strcmp(name, "bg.fdi")) {
        p[0] = (uint8_t)(30u + x * 3u);
        p[1] = (uint8_t)(50u + y * 4u);
        p[2] = (uint8_t)(180u - x * 2u);
        p[3] = 255u;
      } else if (!strcmp(name, "matte.fdi")) {
        // Outer white ring (alpha 0) with rich interior gradient and partial alpha seam.
        bool border = x < 2 || y < 2 || x + 2 >= w || y + 2 >= h;
        p[0] = border ? 255u : (uint8_t)(40u + x * 8u);
        p[1] = border ? 255u : (uint8_t)(200u - y * 8u);
        p[2] = border ? 255u : (uint8_t)(60u + ((x + y) * 5u) % 160u);
        p[3] = border ? 0u : ((x == 2 || y == 2) ? 128u : 255u);
      } else if (!strcmp(name, "mask.fdi")) {
        // Full 0..255 soft alpha ramp across x, distinct RGB across y.
        p[0] = (uint8_t)(220u - y * 7u);
        p[1] = (uint8_t)(40u + x * 9u);
        p[2] = (uint8_t)(70u + y * 9u);
        p[3] = (uint8_t)((x * 255u) / (w - 1u));
      } else if (!strcmp(name, "key36.fdi")) {
        // Key color (0x10, 0xf0, 0x20) on checkerboard, foreground colors elsewhere.
        bool key = ((x + y) & 1u) == 0u;
        p[0] = key ? 0x10u : (uint8_t)(180u - x * 4u);
        p[1] = key ? 0xf0u : (uint8_t)(40u + y * 9u);
        p[2] = key ? 0x20u : (uint8_t)(60u + x * 6u);
        p[3] = 255u;
      } else if (!strcmp(name, "mono1.fdi")) {
        // 1-bit monochrome: black pixels (0,0,0) = foreground, white = background.
        bool ink = ((x / 3u + y / 3u) & 1u) == 0u;
        p[0] = ink ? 0u : 255u;
        p[1] = ink ? 0u : 255u;
        p[2] = ink ? 0u : 255u;
        p[3] = 255u;
      } else {
        // Generic textured tile for cache/transform/colorize tests.
        unsigned hash = (unsigned)name[0] * 37u + x * 11u + y * 17u;
        p[0] = (uint8_t)(hash & 255u);
        p[1] = (uint8_t)((hash * 3u + 50u) & 255u);
        p[2] = (uint8_t)((hash * 7u + 120u) & 255u);
        p[3] = (x == 0 && y == 0) ? 0u : 255u;
      }
    }
  }
  return bytes;
}

static bool synthetic_text(void *ctx, const char *text, int w, int h,
                           const wc_text_style_t *style, uint8_t *cov) {
  (void)ctx;
  (void)text;
  (void)style;
  memset(cov, 0, (size_t)w * (size_t)h);
  for (int y = 1; y + 1 < h; y++)
    for (int x = 1; x + 1 < w; x++)
      cov[(size_t)y * (size_t)w + (size_t)x] =
          (uint8_t)(((x * 13 + y * 29) & 3) ? (((x + y) & 1) ? 255u : 140u) : 0u);
  return true;
}

typedef struct {
  unsigned w, h;
  uint8_t y[32 * 24];
  uint8_t u[16 * 12];
  uint8_t v[16 * 12];
  uint32_t rev;
} synth_yuv_t;

static bool synthetic_video_yuv(void *ctx, const dg_runtime_t *owner,
                                unsigned sprite, wc_video_yuv_t *out) {
  (void)owner;
  (void)sprite;
  const synth_yuv_t *v = (const synth_yuv_t *)ctx;
  *out = (wc_video_yuv_t){
      .y = v->y,
      .u = v->u,
      .v = v->v,
      .width = v->w,
      .height = v->h,
      .y_stride = v->w,
      .u_stride = v->w / 2u,
      .v_stride = v->w / 2u,
      .revision = v->rev,
  };
  return true;
}

static bool synthetic_video_frame(void *ctx, const dg_runtime_t *owner,
                                  unsigned sprite, uint32_t *out, uint32_t cap,
                                  unsigned *width, unsigned *height) {
  (void)owner;
  (void)sprite;
  const synth_yuv_t *v = (const synth_yuv_t *)ctx;
  if (cap < v->w * v->h)
    return false;
  for (unsigned y = 0; y < v->h; y++) {
    for (unsigned x = 0; x < v->w; x++) {
      int yv = (int)v->y[y * v->w + x];
      int d = (int)v->u[(y >> 1) * (v->w / 2u) + (x >> 1)] - 128;
      int e = (int)v->v[(y >> 1) * (v->w / 2u) + (x >> 1)] - 128;
      int c = (yv - 16) * 298;
      int r = (c + 409 * e + 128) >> 8;
      int g = (c - 100 * d - 208 * e + 128) >> 8;
      int b = (c + 516 * d + 128) >> 8;
      r = r < 0 ? 0 : (r > 255 ? 255 : r);
      g = g < 0 ? 0 : (g > 255 ? 255 : g);
      b = b < 0 ? 0 : (b > 255 ? 255 : b);
      out[y * v->w + x] = (uint32_t)r | ((uint32_t)g << 8) | ((uint32_t)b << 16) | 0xff000000u;
    }
  }
  *width = v->w;
  *height = v->h;
  return true;
}

typedef struct {
  unsigned mismatched_pixels;
  unsigned max_channel_diff;
  unsigned first_x, first_y;
  uint32_t first_cpu, first_gpu;
} parity_diff_t;

static parity_diff_t compare_buffers(const uint32_t *cpu, const uint32_t *gpu,
                                     unsigned w, unsigned h, unsigned tol) {
  parity_diff_t res = {0};
  for (unsigned y = 0; y < h; y++) {
    for (unsigned x = 0; x < w; x++) {
      uint32_t cp = cpu[(size_t)y * w + x];
      uint32_t gp = gpu[(size_t)y * w + x];
      unsigned dr = (unsigned)abs((int)(cp & 255u) - (int)(gp & 255u));
      unsigned dg = (unsigned)abs((int)((cp >> 8) & 255u) - (int)((gp >> 8) & 255u));
      unsigned db = (unsigned)abs((int)((cp >> 16) & 255u) - (int)((gp >> 16) & 255u));
      unsigned mx = dr > dg ? dr : dg;
      if (db > mx)
        mx = db;
      if (mx > res.max_channel_diff)
        res.max_channel_diff = mx;
      if (mx > tol) {
        if (!res.mismatched_pixels) {
          res.first_x = x;
          res.first_y = y;
          res.first_cpu = cp;
          res.first_gpu = gp;
        }
        res.mismatched_pixels++;
      }
    }
  }
  return res;
}

static void assert_parity(const char *label, const uint32_t *cpu, const uint32_t *gpu,
                          unsigned w, unsigned h, unsigned tol) {
  parity_diff_t d = compare_buffers(cpu, gpu, w, h, tol);
  if (d.mismatched_pixels) {
    fprintf(stderr,
            "FAIL [%s]: %u mismatched pixel(s) (tol=%u, max_diff=%u) first at (%u,%u) "
            "cpu=0x%08x gpu=0x%08x\n",
            label, d.mismatched_pixels, tol, d.max_channel_diff, d.first_x, d.first_y,
            d.first_cpu, d.first_gpu);
    assert(d.mismatched_pixels == 0);
  }
}

static void render_and_check(const char *label, wc_t *cpu_wc, wc_t *gpu_wc,
                             dg_runtime_t *dir, d64_gl_t *gl, int px, int py,
                             bool pointer_shown, unsigned tol) {
  assert(wc_render(cpu_wc, dir, px, py, pointer_shown, 0));
  if (dir->values->failed) fprintf(stderr, "%s CPU: %s\n", label, dir->values->error);
  assert(!dir->values->failed);
  assert(wc_render(gpu_wc, dir, px, py, pointer_shown, 0));
  assert(!dir->values->failed);
  assert(wc_gpu_rendered(gpu_wc));

  // 1. Check scene FBO readback parity against CPU scene buffer.
  uint32_t gpu_scene[STAGE_W * STAGE_H];
  wc_gpu_t g = d64_gl_gpu(gl);
  assert(g.readback_rect(g.ctx, gpu_scene, STAGE_W, 0, 0, STAGE_W, STAGE_H));
  assert_parity(label, cpu_wc->scene, gpu_scene, STAGE_W, STAGE_H, tol);

  // 2. Also check d64_gl_present_readback (PRESENT_VS/FS + CURSOR_VS/FS) against CPU final pixels.
  uint32_t presented[STAGE_W * STAGE_H];
  const wc_gpu_cursor_t *cur =
      (pointer_shown && gpu_wc->gpu_cursor.active) ? &gpu_wc->gpu_cursor : NULL;
  assert(d64_gl_present_readback(gl, true, NULL, NULL, cur, presented));
  char plabel[128];
  snprintf(plabel, sizeof(plabel), "%s (present)", label);
  assert_parity(plabel, cpu_wc->pixels, presented, STAGE_W, STAGE_H, tol);
}

static void clear_sprites(dg_runtime_t *dir) {
  for (unsigned i = 1; i <= 20; i++) {
    memset(&dir->sprites[i], 0, sizeof(dir->sprites[i]));
    dg_sprite_changed(dir, i);
  }
}

static void run_suite(void) {
  static wc_t cpu_wc, gpu_wc;
  static dg_runtime_t dir;
  static lv_runtime_t vals;
  static synth_yuv_t yuv;

  static uint32_t pal[256] = {
      0xffffff, // 0: white
      0x000000, // 1: black
      0x208040, // 2: green
      0xc03010, // 3: red
      0x10f020, // 4: ink36 key
      0x3050e0, // 5: blue
      0xe0c020, // 6: yellow
  };
  static const lv_movie_t code = {.name = "GLESPARITY.DXR"};
  static const dg_cast_t cast = {.name = "Internal", .file = 1, .cast = 1};
  static const dg_frame_t score[] = {{0, 0}};
  static dg_member_t members[] = {
      {.id = DG_ID(1, 1, 1), .number = 1, .cast = 1, .type = 1, .width = 64, .height = 48, .asset = "bg.fdi"},
      {.id = DG_ID(1, 1, 2), .number = 2, .cast = 1, .type = 1, .width = 24, .height = 18, .asset = "matte.fdi"},
      {.id = DG_ID(1, 1, 3), .number = 3, .cast = 1, .type = 1, .width = 24, .height = 18, .asset = "mask.fdi"},
      {.id = DG_ID(1, 1, 4), .number = 4, .cast = 1, .type = 1, .width = 24, .height = 18, .asset = "key36.fdi"},
      {.id = DG_ID(1, 1, 5), .number = 5, .cast = 1, .type = 1, .width = 24, .height = 18, .asset = "mono1.fdi"},
      {.id = DG_ID(1, 1, 6), .number = 6, .cast = 1, .type = 8, .shape = 2, .filled = 1, .pattern = 1},
      {.id = DG_ID(1, 1, 7), .number = 7, .cast = 1, .type = 8, .shape = 1, .filled = 1, .pattern = 1},
      {.id = DG_ID(1, 1, 8), .number = 8, .cast = 1, .type = 3, .width = 48, .height = 14, .text = "HELLO"},
      {.id = DG_ID(1, 1, 9), .number = 9, .cast = 1, .type = 10, .width = 32, .height = 24, .asset = "vid.mpg"},
      {.id = DG_ID(1, 1, 10), .number = 10, .cast = 1, .type = 1, .width = 20, .height = 16, .asset = "tile.fdi"},
  };
  static const dg_movie_t movie = {
      .id = 1,
      .code = &code,
      .casts = &cast,
      .cast_count = 1,
      .members = members,
      .member_count = (unsigned)(sizeof(members) / sizeof(members[0])),
      .frames = score,
      .frame_count = 1,
      .palette = pal,
      .stage_color = 0x245890,
  };

  // Populate synthetic YUV420 frame.
  yuv.w = 32;
  yuv.h = 24;
  yuv.rev = 1;
  for (unsigned y = 0; y < 24; y++)
    for (unsigned x = 0; x < 32; x++)
      yuv.y[y * 32 + x] = (uint8_t)(16u + (x * 6u + y * 2u));
  for (unsigned y = 0; y < 12; y++)
    for (unsigned x = 0; x < 16; x++) {
      yuv.u[y * 16 + x] = (uint8_t)(64u + x * 8u);
      yuv.v[y * 16 + x] = (uint8_t)(192u - y * 10u);
    }

  d64_gl_t *gl = d64_gl_create(16u * 1024u * 1024u);
  assert(gl != NULL);
  assert(d64_gl_prepare_headless(gl, STAGE_W, STAGE_H));

  lv_init(&vals, (lv_services_t){0}, NULL, NULL, 0, 1);
  dg_init(&dir, &vals, (dg_platform_t){0}, NULL, NULL, 0, 1);
  assert(dg_enter(&dir, &movie, 1, NULL, 0));

  wc_host_t host = {
      .ctx = &yuv,
      .read = synthetic_asset,
      .text = synthetic_text,
      .video_frame = synthetic_video_frame,
      .video_yuv = synthetic_video_yuv,
  };
  wc_init_stage(&cpu_wc, host, 8u * 1024u * 1024u, STAGE_W, STAGE_H);
  wc_init_stage(&gpu_wc, host, 8u * 1024u * 1024u, STAGE_W, STAGE_H);
  wc_set_gpu(&gpu_wc, d64_gl_gpu(gl));

  // Case 1: Opaque copy, matte (ink 8), soft mask (ink 9), ink 36 (32-bit key + 1-bit mono).
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 40, .y = 30, .width = 128, .height = 96,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 24, .y = 20, .width = 24, .height = 18,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 3), .type = 16, .x = 60, .y = 20, .width = 24, .height = 18,
                .stretch = 1, .blend = 100, .ink = 9, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[4] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 4), .type = 16, .x = 96, .y = 20, .width = 24, .height = 18,
                .stretch = 1, .blend = 100, .ink = 36, .fore = 1, .back = 4},
      .visible = true, .stretch = true};
  dir.sprites[5] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 5), .type = 16, .x = 128, .y = 20, .width = 24, .height = 18,
                .stretch = 1, .blend = 100, .ink = 36, .fore = 3, .back = 0},
      .visible = true, .stretch = true};
  for (unsigned i = 1; i <= 5; i++)
    dg_sprite_changed(&dir, i);
  // Allow 1-LSB rounding difference between hardware GL blend and integer CPU blend.
  render_and_check("inks_copy_matte_mask_ink36", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // Trails invalidate damage tracking. The retained sprite must appear on
  // both stages and disappear again when the trail is dropped.
  uint32_t before[STAGE_W * STAGE_H];
  memcpy(before, cpu_wc.scene, sizeof(before));
  dir.trails[0].sprite = dir.sprites[2];
  dir.trails[0].channel = 2;
  dir.trails[0].sprite.value.y = 70;
  dir.trails[0].sprite.value.x = 115;
  dir.trails[0].sprite.value.ink = 0;
  dir.trail_count = 1;
  dir.order_valid = false;
  dir.visual_revision++;
  render_and_check("trail", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  assert(memcmp(before, cpu_wc.scene, sizeof(before)) != 0);
  dir.trail_count = 0;
  dir.order_valid = false;
  dir.visual_revision++;
  render_and_check("trail_clear", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  assert(memcmp(before, cpu_wc.scene, sizeof(before)) == 0);

  // The destination may stay still for many ticks after a CPU transition.
  dir.transition_serial++;
  dir.transition_type = 1;
  dir.transition_duration = 30;
  dir.transition_chunk = 1;
  // D5 restores the parent's transition serial on closing a dialog.
  // Reopening can therefore reuse the same serial for a fresh transition.
  for (int pass = 0; pass < 2; ++pass) {
    dir.transition_active = true;
    dir.sprites[2].value.y = 65 + pass * 10;
    dg_sprite_changed(&dir, 2);
    assert(wc_render(&cpu_wc, &dir, 0, 0, false, 0));
    assert(wc_render(&gpu_wc, &dir, 0, 0, false, 0));
    assert(!wc_gpu_rendered(&gpu_wc));
    assert(cpu_wc.transition_previous && gpu_wc.transition_previous);
    dir.transition_active = false;
    render_and_check("transition_end", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
    assert(!cpu_wc.transition_previous && !gpu_wc.transition_previous);
  }

  // A window extending offstage replaces only the visible intersection.
  static const lv_movie_t child_code = {.name="WINDOW.DXR"};
  static const dg_cast_t child_cast = {.name="Internal", .file=2, .cast=1};
  static const dg_movie_t child = {.id=2, .code=&child_code, .casts=&child_cast,
      .cast_count=1, .frames=score, .frame_count=1, .stage_color=0x333333, .tempo=30};
  assert(window_load(&dir, &child));
  dir.window_visible = true;
  memcpy(dir.window_rect, (int[]){-4, 3, 23, 19}, sizeof(dir.window_rect));
  dir.visual_revision++;
  memcpy(before, cpu_wc.scene, sizeof(before));
  render_and_check("clipped_window", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  for (int y = 0; y < STAGE_H; ++y)
    for (int x = 0; x < STAGE_W; ++x) {
      int i = y * STAGE_W + x;
      assert(cpu_wc.scene[i] == ((x < 23 && y >= 3 && y < 19) ? 0xff333333u : before[i]));
    }
  window_dispose(&dir);
  render_and_check("window_close", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  assert(memcmp(before, cpu_wc.scene, sizeof(before)) == 0);

  // Case 2: Partial blend (25%, 50%, 75%) on Copy, Matte, Mask, and Colorize + ink 40/41.
  clear_sprites(&dir);
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 80, .y = 60, .width = 140, .height = 100,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 30, .y = 40, .width = 24, .height = 18,
                .stretch = 1, .blend = 50, .ink = 8, .fore = 1, .back = 0, .thickness = DG_HAS_BLEND},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 3), .type = 16, .x = 65, .y = 40, .width = 24, .height = 18,
                .stretch = 1, .blend = 65, .ink = 9, .fore = 1, .back = 0, .thickness = DG_HAS_BLEND},
      .visible = true, .stretch = true};
  dir.sprites[4] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 100, .y = 40, .width = 20, .height = 16,
                .stretch = 1, .blend = 100, .ink = 0, .flags = 48, .fore_rgb = 0x203090, .back_rgb = 0xe0d080},
      .visible = true, .stretch = true};
  dir.sprites[5] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 40, .y = 80, .width = 20, .height = 16,
                .stretch = 1, .blend = 100, .ink = 40, .flags = 48, .fore_rgb = 0x102030, .back_rgb = 0x80a0c0},
      .visible = true, .stretch = true};
  dir.sprites[6] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 90, .y = 80, .width = 20, .height = 16,
                .stretch = 1, .blend = 100, .ink = 41, .flags = 48, .fore_rgb = 0x102030, .back_rgb = 0x80a0c0},
      .visible = true, .stretch = true};
  for (unsigned i = 1; i <= 6; i++)
    dg_sprite_changed(&dir, i);
  render_and_check("blends_colorize_ink40_41", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // Case 3: Flips (H, V, HV), scale up/down, and stage-edge clipping.
  clear_sprites(&dir);
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 25, .y = 25, .width = 48, .height = 36,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true, .flip_h = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 95, .y = 25, .width = 12, .height = 9,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true, .flip_v = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 3), .type = 16, .x = 5, .y = 95, .width = 36, .height = 28,
                .stretch = 1, .blend = 80, .ink = 9, .fore = 1, .back = 0, .thickness = DG_HAS_BLEND},
      .visible = true, .stretch = true, .flip_h = true, .flip_v = true};
  dir.sprites[4] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 152, .y = 112, .width = 24, .height = 20,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  // Odd-scaled exact-midpoint sprites (e.g. HUEGEL.DXR scaled Mucklas where uv=0.5 exactly).
  dir.sprites[5] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 65, .y = 75, .width = 39, .height = 31,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[6] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 120, .y = 75, .width = 17, .height = 13,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true, .flip_h = true};
  for (unsigned i = 1; i <= 6; i++)
    dg_sprite_changed(&dir, i);
  render_and_check("flips_scaling_clipping", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // Case 3b: Rotated and skewed bitmap quads (tests GPU quad vertex path vs CPU scanline warp).
  clear_sprites(&dir);
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 80, .y = 60, .width = 140, .height = 100,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 50, .y = 55, .width = 32, .height = 24,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0, .rotation = 9000},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 110, .y = 55, .width = 24, .height = 20,
                .stretch = 1, .blend = 75, .ink = 0, .fore = 1, .back = 0,
                .thickness = DG_HAS_BLEND, .rotation = 18000},
      .visible = true, .stretch = true};
  for (unsigned i = 1; i <= 3; i++)
    dg_sprite_changed(&dir, i);
  render_and_check("rotated_quads_90_180", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // Case 4: Hybrid GPU -> CPU-only oval shape -> GPU text + GPU rect -> incremental dirty-rect move.
  clear_sprites(&dir);
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 60, .y = 50, .width = 90, .height = 70,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 6), .type = 16, .x = 65, .y = 55, .width = 40, .height = 30,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 2, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 7), .type = 16, .x = 90, .y = 70, .width = 36, .height = 24,
                .stretch = 1, .blend = 50, .ink = 0, .fore = 3, .back = 0, .thickness = 2 | DG_HAS_BLEND},
      .visible = true, .stretch = true};
  dir.sprites[4] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 8), .type = 16, .x = 80, .y = 40, .width = 48, .height = 14,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[5] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 70, .y = 60, .width = 24, .height = 18,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  for (unsigned i = 1; i <= 5; i++)
    dg_sprite_changed(&dir, i);
  render_and_check("hybrid_gpu_cpu_shapes_text", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // Move sprite 5 to exercise GPU dirty-rect incremental redraw over hybrid scene.
  dir.sprites[5].value.x += 18;
  dir.sprites[5].value.y -= 10;
  dg_sprite_changed(&dir, 5);
  render_and_check("hybrid_incremental_move", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // Case 5: GPU cursor overlay (PRESENT_VS/FS + CURSOR_VS/FS including invert pixels).
  render_and_check("cursor_overlay_default", &cpu_wc, &gpu_wc, &dir, gl, 72, 54, true, 1);
  // Move cursor near edge to test partial clipping of cursor quad.
  render_and_check("cursor_overlay_edge", &cpu_wc, &gpu_wc, &dir, gl, STAGE_W - 5, STAGE_H - 5, true, 1);

  // Case 6: YUV420 video shader (opaque + flipped + translucent).
  clear_sprites(&dir);
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 80, .y = 60, .width = 140, .height = 100,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 9), .type = 16, .x = 40, .y = 50, .width = 64, .height = 48,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 9), .type = 16, .x = 115, .y = 50, .width = 32, .height = 24,
                .stretch = 1, .blend = 60, .ink = 0, .fore = 1, .back = 0, .thickness = DG_HAS_BLEND},
      .visible = true, .stretch = true, .flip_h = true};
  for (unsigned i = 1; i <= 3; i++)
    dg_sprite_changed(&dir, i);
  render_and_check("video_yuv420_shader", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  // D5 native dialogs show the suspended stage outside their inset.
  // This small stage clips both the right and bottom edges.
  static dg_runtime_t parent;
  static lv_runtime_t parent_values;
  dg_profile_t d5 = dg_profile_make(500, false, false);
  dg_init_profile(&parent, &parent_values, d5, (dg_platform_t){0}, NULL, NULL, 0, 1);
  assert(dg_enter(&parent, &movie, 1, NULL, 0));
  dg_profile_t original = dir.profile;
  dg_set_profile(&dir, d5);
  clear_sprites(&dir);
  dir.native_dialog = true;
  dir.suspended_stage = &parent;
  dir.stage_color = 0x333333;
  parent.stage_color = 0x777777;
  render_and_check("d5_dialog", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  for (int y = 0; y < STAGE_H; ++y)
    for (int x = 0; x < STAGE_W; ++x)
      assert(cpu_wc.scene[y * STAGE_W + x] ==
             ((x >= 112 && y >= 100) ? 0xff333333u : 0xff777777u));
  strcpy(dir.alert_text, "Alert");
  dir.alert_until = dir.ticks + 240;
  render_and_check("d5_alert", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  assert(cpu_wc.scene[180 * STAGE_W + 48] == 0xffffffffu);
  dir.ticks = dir.alert_until;
  render_and_check("d5_alert_end", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  assert(cpu_wc.scene[180 * STAGE_W + 48] == 0xff777777u);
  dir.suspended_stage = NULL;
  dir.native_dialog = false;
  dir.stage_color = movie.stage_color;
  dg_set_profile(&dir, original);

  // Case 7: Texture cache eviction under a tight VRAM budget.
  wc_release(&gpu_wc);
  wc_release(&cpu_wc);
  d64_gl_destroy(gl);

  gl = d64_gl_create(4096); // Tiny budget forces eviction between sprites!
  assert(gl != NULL);
  assert(d64_gl_prepare_headless(gl, STAGE_W, STAGE_H));
  wc_init_stage(&cpu_wc, host, 8u * 1024u * 1024u, STAGE_W, STAGE_H);
  wc_init_stage(&gpu_wc, host, 8u * 1024u * 1024u, STAGE_W, STAGE_H);
  wc_set_gpu(&gpu_wc, d64_gl_gpu(gl));
  clear_sprites(&dir);
  for (unsigned i = 1; i <= 5; i++) {
    dir.sprites[i] = (dg_sprite_t){
        .value = {.member = DG_ID(1, 1, i), .type = 16, .x = (int)(20 + i * 24), .y = 50,
                  .width = 24, .height = 18, .stretch = 1, .blend = 100,
                  .ink = (i == 4 ? 36 : i == 2 ? 8 : i == 3 ? 9 : 0),
                  .fore = 1, .back = (i == 4 ? 4 : 0)},
        .visible = true, .stretch = true};
    dg_sprite_changed(&dir, i);
  }
  render_and_check("vram_eviction_round1", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);
  dir.sprites[2].value.y += 12;
  dg_sprite_changed(&dir, 2);
  render_and_check("vram_eviction_round2", &cpu_wc, &gpu_wc, &dir, gl, 0, 0, false, 1);

  wc_release(&gpu_wc);
  wc_release(&cpu_wc);
  d64_gl_destroy(gl);
  dg_films_dispose(&dir);
  dg_images_dispose(&dir);
}

int main(void) {
  run_suite();
  puts("Mesa GLES3 vs CPU parity passed for inks, transforms, trails, windows, dialogs, transitions, cursor, video and eviction");
  return 0;
}
