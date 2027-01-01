// Original 8.5.1r104 observations in cursor-cast-lookup and video-cast-slot.
#include "director.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static dg_runtime_t d;
static lv_runtime_t v;
static unsigned missing;
static void trace(void *ctx, const char *message) {
  (void)ctx;
  if (strstr(message, "BEHAVIOR_MEMBER_ABSENT")) missing++;
  assert(!strstr(message, "CURSOR_MEMBER_"));
}

static const dg_cast_t casts[] = {
    {.name="Internal", .file=1, .cast=1}, {.name="Video", .file=2, .cast=1},
    {.name="Shared", .file=3, .cast=1}};
static const dg_member_t shape = {
    .id=DG_ID(1,1,6), .number=6, .cast=1, .type=8, .name="D64HotSpot"};
static const dg_member_t video = {
    .id=DG_ID(2,1,26), .number=26, .cast=1, .type=10, .name="Clip"};
static const dg_member_t script = {
    .id=DG_ID(4,1,19), .number=19, .cast=1, .type=11, .name="Handler"};
static const dg_member_t bitmaps[] = {
    {.id=DG_ID(3,1,67), .number=67, .cast=1, .type=1, .width=16, .height=16, .name="D64Hotspot"},
    {.id=DG_ID(3,1,68), .number=68, .cast=1, .type=1, .width=16, .height=16, .name="Mask"}};
static const dg_behavior_t gap = {DG_ID(2,1,19), ""};
static const dg_behavior_t outside = {DG_ID(2,1,99), ""};
static const dg_delta_t deltas[] = {
    {.channel=0, .mask=DG_ALL, .value={.script=DG_ID(2,1,19), .behaviors=&gap, .behavior_count=1}},
    {.channel=0, .mask=DG_ALL, .value={.script=DG_ID(2,1,99), .behaviors=&outside, .behavior_count=1}}};
static const dg_frame_t frames[] = {{0,1},{1,1}};
static const lv_movie_t code[] = {{.name="TEST.DXR"},{.name="VIDEO.CST"},{.name="SHARED.CST"}};
static const dg_movie_t movie = {.id=1, .code=code, .tempo=30, .casts=casts, .cast_count=3,
    .members=&shape, .member_count=1, .deltas=deltas, .frames=frames, .frame_count=2};
static const dg_movie_t second = {.id=2, .code=code+1, .casts=casts+1, .cast_count=1,
    .members=&video, .member_count=1};
static const dg_movie_t shared = {.id=3, .code=code+2, .casts=casts+2, .cast_count=1,
    .members=bitmaps, .member_count=2};

static const dg_movie_t *find_movie(void *context, const char *stem, unsigned file) {
  (void)context;
  return (stem ? !strcmp(stem, "video") : file == 2) ? &second : NULL;
}

static lv_t member(int n, int cast) {
  return lv_reference(&v, "member", lv_num(n), cast ? lv_num(cast) : 0);
}
static lv_t cursor(lv_t image, lv_t mask) {
  lv_t sprite = lv_make(LV_SPRITE, 1);
  lv_set(&v, NULL, "cursor", sprite, lv_list(&v, mask ? 2 : 1, (lv_t[]){image,mask}, false));
  assert(!v.failed);
  return lv_get(&v, NULL, "cursor", sprite);
}
static int get_number(lv_t obj, const char *name) {
  return lv_integer(&v, lv_get(&v, NULL, name, obj));
}

int main(void) {
  dg_init(&d, &v, (dg_platform_t){.trace=trace}, NULL, NULL, 0, 1);
  static const lv_movie_t replacement_code = {.name="OTHER.CST"};
  static const dg_cast_t replacement_cast = {.name="Other", .file=4, .cast=1};
  static const dg_movie_t replacement = {.id=4, .code=&replacement_code, .casts=&replacement_cast,
      .cast_count=1, .members=&script, .member_count=1};
  const dg_movie_t *files[] = {&second, &shared, &replacement};
  assert(dg_enter(&d, &movie, 1, files, 3));
  assert(!missing && lv_type(v.roots[DG_BEHAVIOR_ROOT]) == LV_LIST);
  assert(lv_count(&v, v.roots[DG_BEHAVIOR_ROOT]) == 0);
  assert(dg_seek(&d, 2) && missing == 1);

  lv_t local = lv_reference(&v, "member", lv_text(&v, "D64Hotspot", false), 0);
  lv_t image = member(67,3), mask = member(68,3), empty = member(19,2);
  assert(local == member(6,1) && local == member(65542,0));
  assert(get_number(local,"number") == 6);
  assert(get_number(member(26,2),"number") == 131098);
  assert(get_number(image,"number") == 196675 && member(196675,0) == image);
  assert(get_number(empty,"number") == 131091 && member(131091,0) == empty);
  lv_t sprite = lv_make(LV_SPRITE, 1);
  lv_set(&v, NULL, "member", sprite, image);
  assert(get_number(sprite,"castNum") == 196675 && get_number(sprite,"memberNum") == 67);

  lv_set(&v, NULL, "memberNum", sprite, lv_num(65540));
  assert(get_number(sprite,"castNum") == 196612 && get_number(sprite,"memberNum") == 4);
  lv_set(&v, NULL, "memberNum", sprite, lv_num(131098));
  assert(get_number(sprite,"castNum") == 196634);
  lv_set(&v, NULL, "castNum", sprite, lv_num(131098));
  assert(get_number(sprite,"castNum") == 131098);
  lv_set(&v, NULL, "member", sprite, image);
  lv_set(&v, NULL, "cursor", sprite, lv_num(4));
  assert(lv_integer(&v, cursor(local,mask)) == -1);
  lv_t pair = cursor(image,mask);
  assert(lv_count(&v,pair) == 2 && lv_integer(&v,lv_at(&v,pair,1)) == 196675);
  assert(lv_integer(&v,lv_at(&v,pair,2)) == 196676);
  cursor(lv_num(196675),lv_num(196676));
  assert(d.sprites[1].cursor.image == bitmaps[0].id && d.sprites[1].cursor.mask == bitmaps[1].id);
  assert(lv_integer(&v, cursor(empty,mask)) == -1 && !d.sprites[1].cursor.image);
  assert(lv_count(&v, cursor(image,0)) == 1);
  assert(lv_integer(&v,lv_at(&v,cursor(image,local),2)) == 65542);
  assert(lv_integer(&v,lv_at(&v,cursor(image,empty),2)) == 131091);
  d.sprites[1].visible = true;
  d.sprites[1].value.x = d.sprites[1].value.y = 100;
  dg_sprite_changed(&d, 1);
  dg_cursor_t active = dg_cursor_at(&d, 105, 105);
  assert(active.image == bitmaps[0].id && active.mask == 0);
  assert(d.sprites[1].cursor.mask == DG_ID(2,1,19));

  // The same frame attaches a script if the active library fills its gap.
  strcpy(d.cast_swaps[0].name, "Video");
  d.cast_swaps[0].target = &replacement;
  d.cast_swap_count = 1;
  assert(dg_seek(&d, 1));
  assert(lv_count(&v, v.roots[DG_BEHAVIOR_ROOT]) == 1 && missing == 1);
  assert(!v.failed);
  // D8.5 treats a VOID sprite cursor as integer zero, clearing the bitmap pair.
  lv_set(&v, NULL, "cursor", sprite, 0);
  assert(!v.failed && !d.sprites[1].cursor.image && !d.sprites[1].cursor.mask);
  assert(lv_get(&v, NULL, "cursor", sprite) == lv_num(0));

  dg_set_profile(&d, dg_profile_make(800, true, true));
  // D8 returns -1 for an absent image even with a valid mask (cursor-pair).
  lv_t absent = lv_reference(&v, "member", lv_text(&v, "absent", false), 0);
  assert(lv_integer(&v, cursor(absent,mask)) == -1 && !d.sprites[1].cursor.image);
  assert(lv_type(cursor(image,mask)) == LV_LIST);
  // Restoring an external archive must work even when every save binding is in use.
  d.platform.find_movie = find_movie;
  d.cast_store_count = sizeof(d.cast_stores) / sizeof(*d.cast_stores);
  for (unsigned i=0; i<d.cast_store_count; i++) d.cast_stores[i].file = i+10;
  lv_set(&v, NULL, "filename", lv_make(LV_CASTLIB, 2), lv_text(&v, "video", false));
  assert(!v.failed && !d.cast_swap_count);
  assert(d.cast_store_count == sizeof(d.cast_stores) / sizeof(*d.cast_stores));
  for (unsigned i=0; i<d.cast_store_count; i++) assert(d.cast_stores[i].file == i+10);
  puts("D8.5 cast lookup, cursor lists and frame behavior gaps passed");
}
