// Mask9 hot-path and damage-rectangle cost regression: a Findus-style 800x600
// scene with full-stage Mask9 rain layers behind and in front of moving small
// sprites must stay on the fast Mask9 kernel and raster-aligned film axes, and
// ghost-only redraws must only recomposite the disjoint dirty rectangles.
#include "compositor.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define ID(n) DG_ID(1, 1, n)

enum {
  GHOST_W = 96,
  GHOST_H = 112,
};

static wc_t optimized, reference, no_damage;
static dg_runtime_t director;
static lv_runtime_t values;
static const lv_movie_t code = {.name = "LOGIN.DXR"};
static const dg_cast_t cast = {.name = "Internal", .file = 1, .cast = 1};
static const dg_frame_t score = {0};
static const uint32_t palette[256] = {0xffffff, 0x000000, 0x336699, 0x99ccff};

static const dg_film_layer_t rain_back_layers[2] = {
    {.channel = 1,
     .value = {.member = ID(2),
               .type = 16,
               .x = 0,
               .y = 0,
               .width = WC_WIDTH,
               .height = WC_HEIGHT,
               .stretch = 1,
               .fore = 1,
               .blend = 65,
               .ink = 9,
               .thickness = DG_HAS_BLEND}},
    {.channel = 1,
     .value = {.member = ID(4),
               .type = 16,
               .x = 0,
               .y = 0,
               .width = WC_WIDTH,
               .height = WC_HEIGHT,
               .stretch = 1,
               .fore = 1,
               .blend = 65,
               .ink = 9,
               .thickness = DG_HAS_BLEND}},
};
static const dg_film_frame_t rain_back_frames[2] = {
    {1, &rain_back_layers[0]},
    {1, &rain_back_layers[1]},
};

static const dg_film_layer_t rain_front_layers[2] = {
    {.channel = 1,
     .value = {.member = ID(4),
               .type = 16,
               .x = 0,
               .y = 0,
               .width = WC_WIDTH,
               .height = WC_HEIGHT,
               .stretch = 1,
               .fore = 1,
               .blend = 55,
               .ink = 9,
               .thickness = DG_HAS_BLEND}},
    {.channel = 1,
     .value = {.member = ID(2),
               .type = 16,
               .x = 0,
               .y = 0,
               .width = WC_WIDTH,
               .height = WC_HEIGHT,
               .stretch = 1,
               .fore = 1,
               .blend = 55,
               .ink = 9,
               .thickness = DG_HAS_BLEND}},
};
static const dg_film_frame_t rain_front_frames[2] = {
    {1, &rain_front_layers[0]},
    {1, &rain_front_layers[1]},
};

static const dg_text_style_t label_font = {
    .font_name = "Test", .font_id = 1, .size = 12, .ascent = 10, .line_height = 14};

static const dg_member_t members[] = {
    // 1: Full-stage opaque background.
    {.id = ID(1),
     .number = 1,
     .cast = 1,
     .type = 1,
     .width = WC_WIDTH,
     .height = WC_HEIGHT,
     .asset = "bg.fdi"},
    // 2 + 3: Rain frame A + Mask9 mask.
    {.id = ID(2),
     .number = 2,
     .cast = 1,
     .type = 1,
     .width = WC_WIDTH,
     .height = WC_HEIGHT,
     .asset = "rain_a.fdi"},
    {.id = ID(3),
     .number = 3,
     .cast = 1,
     .type = 1,
     .width = WC_WIDTH,
     .height = WC_HEIGHT,
     .asset = "rain_mask_a.fdi"},
    // 4 + 5: Rain frame B + Mask9 mask.
    {.id = ID(4),
     .number = 4,
     .cast = 1,
     .type = 1,
     .width = WC_WIDTH,
     .height = WC_HEIGHT,
     .asset = "rain_b.fdi"},
    {.id = ID(5),
     .number = 5,
     .cast = 1,
     .type = 1,
     .width = WC_WIDTH,
     .height = WC_HEIGHT,
     .asset = "rain_mask_b.fdi"},
    // 6 + 7: Small ghost bitmap + Mask9 mask.
    {.id = ID(6),
     .number = 6,
     .cast = 1,
     .type = 1,
     .width = GHOST_W,
     .height = GHOST_H,
     .asset = "ghost.fdi"},
    {.id = ID(7),
     .number = 7,
     .cast = 1,
     .type = 1,
     .width = GHOST_W,
     .height = GHOST_H,
     .asset = "ghost_mask.fdi"},
    // 8: Back rain film loop (2 frames, full stage, integer offset).
    {.id = ID(8),
     .number = 8,
     .cast = 1,
     .type = 2,
     .width = WC_WIDTH + 2,
     .height = WC_HEIGHT,
     .reg_x = (WC_WIDTH + 2) / 2,
     .reg_y = WC_HEIGHT / 2,
     .film_left = -2,
     .film_count = 2,
     .film_frames = rain_back_frames},
    // 9: Front rain film loop (in front of ghosts, so prefix cache alone cannot skip it).
    {.id = ID(9),
     .number = 9,
     .cast = 1,
     .type = 2,
     .width = WC_WIDTH + 2,
     .height = WC_HEIGHT,
     .reg_x = (WC_WIDTH + 2) / 2,
     .reg_y = WC_HEIGHT / 2,
     .film_left = -2,
     .film_count = 2,
     .film_frames = rain_front_frames},
    // 10: Static text label (must not force full-stage redraws).
    {.id = ID(10),
     .number = 10,
     .cast = 1,
     .type = 3,
     .width = 160,
     .height = 20,
     .text = "Findus",
     .text_style = &label_font},
};

static const dg_movie_t movie = {
    .id = 1,
    .code = &code,
    .casts = &cast,
    .cast_count = 1,
    .members = members,
    .member_count = sizeof(members) / sizeof(*members),
    .frames = &score,
    .frame_count = 1,
    .palette = palette,
    .stage_color = 0x1a2838,
};

static uint32_t write_fdi32(uint8_t *out, uint32_t cap, unsigned w, unsigned h,
                            const char *name) {
  uint32_t n = 32u + w * h * 4u;
  if (!out)
    return n;
  assert(cap >= n);
  memset(out, 0, 32);
  memcpy(out, "FDI2", 4);
  out[4] = (uint8_t)(n >> 24);
  out[5] = (uint8_t)(n >> 16);
  out[6] = (uint8_t)(n >> 8);
  out[7] = (uint8_t)n;
  out[8] = (uint8_t)(w >> 8);
  out[9] = (uint8_t)w;
  out[10] = (uint8_t)(h >> 8);
  out[11] = (uint8_t)h;
  out[16] = 1;
  out[19] = 32;
  bool is_mask = strstr(name, "mask") != NULL;
  bool is_bg = !strcmp(name, "bg.fdi");
  bool is_rain_b = !strcmp(name, "rain_b.fdi") || !strcmp(name, "rain_mask_b.fdi");
  for (unsigned y = 0; y < h; y++) {
    for (unsigned x = 0; x < w; x++) {
      uint8_t *p = out + 32u + ((size_t)y * w + x) * 4u;
      if (is_bg) {
        p[0] = (uint8_t)(24 + (x & 63));
        p[1] = (uint8_t)(38 + (y & 63));
        p[2] = (uint8_t)(54 + ((x + y) & 31));
        p[3] = 255;
      } else if (is_mask) {
        // Non-trivial soft grayscale mask across the full sprite.
        unsigned phase = is_rain_b ? 73u : 19u;
        uint8_t v = (uint8_t)(28 + ((x * 5u + y * 3u + phase) % 200u));
        p[0] = p[1] = p[2] = v;
        p[3] = 255;
      } else if (!strcmp(name, "ghost.fdi")) {
        p[0] = (uint8_t)(180 + ((x * 3u) & 63));
        p[1] = (uint8_t)(200 + ((y * 2u) & 47));
        p[2] = (uint8_t)(220 + ((x + y) & 31));
        p[3] = 255;
      } else {
        unsigned shift = is_rain_b ? 40u : 0u;
        p[0] = (uint8_t)(110 + ((x + shift) & 63));
        p[1] = (uint8_t)(140 + ((y + shift) & 63));
        p[2] = (uint8_t)(190 + ((x + y) & 31));
        p[3] = 255;
      }
    }
  }
  return n;
}

static uint32_t read_asset(void *ctx, const char *name, uint8_t *out,
                           uint32_t cap) {
  (void)ctx;
  if (!strcmp(name, "ghost.fdi") || !strcmp(name, "ghost_mask.fdi"))
    return write_fdi32(out, cap, GHOST_W, GHOST_H, name);
  return write_fdi32(out, cap, WC_WIDTH, WC_HEIGHT, name);
}

static bool raster_text(void *ctx, const char *text, int width, int height,
                        const wc_text_style_t *style, uint8_t *coverage) {
  (void)ctx;
  (void)text;
  (void)style;
  for (int y = 2; y < height - 2 && y < 14; y++)
    for (int x = 4; x < width - 4 && x < 72; x += 2)
      coverage[(size_t)y * (size_t)width + (size_t)x] = 220;
  return true;
}

static void render_and_check(int cx, int cy, bool cursor_shown) {
  wc_render(&optimized, &director, cx, cy, cursor_shown, 0);
  wc_render(&reference, &director, cx, cy, cursor_shown, 0);
  if (values.failed)
    fprintf(stderr, "%s\n", values.error);
  assert(!values.failed);
  assert(memcmp(optimized.scene, reference.scene, sizeof(optimized.scene)) == 0);
  assert(memcmp(optimized.pixels, reference.pixels, sizeof(optimized.pixels)) == 0);
}

int main(void) {
  dg_init(&director, &values, (dg_platform_t){0}, NULL, NULL, 0, 1);
  assert(dg_enter(&director, &movie, 1, NULL, 0));

  wc_host_t host = {.read = read_asset, .text = raster_text};
  wc_init(&optimized, host, 32 * 1024 * 1024);
  wc_init(&reference, host, 32 * 1024 * 1024);
  wc_init(&no_damage, host, 32 * 1024 * 1024);
  wc_cache_enabled(&reference, false);
  no_damage.damage_disabled = true;

  // Channel 1: Full-stage background.
  director.sprites[1] = (dg_sprite_t){
      .visible = true,
      .stretch = true,
      .value = {.member = ID(1),
                .type = 16,
                .width = WC_WIDTH,
                .height = WC_HEIGHT,
                .stretch = 1,
                .blend = 100}};
  // Channel 2: Full-stage Mask9 back rain film loop.
  director.sprites[2] = (dg_sprite_t){
      .visible = true,
      .stretch = true,
      .value = {.member = ID(8),
                .type = 16,
                .x = WC_WIDTH / 2,
                .y = WC_HEIGHT / 2,
                .width = WC_WIDTH + 2,
                .height = WC_HEIGHT,
                .stretch = 1,
                .blend = 100}};
  // Channel 3: Left ghost (Mask9).
  director.sprites[3] = (dg_sprite_t){
      .visible = true,
      .stretch = true,
      .value = {.member = ID(6),
                .type = 16,
                .x = 40,
                .y = 120,
                .width = GHOST_W,
                .height = GHOST_H,
                .stretch = 1,
                .ink = 9,
                .blend = 78,
                .thickness = DG_HAS_BLEND}};
  // Channel 4: Right ghost (Mask9) on opposite side of the stage.
  director.sprites[4] = (dg_sprite_t){
      .visible = true,
      .stretch = true,
      .value = {.member = ID(6),
                .type = 16,
                .x = 600,
                .y = 280,
                .width = GHOST_W,
                .height = GHOST_H,
                .stretch = 1,
                .ink = 9,
                .blend = 62,
                .thickness = DG_HAS_BLEND}};
  // Channel 5: Full-stage Mask9 front rain film loop (above ghosts!).
  director.sprites[5] = (dg_sprite_t){
      .visible = true,
      .stretch = true,
      .value = {.member = ID(9),
                .type = 16,
                .x = WC_WIDTH / 2,
                .y = WC_HEIGHT / 2,
                .width = WC_WIDTH + 2,
                .height = WC_HEIGHT,
                .stretch = 1,
                .blend = 100}};
  // Channel 6: Static text label.
  director.sprites[6] = (dg_sprite_t){
      .visible = true,
      .value = {.member = ID(10),
                .type = 16,
                .x = 320,
                .y = 20,
                .width = 160,
                .height = 20,
                .blend = 100}};
  for (unsigned ch = 1; ch <= 6; ch++)
    dg_sprite_changed(&director, ch);

  // Initial full-stage render (populates scene & damage snapshot).
  render_and_check(100, 100, true);
  wc_render(&no_damage, &director, 100, 100, true, 0);
  assert(memcmp(no_damage.pixels, reference.pixels, sizeof(reference.pixels)) == 0);

  uint64_t stage_pixels = (uint64_t)WC_WIDTH * WC_HEIGHT;
  assert(optimized.work.mask_ink_pixels >= 2 * stage_pixels);
  assert(optimized.work.mask_ink_fallback_pixels == 0);
  assert(optimized.work.per_pixel_film_pixels == 0);
  assert(reference.work.mask_ink_pixels >= 2 * stage_pixels);
  assert(reference.work.mask_ink_fallback_pixels == 0);
  assert(reference.work.per_pixel_film_pixels == 0);

  // 12-frame LOGIN.DXR cadence: 3 ghost-only 30 Hz frames per 1 rain-advance
  // 10 Hz frame. On ghost-only frames, damage rects must avoid full-stage
  // Mask9 recomposites even though rain_front sits in front of the ghosts.
  uint64_t ghost_only_opt_bitmap = 0;
  uint64_t ghost_only_ref_bitmap = 0;
  uint64_t ghost_only_opt_mask = 0;
  uint64_t ghost_only_ref_mask = 0;
  uint64_t ghost_only_nodmg_mask = 0;
  unsigned ghost_only_count = 0;

  for (unsigned step = 1; step <= 12; step++) {
    director.sprites[3].value.x = (int16_t)(40 + (int)(step * 7));
    director.sprites[3].value.y = (int16_t)(120 + (int)((step & 3) * 5));
    director.sprites[4].value.x = (int16_t)(600 - (int)(step * 6));
    director.sprites[4].value.y = (int16_t)(280 - (int)((step & 3) * 4));
    dg_sprite_changed(&director, 3);
    dg_sprite_changed(&director, 4);

    bool rain_step = (step % 4) == 0;
    if (rain_step) {
      director.sprites[2].film_frame = (director.sprites[2].film_frame + 1) & 1u;
      director.sprites[5].film_frame = (director.sprites[5].film_frame + 1) & 1u;
      dg_sprite_changed(&director, 2);
      dg_sprite_changed(&director, 5);
    }

    uint64_t opt_bmp_before = optimized.work.bitmap_pixels;
    uint64_t ref_bmp_before = reference.work.bitmap_pixels;
    uint64_t opt_mask_before = optimized.work.mask_ink_pixels;
    uint64_t ref_mask_before = reference.work.mask_ink_pixels;
    uint64_t opt_dmg_frames_before = optimized.work.damage_frames;
    uint64_t nodmg_mask_before = no_damage.work.mask_ink_pixels;

    render_and_check(100 + (int)step * 5, 100 + (int)step * 3, true);
    wc_render(&no_damage, &director, 100 + (int)step * 5, 100 + (int)step * 3, true, 0);
    assert(memcmp(no_damage.pixels, reference.pixels, sizeof(reference.pixels)) == 0);

    uint64_t opt_bmp = optimized.work.bitmap_pixels - opt_bmp_before;
    uint64_t ref_bmp = reference.work.bitmap_pixels - ref_bmp_before;
    uint64_t opt_mask = optimized.work.mask_ink_pixels - opt_mask_before;
    uint64_t ref_mask = reference.work.mask_ink_pixels - ref_mask_before;
    uint64_t nodmg_mask = no_damage.work.mask_ink_pixels - nodmg_mask_before;

    assert(optimized.work.mask_ink_fallback_pixels == 0);
    assert(optimized.work.per_pixel_film_pixels == 0);
    assert(reference.work.mask_ink_fallback_pixels == 0);
    assert(reference.work.per_pixel_film_pixels == 0);

    if (!rain_step) {
      assert(optimized.work.damage_frames == opt_dmg_frames_before + 1);
      // Both ghosts together move inside < 8% of the stage; total Mask9 work
      // must stay well under 20% of the full-stage uncached work.
      assert(opt_bmp * 5 < ref_bmp);
      assert(opt_mask * 5 < ref_mask);
      // Without damage rects, rain_front alone forces full-stage Mask9 work.
      assert(nodmg_mask >= stage_pixels);
      ghost_only_opt_bitmap += opt_bmp;
      ghost_only_ref_bitmap += ref_bmp;
      ghost_only_opt_mask += opt_mask;
      ghost_only_ref_mask += ref_mask;
      ghost_only_nodmg_mask += nodmg_mask;
      ghost_only_count++;
    } else {
      // Full-stage rain change must cleanly fall back to full-stage redraw.
      assert(optimized.work.damage_frames == opt_dmg_frames_before);
    }
  }
  assert(ghost_only_count == 9);
  assert(optimized.work.damage_frames == 9);
  assert(optimized.work.damage_pixels > 0);
  assert(ghost_only_opt_mask * 5 < ghost_only_nodmg_mask);

  // Edge cases: overlapping Mask9 ghosts (must merge rects with zero double
  // blending), stage-edge clipping, > WC_DAMAGE_RECTS simultaneous movers,
  // hide/show transitions, and background stage_color change.
  director.sprites[3].value.x = 340;
  director.sprites[3].value.y = 220;
  director.sprites[4].value.x = 370;
  director.sprites[4].value.y = 240;
  dg_sprite_changed(&director, 3);
  dg_sprite_changed(&director, 4);
  render_and_check(360, 230, true);

  // Move partially off all four edges.
  director.sprites[3].value.x = -32;
  director.sprites[3].value.y = -24;
  director.sprites[4].value.x = WC_WIDTH - 40;
  director.sprites[4].value.y = WC_HEIGHT - 50;
  dg_sprite_changed(&director, 3);
  dg_sprite_changed(&director, 4);
  render_and_check(0, 0, false);

  // Five simultaneous small sprites (exceeds WC_DAMAGE_RECTS = 4) exercising
  // minimum-waste merging and disjoint re-insertion.
  for (unsigned ch = 7; ch <= 9; ch++) {
    director.sprites[ch] = (dg_sprite_t){
        .visible = true,
        .stretch = true,
        .value = {.member = ID(6),
                  .type = 16,
                  .x = (int16_t)(120 + (ch - 7) * 180),
                  .y = (int16_t)(80 + (ch - 7) * 140),
                  .width = 48,
                  .height = 48,
                  .stretch = 1,
                  .ink = 9,
                  .blend = 70,
                  .thickness = DG_HAS_BLEND}};
    dg_sprite_changed(&director, ch);
  }
  render_and_check(200, 200, false);
  for (unsigned ch = 7; ch <= 9; ch++) {
    director.sprites[ch].value.x += 18;
    director.sprites[ch].value.y += 12;
    dg_sprite_changed(&director, ch);
  }
  director.sprites[3].value.x = 20;
  director.sprites[3].value.y = 420;
  director.sprites[4].value.x = 680;
  director.sprites[4].value.y = 40;
  dg_sprite_changed(&director, 3);
  dg_sprite_changed(&director, 4);
  render_and_check(210, 210, false);

  // Hide and re-show a ghost.
  director.sprites[4].visible = false;
  dg_sprite_changed(&director, 4);
  render_and_check(210, 210, false);
  director.sprites[4].visible = true;
  dg_sprite_changed(&director, 4);
  render_and_check(210, 210, false);

  // Hide full-stage background and change stage_color (must invalidate damage).
  director.sprites[1].visible = false;
  dg_sprite_changed(&director, 1);
  render_and_check(0, 0, false);
  director.stage_color = 0x553311;
  director.visual_revision++;
  render_and_check(0, 0, false);

  assert(optimized.work.mask_ink_fallback_pixels == 0);
  assert(optimized.work.per_pixel_film_pixels == 0);

  printf("mask-ink & damage rects: ghost-only bitmap %llu vs %llu (%.1fx), "
         "Mask9 %llu vs %llu (%.1fx), 0 fallbacks, exact pixels passed\n",
         (unsigned long long)ghost_only_opt_bitmap,
         (unsigned long long)ghost_only_ref_bitmap,
         (double)ghost_only_ref_bitmap / (double)ghost_only_opt_bitmap,
         (unsigned long long)ghost_only_opt_mask,
         (unsigned long long)ghost_only_ref_mask,
         (double)ghost_only_ref_mask / (double)ghost_only_opt_mask);

  wc_release(&optimized);
  wc_release(&reference);
  wc_release(&no_damage);
  dg_films_dispose(&director);
  dg_images_dispose(&director);
  return 0;
}
