// Source-free Imaging Lingo regression cases. No authored game scripts/assets.
#include "director.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static lv_runtime_t values;
static dg_runtime_t director;
static const lv_movie_t code = {.name = "IMAGING.DXR"};
static const dg_cast_t casts[] = {{.name="Internal",.file=1,.cast=1}};
static const dg_frame_t frames[] = {{0, 0}};
static uint32_t palette[256];
static unsigned image_reads;
static const double alpha_vertices[] = {-2,-1, 4,-1, -2,5};
static const dg_vector_shape_t alpha_shape = {.vertex_count=3,.vertices=alpha_vertices,
    .stroke_width=2,.stroke=0,.fill=0,.filled=true,.closed=true};
static const dg_vector_shape_t outline_shape = {.vertex_count=3,.vertices=alpha_vertices,
    .stroke_width=2,.stroke=0,.fill=0xffffff,.filled=false,.closed=true};
static const dg_member_t members[] = {
    {.id = DG_ID(1, 1, 1), .number = 1, .cast = 1, .type = 1,
     .width = 4, .height = 2, .name = "source"},
    {.id = DG_ID(1, 1, 2), .number = 2, .cast = 1, .type = 1,
     .width = 1, .height = 1, .name = "destination"},
    {.id = DG_ID(1, 1, 3), .number = 3, .cast = 1, .type = 3,
     .width = 4, .height = 2, .name = "text", .text = "X"},
    {.id = DG_ID(1,1,4), .number = 4, .cast = 1, .type = 7,
     .width = 4, .height = 2, .name = "button", .text = "X"},
    {.id = DG_ID(1,1,5), .number = 5, .cast = 1, .type = 1,
     .source_xtra=2,.vector_shape=&alpha_shape,.width=8,.height=8,.name="solid polygon"},
    {.id = DG_ID(1,1,6), .number = 6, .cast = 1, .type = 1,
     .source_xtra=2,.vector_shape=&outline_shape,.width=8,.height=8,.name="outline polygon"},
};
static const dg_movie_t movie = {
    .code = &code, .id = 1, .tempo = 30, .cast_count = 1,
    .member_count = 6, .frame_count = 1, .casts = casts,
    .members = members, .frames = frames, .palette = palette};
static bool read_image(void *ctx, uint32_t member, dg_pixel_image_t *out) {
  (void)ctx; (void)member;
  image_reads++;
  *out = (dg_pixel_image_t){.width = 4, .height = 2, .depth = 32,
      .pixels = malloc(8 * sizeof(uint32_t)), .use_alpha = true};
  assert(out->pixels);
  for (unsigned i = 0; i < 8; i++) out->pixels[i] = 0xff000000u | i;
  return true;
}
static lv_t call(const char *name, unsigned count, const lv_t *args) {
  lv_frame_t frame = {.movie = &code};
  lv_t value = lv_call(&values, &frame, name, count, args);
  if (values.failed) fprintf(stderr, "failed %s: %s\n", name, values.error);
  assert(!values.failed); return value;
}
static lv_t color(unsigned rgb) { return lv_make(LV_COLOR, rgb); }
static lv_t make(int w, int h, unsigned depth) {
  return call("image", 3, (lv_t[]){lv_num(w), lv_num(h), lv_num(depth)});
}
static lv_t rect(int l, int t, int r, int b) { return lv_rect(&values, l, t, r, b); }
static uint32_t pixel(lv_t image, int x, int y) {
  return (uint32_t)lv_integer(&values, call("getpixel", 3, (lv_t[]){image, lv_num(x), lv_num(y)}));
}
static void setpixel(lv_t image, int x, int y, unsigned rgb) {
  call("setpixel", 4, (lv_t[]){image, lv_num(x), lv_num(y), color(rgb)});
}
static void fill(lv_t image, lv_t box, unsigned rgb) {
  call("fill", 3, (lv_t[]){image, box, color(rgb)});
}
static lv_t option(const char *key, lv_t value) {
  return lv_list(&values, 2, (lv_t[]){lv_symbol(&values, key), value}, true);
}
static lv_t vertex(int x, int y) {
  return option("vertex", lv_point(&values,x,y));
}
static void vector_patches(void) {
  lv_t alpha_member=lv_make(LV_MEMBER,DG_ID(1,1,5));
  lv_t outline_member=lv_make(LV_MEMBER,DG_ID(1,1,6));
  lv_t old=lv_get(&values,NULL,"vertexlist",alpha_member);
  assert(lv_count(&values,old)==3);
  lv_t first=lv_get(&values,NULL,"vertex",lv_at(&values,old,1));
  assert(lv_integer(&values,lv_at(&values,first,1))==-2);
  lv_t corners=lv_list(&values,3,(lv_t[]){vertex(-3,-2),vertex(5,-2),vertex(-3,6)},false);
  lv_set(&values,NULL,"vertexlist",alpha_member,corners);
  lv_set(&values,NULL,"vertexlist",outline_member,corners);
  assert(!values.failed);
  const dg_pixel_image_t *solid=dg_member_image(&director,DG_ID(1,1,5));
  const dg_pixel_image_t *outline=dg_member_image(&director,DG_ID(1,1,6));
  assert(solid&&outline&&solid->width==12&&solid->height==12);
  assert(solid->reg_x==6&&solid->reg_y==6&&solid->use_alpha);
  assert(solid->pixels[3*12+3]>>24==255&&!(solid->pixels[11*12+11]>>24));
  assert(!(outline->pixels[3*12+3]>>24));
  // Generated source geometry survives input-list mutation and getter copies.
  lv_set_at(&values,corners,1,vertex(100,100));
  lv_t got=lv_get(&values,NULL,"vertexlist",alpha_member);
  first=lv_get(&values,NULL,"vertex",lv_at(&values,got,1));
  assert(lv_integer(&values,lv_at(&values,first,1))==-3);
  // Reproduce the puzzle's source-free shape/image/extractAlpha/copyPixels/
  // setAlpha chain. The texture retains its color, the patch corners vanish,
  // and a later polygon edit does not retroactively repaint this patch.
  lv_t texture=make(14,14,32);fill(texture,rect(0,0,14,14),0x20a040);
  lv_t mask=make(14,14,8);
  lv_t drawn=lv_get(&values,NULL,"image",outline_member);
  lv_t shape=lv_get(&values,NULL,"image",alpha_member);
  lv_t coverage=call("extractalpha",1,&shape);
  call("copypixels",4,(lv_t[]){texture,drawn,rect(1,1,13,13),rect(0,0,12,12)});
  call("copypixels",4,(lv_t[]){mask,coverage,rect(1,1,13,13),rect(0,0,12,12)});
  call("setalpha",2,(lv_t[]){texture,mask});
  lv_set(&values,NULL,"usealpha",texture,lv_num(1));
  lv_t saved_alpha=call("extractalpha",1,&texture);
  assert(pixel(saved_alpha,4,4)==0&&pixel(saved_alpha,12,12)==0xffffff);
  assert(pixel(texture,4,4)==0x20a040);
  lv_set(&values,NULL,"vertexlist",alpha_member,lv_list(&values,3,
      (lv_t[]){vertex(0,0),vertex(1,0),vertex(0,1)},false));
  assert(pixel(saved_alpha,4,4)==0);
  // Inserting before [#newCurve] extends the first contour and preserves the separator.
  lv_t new_curve = lv_list(&values, 1, (lv_t[]){lv_symbol(&values, "newcurve")}, false);
  lv_set(&values, NULL, "vertexlist", alpha_member,
         lv_list(&values, 3, (lv_t[]){vertex(0, 0), vertex(6, 0), new_curve}, false));
  assert(!values.failed);
  call("addvertex", 3, (lv_t[]){alpha_member, lv_num(3), lv_point(&values, 0, 6)});
  assert(!values.failed);
  lv_t after_add = lv_get(&values, NULL, "vertexlist", alpha_member);
  assert(lv_count(&values, after_add) == 4);
  lv_t separator = lv_at(&values, after_add, 4);
  assert(lv_count(&values, separator) == 1);
  assert(lv_id(lv_at(&values, separator, 1)) == lv_id(lv_at(&values, new_curve, 1)));
  lv_t third = lv_get(&values, NULL, "vertex", lv_at(&values, after_add, 3));
  assert(lv_integer(&values, lv_at(&values, third, 2)) == 6);
}
int main(void) {
  dg_init(&director, &values, (dg_platform_t){.read_image = read_image}, NULL, NULL, 0, 1);
  assert(dg_enter(&director, &movie, 1, NULL, 0));
  palette[0] = 0xffffff;
  lv_t source = make(4, 2, 32);
  assert(lv_id(lv_get(&values, NULL, "width", source)) == 4);
  assert(pixel(source, 0, 0) == 0xffffff);
  setpixel(source, 0, 0, 0xff0000);
  lv_t duplicate = call("duplicate", 1, &source);
  setpixel(duplicate, 0, 0, 0x0000ff);
  assert(pixel(source, 0, 0) == 0xff0000);
  assert(pixel(duplicate, 0, 0) == 0x0000ff);
  assert(lv_id(call("objectp", 1, &duplicate)) == 1);
  lv_t crop = call("crop", 2, (lv_t[]){source, rect(0, 0, 2, 1)});
  assert(lv_id(lv_get(&values, NULL, "width", crop)) == 2);
  assert(pixel(crop, 0, 0) == 0xff0000);
  setpixel(crop, 0, 0, 0);
  assert(pixel(source, 0, 0) == 0xff0000);
  // Clip a fill without altering pixels outside its rectangle.
  fill(source, rect(-2, -2, 2, 1), 0x00ff00);
  assert(pixel(source, 0, 0) == 0x00ff00 && pixel(source, 3, 0) == 0xffffff);
  // Scalar coordinate overload and geometric fills.
  call("fill", 6, (lv_t[]){source, lv_num(0), lv_num(1), lv_num(4), lv_num(2), color(0xff0000)});
  assert(pixel(source, 3, 1) == 0xff0000);
  lv_t canvas = make(8, 8, 32);
  lv_t oval = lv_list(&values, 4, (lv_t[]){lv_symbol(&values, "shapetype"), lv_symbol(&values, "oval"),
      lv_symbol(&values, "color"), color(0)}, true);
  call("fill", 3, (lv_t[]){canvas, rect(0, 0, 8, 8), oval});
  assert(pixel(canvas, 0, 0) == 0xffffff && pixel(canvas, 4, 4) == 0);
  call("draw", 4, (lv_t[]){canvas, lv_point(&values, 0, 0), lv_point(&values, 7, 7), color(0xff0000)});
  assert(pixel(canvas, 3, 3) == 0xff0000);
  // Copy scaling, clipped destination and overlap all sample stable source pixels.
  lv_t copy = make(4, 2, 32);
  call("copypixels", 4, (lv_t[]){copy, source, rect(0, 0, 4, 2), rect(0, 1, 4, 2)});
  assert(pixel(copy, 3, 0) == 0xff0000);
  setpixel(copy, 0, 0, 0x0000ff);
  call("copypixels", 4, (lv_t[]){copy, copy, rect(1, 0, 4, 1), rect(0, 0, 3, 1)});
  assert(pixel(copy, 1, 0) == 0x0000ff && pixel(copy, 2, 0) == 0xff0000);
  lv_t mask = make(4, 2, 8); fill(mask, rect(0, 0, 2, 2), 0);
  fill(copy, rect(0, 0, 4, 2), 0x0000ff);
  lv_set(&values, NULL, "usealpha", source, lv_num(0));
  call("copypixels", 5, (lv_t[]){copy, source, rect(0, 0, 4, 2), rect(0, 0, 4, 2), option("maskimage", mask)});
  assert(pixel(copy, 0, 0) == 0x00ff00 && pixel(copy, 3, 0) == 0x0000ff);
  // Ink41 scales by background and adds foreground, with distinct
  // RGB values to catch accidentally applying a grayscale tint.
  setpixel(source, 0, 0, 0x0080ff);
  lv_t tint = lv_list(&values, 6, (lv_t[]){lv_symbol(&values, "ink"), lv_num(41),
      lv_symbol(&values, "color"), color(0x201040), lv_symbol(&values, "bgcolor"), color(0xe0f080)}, true);
  call("copypixels", 5, (lv_t[]){copy, source, rect(0, 0, 1, 1), rect(0, 0, 1, 1), tint});
  assert(pixel(copy, 0, 0) == 0x2088bf);
  lv_set(&values, NULL, "ink", tint, lv_num(40));
  call("copypixels", 5, (lv_t[]){copy, source, rect(0, 0, 1, 1), rect(0, 0, 1, 1), tint});
  assert(pixel(copy, 0, 0) == 0x4098ff);
  // Independent projector RGB result: partial blend bypasses the ink and
  // bitwise-colorizes first. Original engine8.5.1r104, Birthday MX9 launcher.
  setpixel(source, 0, 0, 0xff0000);setpixel(copy, 0, 0, 0x0000ff);
  lv_t partial = lv_list(&values, 8, (lv_t[]){lv_symbol(&values,"ink"),lv_num(41),
      lv_symbol(&values,"color"),color(0x14283c),lv_symbol(&values,"bgcolor"),color(0xdcb48c),
      lv_symbol(&values,"blendlevel"),lv_num(128)},true);
  call("copypixels",5,(lv_t[]){copy,source,rect(0,0,1,1),rect(0,0,1,1),partial});
  assert(pixel(copy,0,0)==0x6e149c);
  setpixel(copy,0,0,0x0000ff);lv_set(&values,NULL,"ink",partial,lv_num(35));
  call("copypixels",5,(lv_t[]){copy,source,rect(0,0,1,1),rect(0,0,1,1),partial});
  assert(pixel(copy,0,0)==0x6e149c);
  // Alpha extraction round trips coverage, independently from the source.
  lv_set(&values, NULL, "usealpha", source, lv_num(1));
  call("setalpha", 2, (lv_t[]){source, lv_num(77)});
  lv_t alpha = call("extractalpha", 1, &source);
  assert(pixel(alpha, 0, 0) == 0xb2b2b2);
  call("setalpha", 2, (lv_t[]){copy, alpha});
  lv_t checkalpha = call("extractalpha", 1, &copy);
  assert(pixel(checkalpha, 0, 0) == 0xb2b2b2);
  assert(lv_id(call("setalpha", 2, (lv_t[]){mask, lv_num(128)})) == 0);
  // Picture assignment copies source and changes bounds; later mutations are independent.
  lv_t target = lv_make(LV_MEMBER, DG_ID(1, 1, 2));
  lv_set(&values, NULL, "picture", target, crop);
  assert(!values.failed && dg_member_image(&director, DG_ID(1, 1, 2))->width == 2);
  assert(lv_id(lv_get(&values, NULL, "width", target)) == 2);
  setpixel(crop, 0, 0, 0x123456);
  lv_t assigned = lv_get(&values, NULL, "image", target);
  assert(pixel(assigned, 0, 0) == 0);
  unsigned revision = director.visual_revision;
  setpixel(assigned, 0, 0, 0xabcdef);
  assert(director.visual_revision > revision);
  // Exterior white is transparent in a derived matte; enclosed white is
  // opaque. A later pixel mutation invalidates that cached topology.
  lv_t ring=make(5,5,32);fill(ring,rect(1,1,4,4),0);setpixel(ring,2,2,0xffffff);
  lv_set(&values,NULL,"image",target,ring);
  const dg_pixel_image_t *bound=dg_member_image(&director,DG_ID(1,1,2));
  const uint8_t *matte=dg_image_matte(&director,bound);
  assert(matte && !matte[0] && matte[12]==255);
  assert(dg_image_matte(&director,bound)==matte);
  assigned=lv_get(&values,NULL,"image",target);setpixel(assigned,2,1,0xffffff);
  matte=dg_image_matte(&director,bound);assert(matte && matte[12]==0);
  // Restore the member used by the subsequent collection assertion.
  setpixel(assigned,0,0,0xabcdef);
  // Both stage and text route through owned platform copies.
  lv_t stage = call("crop", 2, (lv_t[]){lv_make(LV_IMAGE, 0), rect(0, 0, 2, 1)});
  assert(pixel(stage, 1, 0) == 0x010000);
  lv_t text = lv_get(&values, NULL, "picture", lv_make(LV_MEMBER, DG_ID(1, 1, 3)));
  assert(pixel(text, 1, 0) == 0x010000);
  // Text and button images both refresh after live text mutations.
  for(unsigned n=3;n<=4;n++) {
    lv_t member=lv_make(LV_MEMBER,DG_ID(1,1,n));
    (void)lv_get(&values,NULL,"image",member);unsigned reads=image_reads;
    lv_set(&values,NULL,"text",member,lv_text(&values,"changed",false));
    (void)lv_get(&values,NULL,"image",member);
    assert(!values.failed&&image_reads==reads+1);
  }
  // Direct stage painting remains available until a normal scene change.
  lv_t stage_ref = lv_make(LV_IMAGE, 0);
  setpixel(stage_ref, 1, 0, 0x123456);
  assert(dg_stage_image(&director) && pixel(stage_ref, 1, 0) == 0x123456);
  director.visual_revision++;
  assert(!dg_stage_image(&director) && pixel(stage_ref, 1, 0) == 0x010000);
  // Reclamation sees a handle nested in an instance/list root across steps.
  values.roots[0] = lv_list(&values, 1, &stage, false);
  for (unsigned i = 0; i < 100; i++) { values.steps++; (void)make(8, 8, 32); }
  stage = lv_at(&values, values.roots[0], 1);
  assert(pixel(stage, 1, 0) == 0x010000);
  assert(pixel(lv_get(&values, NULL, "image", target), 0, 0) == 0xabcdef);
  // member.crop(rect) crops a bitmap cast member in place; member.duplicate(slot)
  // clones its bitmap into a dynamic slot (and safely overwrites on repeat prints).
  {
    lv_t dup_num = call("duplicate", 2, (lv_t[]){target, lv_num(100)});
    assert(!values.failed && lv_numeric(dup_num) == 100);
    lv_t dup_mem = lv_make(LV_MEMBER, DG_ID(1, 1, 100));
    lv_t dup_img = lv_get(&values, NULL, "image", dup_mem);
    assert(pixel(dup_img, 0, 0) == 0xabcdef);
    call("crop", 2, (lv_t[]){dup_mem, rect(0, 0, 3, 2)});
    assert(!values.failed);
    const dg_pixel_image_t *cropped = dg_member_image(&director, DG_ID(1, 1, 100));
    assert(cropped && cropped->width == 3 && cropped->height == 2);
    assert(pixel(lv_get(&values, NULL, "image", dup_mem), 0, 0) == 0xabcdef);
    // Repeat duplicate into the same slot overwrites cleanly (GUTSCHEI.DXR repeat print).
    lv_t dup_again = call("duplicate", 2, (lv_t[]){target, lv_num(100)});
    assert(!values.failed && lv_numeric(dup_again) == 100);
    const dg_pixel_image_t *restored = dg_member_image(&director, DG_ID(1, 1, 100));
    assert(restored && restored->width == 5 && restored->height == 5);
    // member.centerRegPoint re-centers a bitmap's registration point.
    lv_set(&values, NULL, "regpoint", dup_mem, lv_point(&values, 0, 0));
    assert(lv_numeric(lv_get(&values, NULL, "centerregpoint", dup_mem)) == 0);
    lv_set(&values, NULL, "centerregpoint", dup_mem, lv_num(1));
    assert(!values.failed && lv_numeric(lv_get(&values, NULL, "centerregpoint", dup_mem)) == 1);
    lv_t rp = lv_get(&values, NULL, "regpoint", dup_mem);
    assert(lv_integer(&values, lv_at(&values, rp, 1)) == 2 &&
           lv_integer(&values, lv_at(&values, rp, 2)) == 2);
    // copyToClipboard / pasteClipboardInto copy bitmaps and text across members.
    lv_t text_src = lv_make(LV_MEMBER, DG_ID(1, 1, 3));
    lv_t text_dst = lv_make(LV_MEMBER, DG_ID(1, 1, 4));
    lv_set(&values, NULL, "text", text_src, lv_text(&values, "clipboard-copy", false));
    call("copytoclipboard", 1, (lv_t[]){text_src});
    call("pasteclipboardinto", 1, (lv_t[]){text_dst});
    assert(!values.failed && !strcmp(lv_cstr(&values, lv_get(&values, NULL, "text", text_dst)), "clipboard-copy"));
    call("copytoclipboard", 1, (lv_t[]){target});
    call("crop", 2, (lv_t[]){dup_mem, rect(0, 0, 2, 2)});
    call("pasteclipboardinto", 1, (lv_t[]){dup_mem});
    assert(!values.failed && dg_member_image(&director, DG_ID(1, 1, 100))->width == 5);
    // image.floodFill(x, y, color) fills enclosed region without crossing border.
    lv_t bucket = make(5, 5, 32);
    fill(bucket, rect(1, 1, 4, 4), 0x000000);
    setpixel(bucket, 2, 2, 0xffffff);
    call("floodfill", 4, (lv_t[]){bucket, lv_num(2), lv_num(2), color(0xfafa00)});
    assert(!values.failed && pixel(bucket, 2, 2) == 0xfafa00 &&
           pixel(bucket, 1, 1) == 0x000000 && pixel(bucket, 0, 0) == 0xffffff);
    call("floodfill", 3, (lv_t[]){bucket, lv_point(&values, 0, 0), color(0x00ff00)});
    assert(!values.failed && pixel(bucket, 0, 0) == 0x00ff00 && pixel(bucket, 2, 2) == 0xfafa00);
    // member.depth succeeds on untouched bitmap members, and bitmap member.media copies pixels.
    lv_t untouched = lv_make(LV_MEMBER, DG_ID(1, 1, 1));
    assert(!values.failed && lv_integer(&values, lv_get(&values, NULL, "depth", untouched)) == 32);
    lv_set(&values, NULL, "media", dup_mem, lv_get(&values, NULL, "media", untouched));
    assert(!values.failed && dg_member_image(&director, DG_ID(1, 1, 100))->width == 4);
    // image.trimWhiteSpace() crops outer all-white rows/cols and returns 0x0 for all-white.
    lv_t bordered = make(6, 5, 32);
    fill(bordered, rect(0, 0, 6, 5), 0xffffff);
    setpixel(bordered, 2, 1, 0x112233);
    setpixel(bordered, 4, 3, 0x445566);
    lv_t trimmed = call("trimwhitespace", 1, (lv_t[]){bordered});
    assert(!values.failed && lv_type(trimmed) == LV_IMAGE);
    assert(lv_integer(&values, lv_get(&values, NULL, "width", trimmed)) == 3);
    assert(lv_integer(&values, lv_get(&values, NULL, "height", trimmed)) == 3);
    assert(pixel(trimmed, 0, 0) == 0x112233 && pixel(trimmed, 2, 2) == 0x445566);
    lv_t blank = make(4, 4, 32);
    fill(blank, rect(0, 0, 4, 4), 0xffffff);
    lv_t empty_trim = call("trimwhitespace", 1, (lv_t[]){blank});
    assert(!values.failed && lv_type(empty_trim) == LV_IMAGE);
    assert(lv_integer(&values, lv_get(&values, NULL, "width", empty_trim)) == 0);
    assert(lv_integer(&values, lv_get(&values, NULL, "height", empty_trim)) == 0);
    // 1-arg new(#bitmap), 2-arg new(#bitmap, member), and 1-arg new(#vectorShape).
    lv_t dyn_bmp = call("new", 1, (lv_t[]){lv_symbol(&values, "bitmap")});
    assert(!values.failed && lv_type(dyn_bmp) == LV_MEMBER);
    lv_t slot_target = lv_make(LV_MEMBER, DG_ID(1, 1, 120));
    lv_t slot_bmp = call("new", 2, (lv_t[]){lv_symbol(&values, "bitmap"), slot_target});
    assert(!values.failed && lv_type(slot_bmp) == LV_MEMBER && lv_id(slot_bmp) == lv_id(slot_target));
    lv_t dyn_vec = call("new", 1, (lv_t[]){lv_symbol(&values, "vectorshape")});
    assert(!values.failed && lv_type(dyn_vec) == LV_MEMBER);
    lv_t tri = lv_list(&values, 3, (lv_t[]){vertex(0, 0), vertex(4, 0), vertex(0, 4)}, false);
    lv_set(&values, NULL, "vertexlist", dyn_vec, tri);
    assert(!values.failed && lv_count(&values, lv_get(&values, NULL, "vertexlist", dyn_vec)) == 3);
    // move(srcMember, dstMember) clones bitmap and erases dynamic source.
    lv_set(&values, NULL, "image", dyn_bmp, trimmed);
    lv_t move_dst = lv_make(LV_MEMBER, DG_ID(1, 1, 125));
    call("move", 2, (lv_t[]){dyn_bmp, move_dst});
    assert(!values.failed && dg_member_image(&director, DG_ID(1, 1, 125))->width == 3);
  }
  vector_patches();
  dg_images_dispose(&director);
  // D8.0 with full_engine=true (dg_p_d10 && !dg_p_d85, e.g. loewenzahn-5) must
  // support new(#bitmap), new(#font), fontList(), and bitmap erase without dg_p_d85.
  {
    dg_profile_t d8_full = dg_profile_make(800, true, true);
    dg_init_profile(&director, &values, d8_full, (dg_platform_t){.read_image = read_image},
                    NULL, NULL, 0, 1);
    assert(dg_enter(&director, &movie, 1, NULL, 0));
    lv_t bmp = call("new", 1, (lv_t[]){lv_symbol(&values, "bitmap")});
    assert(!values.failed && lv_type(bmp) == LV_MEMBER);
    lv_t fnt = call("new", 2, (lv_t[]){lv_symbol(&values, "font"), lv_make(LV_CASTLIB, 1)});
    assert(!values.failed && lv_type(fnt) == LV_MEMBER);
    lv_t fl = call("fontlist", 1, (lv_t[]){fnt});
    assert(!values.failed && lv_type(fl) == LV_LIST);
    call("erase", 1, (lv_t[]){bmp});
    assert(!values.failed);
    dg_images_dispose(&director);
  }
  // Director 8.0 (d10=false, d85=false) must still expose Imaging Lingo, D7+
  // markerList proplists, shortDate/shortTime, ticks(), and key().
  {
    dg_label_t d8_labels[] = {{.frame = 5, .name = "start"}, {.frame = 40, .name = "hopp"}};
    dg_movie_t d8_movie = movie;
    d8_movie.labels = d8_labels;
    d8_movie.label_count = 2;
    dg_profile_t d8_prof = dg_profile_make(800, false, false);
    dg_init_profile(&director, &values, d8_prof, (dg_platform_t){.read_image = read_image},
                    NULL, NULL, 0, 1);
    assert(dg_enter(&director, &d8_movie, 1, NULL, 0));
    lv_t m1 = lv_make(LV_MEMBER, DG_ID(1, 1, 1));
    lv_t im1 = lv_get(&values, NULL, "image", m1);
    assert(!values.failed && lv_type(im1) == LV_IMAGE);
    assert(lv_type(lv_get(&values, NULL, "paletteref", im1)) == LV_SYMBOL);
    assert(pixel(im1, 1, 0) == 0x010000);
    lv_t ml = lv_get(&values, NULL, "markerlist", (lv_t){0});
    assert(!values.failed && lv_type(ml) == LV_PROPLIST);
    assert(lv_integer(&values, lv_get(&values, NULL, "ticks", (lv_t){0})) ==
           lv_integer(&values, call("ticks", 0, NULL)));
    assert(lv_type(call("key", 0, NULL)) == LV_STRING);
    assert(strlen(lv_cstr(&values, lv_get(&values, NULL, "shortdate", (lv_t){0}))) > 0);
    assert(strlen(lv_cstr(&values, lv_get(&values, NULL, "shorttime", (lv_t){0}))) > 0);
    dg_images_dispose(&director);
  }
  puts("imaging: independent surfaces, mutations, alpha, copies, bounds and lifetime passed");
  return 0;
}
