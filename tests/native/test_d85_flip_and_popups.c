// Native Windows Director 8.5.1r104 contracts (tools/reference/sprite-flip-bounds.lingo)
// and Findus Ghosts popup contracts:
// 1. flipH/flipV reflect around (locH, locV) / regPoint before rotation, while
//    custom_quad keeps its authored vertices untouched.
// 2. Score-authored byte 22 bits DG_FLIP_H (0x20) / DG_FLIP_V (0x40) drive both
//    stage sprites and film-loop children; script flipH/flipV overrides survive
//    in-span rewinds and release on authored changes or puppetSprite(FALSE).
// 3. Lingo call(#handler, propList) dispatches to every proplist value.
// 4. stopEvent inside the mouseDownScript cancels both sprite mouseDown and the
//    matching sprite mouseUp, while passing through when stopEvent is not called.
#include "compositor.h"
#include "director.h"
#include <assert.h>
#include <math.h>
#include <stdio.h>
#include <string.h>

static dg_runtime_t director;
static lv_runtime_t values;
static wc_t compositor;

static int open_order[4];
static int open_count;
static int sprite_down_count, sprite_up_count;
static bool should_stop_event;

static lv_flow_t on_open_popup(lv_runtime_t *r, lv_frame_t *f) {
  lv_t tag = lv_get(r, f, "ptag", f->locals[0]);
  if (open_count < 4)
    open_order[open_count++] = (int)lv_integer(r, tag);
  return LV_RETURN;
}
static lv_flow_t on_sprite_down(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  sprite_down_count++;
  return LV_RETURN;
}
static lv_flow_t on_sprite_up(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  sprite_up_count++;
  return LV_RETURN;
}
static lv_flow_t on_dismiss(lv_runtime_t *r, lv_frame_t *f) {
  if (should_stop_event) {
    lv_call(r, f, "stopevent", 0, NULL);
  }
  return LV_RETURN;
}
static lv_flow_t on_begin(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  return LV_RETURN;
}

static const char *const me_local[] = {"me"};
static const lv_handler_t handlers[] = {
    {.name = "openpopup", .member = 2, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_open_popup},
    {.name = "beginsprite", .member = 2, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_begin},
    {.name = "mousedown", .member = 3, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_sprite_down},
    {.name = "mouseup", .member = 3, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_sprite_up},
    {.name = "dismiss", .member = 4, .cast = "Internal", .kind = "MovieScript",
     .arguments = 0, .locals = 0, .step = on_dismiss},
};
static const lv_movie_t code = {
    .name = "FLIPPOP.DXR", .count = 5, .handlers = handlers};
static const dg_cast_t cast = {.name = "Internal", .file = 1, .cast = 1};
static const uint32_t palette[256] = {[0] = 0xffffff, [1] = 0x000000};

// Film loop with an off-center flipped child bitmap (4x2, reg=(1, 0), red at x=0, green at x=3).
static const dg_film_layer_t film_layers_f0[] = {
    {.channel = 1,
     .value = {.member = DG_ID(1, 1, 5), .type = 16, .x = 20, .y = 10,
               .width = 4, .height = 2, .ink = 0, .blend = 100, .fore = 1, .back = 0,
               .thickness = DG_HAS_BLEND | DG_FLIP_H | 1}}};
static const dg_film_layer_t film_layers_f1[] = {
    {.channel = 1,
     .value = {.member = DG_ID(1, 1, 5), .type = 16, .x = 20, .y = 10,
               .width = 4, .height = 2, .ink = 0, .blend = 100, .fore = 1, .back = 0,
               .thickness = DG_HAS_BLEND | 1}}};
static const dg_film_frame_t film_frames[] = {
    {.count = 1, .layers = film_layers_f0},
    {.count = 1, .layers = film_layers_f1},
};

static dg_member_t members[] = {
    // 1: 120x60 bitmap with off-center regPoint (26, 10) matching sprite-flip-bounds.lingo.
    {.id = DG_ID(1, 1, 1), .number = 1, .cast = 1, .type = 1,
     .width = 120, .height = 60, .reg_x = 26, .reg_y = 10},
    // 2: Behavior script with openPopUp.
    {.id = DG_ID(1, 1, 2), .number = 2, .cast = 1, .type = 11},
    // 3: Behavior script with mouseDown / mouseUp.
    {.id = DG_ID(1, 1, 3), .number = 3, .cast = 1, .type = 11},
    // 4: Movie script with dismiss.
    {.id = DG_ID(1, 1, 4), .number = 4, .cast = 1, .type = 11},
    // 5: 4x2 asymmetric bitmap (reg=(1, 0)): col 0 = red, col 1..2 = blue, col 3 = green.
    {.id = DG_ID(1, 1, 5), .number = 5, .cast = 1, .type = 1,
     .width = 4, .height = 2, .reg_x = 1, .reg_y = 0, .asset = "asym.fdi"},
    // 6: 40x20 film loop containing member 5 (centered reg=(20, 10)).
    {.id = DG_ID(1, 1, 6), .number = 6, .cast = 1, .type = 2,
     .width = 40, .height = 20, .reg_x = 20, .reg_y = 10,
     .film_loop = 1, .film_count = 2, .film_frames = film_frames},
};

static const dg_behavior_t click_beh = {DG_ID(1, 1, 3), ""};
static const dg_behavior_t open_beh = {DG_ID(1, 1, 2), ""};

static const dg_delta_t deltas[] = {
    // Frame 1: sprite 1 has score-authored DG_FLIP_H; sprite 2 has click behavior; sprite 3 has film loop.
    {.channel = 6, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 200, .y = 100,
               .width = 120, .height = 60, .blend = 100,
               .thickness = DG_HAS_BLEND | DG_FLIP_H | 1,
               .behaviors = &open_beh, .behavior_count = 1}},
    {.channel = 7, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 200, .y = 100,
               .width = 120, .height = 60, .blend = 100, .thickness = DG_HAS_BLEND | 1,
               .behaviors = &click_beh, .behavior_count = 1}},
    {.channel = 8, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 6), .type = 16, .x = 20, .y = 10,
               .width = 40, .height = 20, .blend = 100, .thickness = DG_HAS_BLEND | 1}},
    // Frame 3: authored thickness change on sprite 1 clears DG_FLIP_H and sets DG_FLIP_V.
    {.channel = 6, .mask = DG_THICKNESS,
     .value = {.thickness = DG_HAS_BLEND | DG_FLIP_V | 1}},
};
static const dg_frame_t frames[] = {{0, 3}, {3, 0}, {3, 1}};
static const dg_movie_t movie = {
    .id = 1, .code = &code, .casts = &cast, .cast_count = 1,
    .members = members, .member_count = 6,
    .frames = frames, .frame_count = 3, .deltas = deltas,
    .palette = palette, .stage_color = 0x102030, .tempo = 30};

static bool near(float a, float b) { return fabsf(a - b) < 0.01f; }
static void check_quad(const float q[8], const float expected[8]) {
  for (unsigned i = 0; i < 8; i++)
    assert(near(q[i], expected[i]));
}

static uint32_t read_asset(void *ctx, const char *name, uint8_t *out, uint32_t cap) {
  (void)ctx;
  assert(!strcmp(name, "asym.fdi"));
  uint32_t size = 32 + 4 * 2 * 2;
  if (out) {
    assert(cap >= size);
    memset(out, 0, size);
    memcpy(out, "FDI1", 4);
    out[7] = (uint8_t)size;
    out[9] = 4; out[11] = 2; out[16] = 1;
    // RGB5551: col 0 = red (0xf801), col 1..2 = blue (0x003f), col 3 = green (0x07c1)
    const uint16_t row[4] = {0xf801, 0x003f, 0x003f, 0x07c1};
    for (unsigned y = 0; y < 2; y++)
      for (unsigned x = 0; x < 4; x++) {
        uint16_t px = row[x];
        size_t at = 32 + (y * 4 + x) * 2;
        out[at] = (uint8_t)(px >> 8);
        out[at + 1] = (uint8_t)(px & 255);
      }
  }
  return size;
}

static unsigned pixel(unsigned x, unsigned y) {
  return compositor.pixels[y * WC_WIDTH + x] & 0xffffffu;
}

int main(void) {
  wc_init(&compositor, (wc_host_t){.read = read_asset}, 4096);
  dg_init(&director, &values, (dg_platform_t){0}, NULL, NULL, 0, 42);
  assert(dg_enter(&director, &movie, 1, NULL, 0));

  // 1. Score-authored DG_FLIP_H on stage sprite 1 + exact Director 8.5.1r104 quad/bounds.
  dg_sprite_t *s1 = &director.sprites[1];
  assert(s1->flip_h && !s1->flip_v);
  float q[8];
  int l, t, r, b;
  dg_sprite_quad(&director, s1, q);
  check_quad(q, (float[]){226, 90, 106, 90, 106, 150, 226, 150});
  dg_sprite_bounds(&director, s1, &l, &t, &r, &b);
  assert(l == 106 && t == 90 && r == 226 && b == 150);

  // flip(0, 0), flip(0, 1), flip(1, 1), flipH+rot90 (native Windows measurements).
  s1->flip_h = false; s1->flip_v = false;
  dg_sprite_quad(&director, s1, q);
  check_quad(q, (float[]){174, 90, 294, 90, 294, 150, 174, 150});
  s1->flip_v = true;
  dg_sprite_quad(&director, s1, q);
  check_quad(q, (float[]){174, 110, 294, 110, 294, 50, 174, 50});
  s1->flip_h = true;
  dg_sprite_quad(&director, s1, q);
  check_quad(q, (float[]){226, 110, 106, 110, 106, 50, 226, 50});
  s1->flip_v = false; s1->value.rotation = 9000;
  dg_sprite_quad(&director, s1, q);
  check_quad(q, (float[]){210, 126, 210, 6, 150, 6, 150, 126});
  s1->value.rotation = 0;

  // custom_quad + flipH keeps authored vertices untouched.
  s1->custom_quad = true;
  memcpy(s1->quad, (float[]){-100, 0, 0, 0, 0, 50, -100, 50}, sizeof(s1->quad));
  dg_sprite_quad(&director, s1, q);
  check_quad(q, (float[]){100, 100, 200, 100, 200, 150, 100, 150});
  s1->custom_quad = false;

  // Script flipH override survives in-span rewind and releases on authored DG_THICKNESS delta.
  lv_set(&values, NULL, "fliph", lv_make(LV_SPRITE, 1), lv_num(0));
  assert(!s1->flip_h);
  assert(dg_seek(&director, 2));
  assert(dg_seek(&director, 1));
  assert(!s1->flip_h);
  assert(dg_seek(&director, 3));
  assert(!s1->flip_h && s1->flip_v);

  // 2. Score-authored DG_FLIP_H inside a film loop child with off-center regPoint=(1, 0).
  // Unflipped child at x=20 would span [19, 23) with red at x=19, green at x=22.
  // Flipped around x=20, it spans [17, 21) with red at x=20, green at x=17.
  director.sprites[1].visible = false;
  director.sprites[2].visible = false;
  director.sprites[3].film_frame = 0;
  director.visual_revision++;
  wc_render(&compositor, &director, 0, 0, false, 0);
  assert(!values.failed);
  assert(pixel(20, 10) == 0x0000ff); // red (0xRRGGBB in little-endian RGBA is 0x0000ff)
  assert(pixel(17, 10) == 0x00ff00); // green
  assert(pixel(22, 10) == 0x302010); // stage color (vacated unflipped right edge)

  // Advancing to film frame 1 clears DG_FLIP_H -> child moves back to [19, 23).
  director.sprites[3].film_frame = 1;
  director.visual_revision++;
  wc_render(&compositor, &director, 0, 0, false, 0);
  assert(!values.failed);
  assert(pixel(19, 10) == 0x0000ff);
  assert(pixel(22, 10) == 0x00ff00);
  assert(pixel(17, 10) == 0x302010);

  // 3. Lingo call(#openPopUp, propList) dispatches to every proplist value.
  lv_t inst_a = lv_instance(&values, lv_make(LV_SCRIPT, DG_ID(1, 1, 2)));
  lv_t inst_b = lv_instance(&values, lv_make(LV_SCRIPT, DG_ID(1, 1, 2)));
  lv_set(&values, NULL, "ptag", inst_a, lv_num(310));
  lv_set(&values, NULL, "ptag", inst_b, lv_num(311));
  lv_t pairs[4] = {lv_num(310), inst_a, lv_num(311), inst_b};
  lv_t plist = lv_list(&values, 4, pairs, true);
  lv_t sym = lv_symbol(&values, "openpopup");
  lv_frame_t frame = {.movie = &code};
  open_count = 0;
  lv_call(&values, &frame, "call", 2, (lv_t[]){sym, plist});
  assert(!values.failed);
  assert(open_count == 2 && open_order[0] == 310 && open_order[1] == 311);

  // 4. stopEvent inside the mouseDownScript cancels both sprite mouseDown and mouseUp.
  director.sprites[2].visible = true;
  dg_sprite_changed(&director, 2);
  lv_set(&values, NULL, "mousedownscript", (lv_t){0}, lv_text(&values, "dismiss", false));
  should_stop_event = true;
  sprite_down_count = sprite_up_count = 0;
  assert(dg_tick(&director, 200, 110, true, DG_SERVICE_BUDGET));
  assert(dg_tick(&director, 200, 110, false, DG_SERVICE_BUDGET));
  assert(sprite_down_count == 0 && sprite_up_count == 0);

  // Without stopEvent, mouseDownScript passes both mouseDown and mouseUp to the sprite.
  should_stop_event = false;
  assert(dg_tick(&director, 200, 110, true, DG_SERVICE_BUDGET));
  assert(dg_tick(&director, 200, 110, false, DG_SERVICE_BUDGET));
  assert(sprite_down_count == 1 && sprite_up_count == 1);

  wc_release(&compositor);
  dg_films_dispose(&director);
  puts("Director 8.5 flipH/flipV bounds, score/film flips, proplist call and mouseDownScript stopEvent passed");
  return 0;
}
