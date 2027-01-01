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
static int hand_begin_count, hand_set_count;
static char hand_seen_in_begin[32];
static char hand_saved_name[32];
static int span_begin_count, span_end_count;
static int frame_begin_count, frame_end_count;
static int anc_begin_count, anc_end_count;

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
// Mirrors SCHATTEN.DXR: channel 4's beginSprite swaps channel 5's member to
// "turtle_right_small" and sends #setmynames to channel 5 before the outer
// beginSprite loop reaches channel 5.
static lv_flow_t on_ctrl_begin(lv_runtime_t *r, lv_frame_t *f) {
  lv_t sp5 = lv_make(LV_SPRITE, 5);
  lv_t mem = lv_call(r, f, "member", 1, (lv_t[]){lv_text(r, "turtle_right_small", false)});
  lv_set(r, f, "member", sp5, mem);
  lv_call(r, f, "sendsprite", 2, (lv_t[]){lv_num(5), lv_symbol(r, "setmynames")});
  return LV_RETURN;
}
static lv_flow_t on_hand_begin(lv_runtime_t *r, lv_frame_t *f) {
  hand_begin_count++;
  lv_t me = f->locals[0];
  lv_t sp = lv_make(LV_SPRITE, (int32_t)lv_integer(r, lv_get(r, f, "spritenum", me)));
  lv_set(r, f, "psprite", me, sp);
  lv_set(r, f, "pmymem", me, lv_text(r, "", false));
  lv_t m = lv_get(r, f, "member", sp);
  lv_t nm = lv_get(r, f, "name", m);
  snprintf(hand_seen_in_begin, sizeof(hand_seen_in_begin), "%s", lv_cstr(r, nm));
  return LV_RETURN;
}
static lv_flow_t on_hand_set_names(lv_runtime_t *r, lv_frame_t *f) {
  hand_set_count++;
  lv_t me = f->locals[0];
  lv_t sp = lv_get(r, f, "psprite", me);
  lv_t m = lv_get(r, f, "member", sp);
  lv_t nm = lv_get(r, f, "name", m);
  lv_set(r, f, "pmymem", me, nm);
  snprintf(hand_saved_name, sizeof(hand_saved_name), "%s", lv_cstr(r, nm));
  return LV_RETURN;
}
static lv_flow_t on_span_begin(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  span_begin_count++;
  return LV_RETURN;
}
static lv_flow_t on_span_end(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  span_end_count++;
  return LV_RETURN;
}
static lv_flow_t on_frame_begin(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  frame_begin_count++;
  return LV_RETURN;
}
static lv_flow_t on_frame_end(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  frame_end_count++;
  return LV_RETURN;
}
static lv_flow_t on_anc_begin(lv_runtime_t *r, lv_frame_t *f) {
  anc_begin_count++;
  lv_t anc = lv_instance(r, lv_make(LV_SCRIPT, DG_ID(1, 1, 17)));
  lv_set(r, f, "ancestor", f->locals[0], anc);
  return LV_RETURN;
}
static lv_flow_t on_anc_end(lv_runtime_t *r, lv_frame_t *f) {
  (void)r; (void)f;
  anc_end_count++;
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
    {.name = "beginsprite", .member = 8, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_ctrl_begin},
    {.name = "beginsprite", .member = 9, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_hand_begin},
    {.name = "setmynames", .member = 9, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_hand_set_names},
    {.name = "beginsprite", .member = 14, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_span_begin},
    {.name = "endsprite", .member = 14, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_span_end},
    {.name = "beginsprite", .member = 15, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_frame_begin},
    {.name = "endsprite", .member = 15, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_frame_end},
    {.name = "beginsprite", .member = 16, .cast = "Internal", .kind = "BehaviorScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_anc_begin},
    {.name = "endsprite", .member = 17, .cast = "Internal", .kind = "ParentScript",
     .arguments = 1, .locals = 1, .local_names = me_local, .step = on_anc_end},
};
static const lv_movie_t code = {
    .name = "FLIPPOP.DXR", .count = 14, .handlers = handlers};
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
    // 7: Unnamed text member (like SCHATTEN 1:8 Marker) — member("") must NOT match it.
    {.id = DG_ID(1, 1, 7), .number = 7, .cast = 1, .type = 3, .name = "", .text = "Marker"},
    // 8: Controller behavior (like SCHATTEN Scripts 10 on channel 10).
    {.id = DG_ID(1, 1, 8), .number = 8, .cast = 1, .type = 11, .name = "ctrl"},
    // 9: Hand behavior (like SCHATTEN Scripts 9 on channel 30).
    {.id = DG_ID(1, 1, 9), .number = 9, .cast = 1, .type = 11, .name = "hand"},
    // 10 & 11: Named hand bitmaps.
    {.id = DG_ID(1, 1, 10), .number = 10, .cast = 1, .type = 1, .name = "boxer_left_small",
     .width = 20, .height = 20, .reg_x = 10, .reg_y = 10},
    {.id = DG_ID(1, 1, 11), .number = 11, .cast = 1, .type = 1, .name = "turtle_right_small",
     .width = 20, .height = 20, .reg_x = 10, .reg_y = 10},
    // 12: Unbound D8.5 linked sound stub (authoring path, no packaged asset).
    {.id = DG_ID(1, 1, 12), .number = 12, .cast = 1, .type = 6, .name = "titel_abspann",
     .text = "F:\\Burn\\data\\Global\\globSound:titel_abspann.aif"},
    // 13: Multi-line #text member (like VORSPANN c1#110 / LOGIN c1#13).
    {.id = DG_ID(1, 1, 13), .number = 13, .cast = 1, .type = 3, .name = "title",
     .width = 472, .height = 392, .reg_x = 0, .reg_y = 0, .text = "Die\rGespenster"},
    // 14..17: Multi-span deduplicated sprite behavior, frame behavior, and ancestor-endSprite pair.
    {.id = DG_ID(1, 1, 14), .number = 14, .cast = 1, .type = 11, .name = "span_beh"},
    {.id = DG_ID(1, 1, 15), .number = 15, .cast = 1, .type = 11, .name = "frame_beh"},
    {.id = DG_ID(1, 1, 16), .number = 16, .cast = 1, .type = 11, .name = "anc_beh"},
    {.id = DG_ID(1, 1, 17), .number = 17, .cast = 1, .type = 11, .name = "anc_parent"},
};

static const dg_behavior_t click_beh = {DG_ID(1, 1, 3), ""};
static const dg_behavior_t open_beh = {DG_ID(1, 1, 2), ""};
static const dg_behavior_t ctrl_beh = {DG_ID(1, 1, 8), ""};
static const dg_behavior_t hand_beh = {DG_ID(1, 1, 9), ""};
static const dg_behavior_t span_beh = {DG_ID(1, 1, 14), ""};
static const dg_behavior_t frame_beh = {DG_ID(1, 1, 15), ""};
static const dg_behavior_t anc_beh = {DG_ID(1, 1, 16), ""};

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
    // Frame 4: controller on sprite 4 (ch 9) and hand on sprite 5 (ch 10) enter together.
    {.channel = 9, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 50, .y = 50,
               .width = 20, .height = 20, .blend = 100, .thickness = DG_HAS_BLEND | 1,
               .behaviors = &ctrl_beh, .behavior_count = 1}},
    {.channel = 10, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 80, .y = 50,
               .width = 20, .height = 20, .blend = 100, .thickness = DG_HAS_BLEND | 1,
               .behaviors = &hand_beh, .behavior_count = 1}},
    // Frame 5 (Span A start): sprite 7 (ch 12) uses &span_beh; sprite 8 (ch 13) uses &anc_beh;
    // frame channel 0 uses &frame_beh.
    {.channel = 0, .mask = DG_ALL,
     .value = {.script = DG_ID(1, 1, 15), .behaviors = &frame_beh, .behavior_count = 1}},
    {.channel = 12, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 10, .y = 10,
               .width = 20, .height = 20, .blend = 100, .thickness = DG_HAS_BLEND | 1,
               .behaviors = &span_beh, .behavior_count = 1}},
    {.channel = 13, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 30, .y = 10,
               .width = 20, .height = 20, .blend = 100, .thickness = DG_HAS_BLEND | 1,
               .behaviors = &anc_beh, .behavior_count = 1}},
    // Frame 7 (empty gap between Span A and Span B for sprite 7; frame behavior cleared).
    {.channel = 0, .mask = DG_ALL, .value = {0}},
    {.channel = 12, .mask = DG_ALL, .value = {0}},
    {.channel = 13, .mask = DG_ALL, .value = {0}},
    // Frame 8 (Span B start): sprite 7 reuses the exact same deduplicated &span_beh pointer.
    {.channel = 12, .mask = DG_ALL | DG_SPAN,
     .value = {.member = DG_ID(1, 1, 10), .type = 16, .x = 10, .y = 10,
               .width = 20, .height = 20, .blend = 100, .thickness = DG_HAS_BLEND | 1,
               .behaviors = &span_beh, .behavior_count = 1}},
};
static const dg_frame_t frames[] = {
    {0, 3}, {3, 0}, {3, 1}, {4, 2}, {6, 3}, {9, 0}, {9, 3}, {12, 1}};
static const dg_movie_t movie = {
    .id = 1, .code = &code, .casts = &cast, .cast_count = 1,
    .members = members, .member_count = 17,
    .frames = frames, .frame_count = 8, .deltas = deltas,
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

static const char *missing_stream(void *ctx, const char *name) {
  (void)ctx; (void)name; return NULL;
}

int main(void) {
  wc_init(&compositor, (wc_host_t){.read = read_asset}, 4096);
  dg_init(&director, &values, (dg_platform_t){.stream_name = missing_stream}, NULL, NULL, 0, 42);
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

  // Fractional locH moves the rendered film as well as the hit rectangle.
  lv_t film = lv_make(LV_SPRITE, 3);
  lv_set(&values, NULL, "locH", film, lv_float(20.5));
  wc_render(&compositor, &director, 0, 0, false, 0);
  assert(pixel(19, 10) == 0x302010 && pixel(20, 10) == 0x0000ff);
  assert(pixel(23, 10) == 0x00ff00);
  lv_set(&values, NULL, "locH", film, lv_num(20));
  lv_t button = lv_make(LV_SPRITE, 2);
  lv_set(&values, NULL, "visible", button, lv_num(1));
  assert(dg_hit(&director, 174, 90) == 2);
  lv_set(&values, NULL, "loc", button, lv_point(&values, 200.5, 100.75));
  assert(dg_hit(&director, 174, 90) == 0 && dg_hit(&director, 175, 91) == 2);
  assert(dg_hit(&director, 294, 150) == 2 && dg_hit(&director, 295, 150) == 0);
  lv_set(&values, NULL, "loc", button, lv_point(&values, 10, 2147483648.0));
  assert(values.failed && strstr(values.error, "integer out of range"));
  assert(lv_recover_script(&values));
  lv_set(&values, NULL, "locH", button, lv_float(NAN));
  assert(values.failed && lv_recover_script(&values));
  assert(lv_get(&values, NULL, "locH", button) == lv_num(201));
  assert(lv_get(&values, NULL, "locV", button) == lv_num(101));
  lv_set(&values, NULL, "loc", button, lv_point(&values, 200, 100));
  lv_set(&values, NULL, "visible", button, lv_num(0));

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

  // 3b. Indexed write on an integer-keyed proplist (DACHBODE pUsedChannels[k] = 1).
  lv_t int_pairs[4] = {lv_num(1), lv_num(0), lv_num(2), lv_num(0)};
  lv_t int_plist = lv_list(&values, 4, int_pairs, true);
  lv_index_set(&values, int_plist, lv_num(2), lv_num(1));
  assert(!values.failed);
  assert(lv_integer(&values, lv_index_get(&values, int_plist, lv_num(2))) == 1);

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

  // 5. member("") does not match unnamed authored cast members (native D8.5 schatten-probe).
  lv_t empty_ref = lv_call(&values, &frame, "member", 1, (lv_t[]){lv_text(&values, "", false)});
  assert(!values.failed);
  assert(lv_type(empty_ref) == LV_MEMBER && lv_id(empty_ref) == 0);
  lv_t named_ref = lv_call(&values, &frame, "member", 1, (lv_t[]){lv_text(&values, "turtle_right_small", false)});
  assert(!values.failed);
  assert(lv_type(named_ref) == LV_MEMBER && lv_id(named_ref) == DG_ID(1, 1, 11));

  // 6. On-demand beginSprite flush on sendSprite during an earlier channel's beginSprite
  // (native D8.5 schatten-probe: sp=4 swaps sp=5 member then sends #setmynames).
  assert(dg_seek(&director, 1));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  hand_begin_count = hand_set_count = 0;
  hand_seen_in_begin[0] = hand_saved_name[0] = 0;
  assert(dg_seek(&director, 4));
  assert(dg_tick(&director, 0, 0, false, DG_SERVICE_BUDGET));
  assert(!values.failed);
  assert(hand_begin_count == 1);
  assert(hand_set_count == 1);
  assert(!strcmp(hand_seen_in_begin, "turtle_right_small"));
  assert(!strcmp(hand_saved_name, "turtle_right_small"));
  lv_t sp5_list = values.roots[DG_BEHAVIOR_ROOT + 5];
  lv_t sp5_inst = lv_at(&values, sp5_list, 1);
  lv_t saved_prop = lv_get(&values, NULL, "pmymem", sp5_inst);
  assert(!strcmp(lv_cstr(&values, saved_prop), "turtle_right_small"));

  // 7. D8.5 unbound linked sound cast member (m->asset == NULL, m->text != NULL)
  // must NOT route into D10's stream_name/play_file lookup and fail.
  lv_call(&values, &frame, "puppetsound", 2,
          (lv_t[]){lv_num(1), lv_text(&values, "titel_abspann", false)});
  assert(!values.failed);

  // 8. Score-stretched #text sprite (byte 1 bit 0x80 on VORSPANN f344 / LOGIN f12)
  // keeps its authored member box height rather than clipping to stale 66px score height,
  // while explicit Lingo sprite.height overrides (DG_SIZE) are still respected.
  director.sprites[6] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 13), .type = 16, .x = 167, .y = 51,
                .width = 472, .height = 66, .ink = 36, .blend = 100},
      .visible = true, .stretch = true};
  dg_sprite_changed(&director, 6);
  int tl = 0, tt = 0, tr = 0, tb = 0;
  dg_sprite_bounds(&director, &director.sprites[6], &tl, &tt, &tr, &tb);
  assert(tl == 167 && tt == 51 && tr == 167 + 472 && tb == 51 + 392);
  lv_set(&values, NULL, "height", lv_make(LV_SPRITE, 6), lv_num(120));
  dg_sprite_bounds(&director, &director.sprites[6], &tl, &tt, &tr, &tb);
  assert(tb - tt == 120);

  // 9. Multi-span deduplicated behavior endSprite (HUEHNER/LOGIN/HOF gIdleObj leak),
  // frame-channel (0) endSprite (HUEGEL Game Frame), and ancestor-inherited endSprite.
  span_begin_count = span_end_count = 0;
  frame_begin_count = frame_end_count = 0;
  anc_begin_count = anc_end_count = 0;
  // Enter Span A at frame 5.
  assert(dg_seek(&director, 5));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(!values.failed);
  assert(span_begin_count == 1 && span_end_count == 0);
  assert(frame_begin_count == 1 && frame_end_count == 0);
  assert(anc_begin_count == 1 && anc_end_count == 0);
  // Move inside Span A (frame 5 -> 6 -> 5): same span, no endSprite or extra beginSprite.
  assert(dg_seek(&director, 6));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(dg_seek(&director, 5));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(span_begin_count == 1 && span_end_count == 0);
  assert(frame_begin_count == 1 && frame_end_count == 0);
  assert(anc_begin_count == 1 && anc_end_count == 0);
  // Jump forward directly from Span A (f5) to Span B (f8) reusing &span_beh:
  // Span A's sprite 7, frame 0 behavior, and sprite 8 (via ancestor) must ALL run endSprite!
  assert(dg_seek(&director, 8));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(!values.failed);
  assert(span_end_count == 1 && span_begin_count == 2);
  assert(frame_end_count == 1 && frame_begin_count == 1);
  assert(anc_end_count == 1 && anc_begin_count == 1);
  // Jump backward directly from Span B (f8) back to Span A (f5) reusing &span_beh:
  // Span B's sprite 7 must run endSprite before Span A's beginSprite runs.
  assert(dg_seek(&director, 5));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(!values.failed);
  assert(span_end_count == 2 && span_begin_count == 3);
  assert(frame_begin_count == 2 && frame_end_count == 1);
  assert(anc_begin_count == 2 && anc_end_count == 1);

  // Releasing an empty channel defers the location reset. Later explicit
  // movement and re-puppeting still win over the pending reset.
  for (int i = 15; i <= 17; i++) {
    lv_call(&values, &frame, "puppetsprite", 2, (lv_t[]){lv_num(i), lv_num(1)});
    lv_set(&values, NULL, "locH", lv_make(LV_SPRITE, i), lv_num(81));
    lv_call(&values, &frame, "puppetsprite", 2, (lv_t[]){lv_num(i), lv_num(0)});
    assert(director.sprites[i].value.x == 81);
  }
  lv_set(&values, NULL, "locH", lv_make(LV_SPRITE, 16), lv_num(95));
  lv_call(&values, &frame, "puppetsprite", 2, (lv_t[]){lv_num(17), lv_num(1)});
  assert(dg_seek(&director, director.frame));
  assert(director.sprites[15].value.x == 0 && director.sprites[16].value.x == 95);
  assert(director.sprites[17].puppet && director.sprites[17].value.x == 81);

  // The only live reference to this color is inside a rooted list. Churn
  // through more than the entire handle table, then write via that alias.
  lv_t rgb_args[] = {lv_num(12), lv_num(34), lv_num(56)};
  lv_t paint = lv_call(&values, &frame, "rgb", 3, rgb_args);
  values.roots[DG_SCRATCH_ROOT] = lv_list(&values, 1, &paint, false);
  lv_collect(&values);
  unsigned live = values.object_count;
  for (unsigned i = 0; i < LV_OBJECTS * 2; i++) {
    lv_call(&values, &frame, "rgb", 3, rgb_args);
    if (i % 1024 == 1023) lv_collect(&values);
  }
  assert(!values.failed && values.object_count <= live + 1);
  lv_t alias = lv_at(&values, values.roots[DG_SCRATCH_ROOT], 1);
  lv_set(&values, NULL, "red", alias, lv_float(90.5));
  assert(lv_integer(&values, paint) == 0x5b2238);
  lv_set(&values, NULL, "red", alias, lv_float(NAN));
  assert(values.failed && lv_recover_script(&values));
  assert(lv_integer(&values, paint) == 0x5b2238);
  values.roots[DG_SCRATCH_ROOT] = 0;

  // D7 projector keeps a scripted sprite's instance, location and blend
  // on a rewind inside a span. Reusing the script in another span restarts it.
  dg_films_dispose(&director);
  dg_init_profile(&director, &values, dg_profile_make(700, true, true),
                  (dg_platform_t){0}, NULL, NULL, 0, 42);
  span_begin_count = span_end_count = 0;
  dg_movie_t quiz = movie;
  const dg_frame_t span_frames[] = {{0}, {0}, {0}, {0}, {7, 1}, {0}, {10, 1}, {12, 1}};
  quiz.frames = span_frames;
  assert(dg_enter(&director, &quiz, 5, NULL, 0));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(dg_seek(&director, 6));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  lv_t sprite = lv_make(LV_SPRITE, 7);
  lv_t instances = values.roots[DG_BEHAVIOR_ROOT + 7];
  lv_set(&values, NULL, "locH", sprite, lv_num(37));
  lv_set(&values, NULL, "blend", sprite, lv_num(47));
  for (int i = 0; i < 2; i++) {
    assert(dg_seek(&director, 5));
    assert(dg_service(&director, DG_SERVICE_BUDGET));
    assert(!values.failed);
    assert(span_begin_count == 1 && span_end_count == 0);
    assert(values.roots[DG_BEHAVIOR_ROOT + 7] == instances);
    assert(lv_get(&values, NULL, "locH", sprite) == lv_num(37));
    assert(lv_get(&values, NULL, "blend", sprite) == lv_num(47));
  }
  assert(dg_seek(&director, 8));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(span_begin_count == 2 && span_end_count == 1);
  assert(lv_get(&values, NULL, "blend", sprite) == lv_num(100));
  assert(dg_seek(&director, 5));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(span_begin_count == 3 && span_end_count == 2);
  assert(dg_seek(&director, 7));
  assert(dg_service(&director, DG_SERVICE_BUDGET));
  assert(span_begin_count == 3 && span_end_count == 3);
  assert(!values.failed);

  wc_release(&compositor);
  dg_films_dispose(&director);
  puts("Director 8.5 flipH/flipV bounds, score/film flips, text stretch, span/frame/ancestor endSprite, proplist call and mouseDownScript stopEvent passed");
  return 0;
}
