// Source-free live vector field feedback: resize an authored rectangle and
// change stroke/fill before and after placement without recoloring snapshots.
#include "compositor.h"
#include "director_internal.h"
#include "flash_runtime.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
static lv_runtime_t values;
static dg_runtime_t director;
static wc_t cached,uncached;
static const lv_movie_t code={.name="VECTORSTYLE.DXR"};
static const dg_cast_t cast={.name="Internal",.file=1,.cast=1};
static const double points[]={-6,-4,6,-4,6,4,-6,4};
static const dg_vector_shape_t shape={.vertex_count=4,.vertices=points,.stroke_width=2,
 .stroke=0x112233,.fill=0x334455,.closed=true,.filled=true};
static const dg_vector_shape_t fixed_shape={.vertex_count=4,.vertices=points,.stroke_width=2,
 .stroke=0xff0000,.fill=0xffffff,.closed=true,.filled=true,.fixed_reg_point=true};
static const dg_film_layer_t flash_layer={
 .channel=1,.asset="flash-white.fdi",.name="card",.placement_generation=1,
 .value={.width=8,.height=8,.blend=100}};
static const dg_film_frame_t flash_frame={1,&flash_layer};
static const dg_flash_clip_t flash_clip={.id=0,.frame_count=1};
static const dg_member_t members[]={
 {.id=DG_ID(1,1,1),.number=1,.cast=1,.type=1,.source_xtra=2,
  .name="Field",.asset="must-not-read.fdi",.width=16,.height=12,.reg_x=8,.reg_y=6,.vector_shape=&shape},
 {.id=DG_ID(1,1,2),.number=2,.cast=1,.type=1,.source_xtra=2,
  .name="Fixed",.asset="vec-white.fdi",.width=8,.height=8,.reg_x=2,.reg_y=2,.vector_shape=&fixed_shape},
 {.id=DG_ID(1,1,3),.number=3,.cast=1,.type=1,.source_xtra=1,
  .name="StaticFlash",.asset="flash-white.fdi",.width=8,.height=8,.reg_x=0,.reg_y=0},
 {.id=DG_ID(1,1,4),.number=4,.cast=1,.type=2,.source_xtra=1,
  .name="LiveFlash",.width=8,.height=8,.reg_x=0,.reg_y=0,.film_count=1,.film_frames=&flash_frame,
  .flash_version=7,.flash_clip_count=1,.flash_clips=&flash_clip},
 {.id=DG_ID(1,1,5),.number=5,.cast=1,.type=2,.source_xtra=1,
  .name="FilmFlash",.width=8,.height=8,.reg_x=0,.reg_y=0,.film_count=1,.film_frames=&flash_frame,
  .flash_version=9},
};
static const dg_frame_t frame={0,0};
static const uint32_t palette[256]={[0]=0xffffff};
static dg_movie_t movie={.id=1,.code=&code,.casts=&cast,.cast_count=1,.members=members,
 .member_count=5,.frames=&frame,.frame_count=1,.palette=palette,.stage_color=0xffffff};
static uint8_t fdi2_flash[32 + 8 * 8 * 4];
static uint8_t fdi1_vec[32 + 8 * 8 * 2];
static void build_test_assets(void) {
  memset(fdi2_flash, 0, sizeof(fdi2_flash));
  memcpy(fdi2_flash, "FDI2", 4);
  uint32_t len2 = sizeof(fdi2_flash);
  fdi2_flash[4] = (uint8_t)(len2 >> 24); fdi2_flash[5] = (uint8_t)(len2 >> 16);
  fdi2_flash[6] = (uint8_t)(len2 >> 8);  fdi2_flash[7] = (uint8_t)len2;
  fdi2_flash[9] = 8; fdi2_flash[11] = 8; fdi2_flash[16] = 1; fdi2_flash[19] = 32;
  for (unsigned y = 2; y < 6; y++) for (unsigned x = 2; x < 6; x++) {
    uint8_t *px = fdi2_flash + 32 + (y * 8 + x) * 4;
    px[0] = px[1] = px[2] = px[3] = 255;
  }
  memset(fdi1_vec, 0, sizeof(fdi1_vec));
  memcpy(fdi1_vec, "FDI1", 4);
  uint32_t len1 = sizeof(fdi1_vec);
  fdi1_vec[4] = (uint8_t)(len1 >> 24); fdi1_vec[5] = (uint8_t)(len1 >> 16);
  fdi1_vec[6] = (uint8_t)(len1 >> 8);  fdi1_vec[7] = (uint8_t)len1;
  fdi1_vec[9] = 8; fdi1_vec[11] = 8; fdi1_vec[16] = 0; fdi1_vec[19] = 16;
  for (unsigned y = 2; y < 6; y++) for (unsigned x = 2; x < 6; x++) {
    uint8_t *px = fdi1_vec + 32 + (y * 8 + x) * 2;
    px[0] = 0xff; px[1] = 0xff;
  }
}
static uint32_t asset(void *ctx,const char *name,uint8_t *bytes,uint32_t cap) {
 (void)ctx;
 const uint8_t *src = NULL; uint32_t len = 0;
 if (!strcmp(name, "flash-white.fdi")) { src = fdi2_flash; len = sizeof(fdi2_flash); }
 else if (!strcmp(name, "vec-white.fdi")) { src = fdi1_vec; len = sizeof(fdi1_vec); }
 else { assert(!"edited vectors must use owned pixels"); return 0; }
 if (bytes && cap >= len) memcpy(bytes, src, len);
 return len;
}
static void render(void) {
 wc_render(&cached,&director,0,0,false,0);wc_render(&uncached,&director,0,0,false,0);
 if (values.failed) fprintf(stderr, "render failed: %s\n", values.error);
 assert(!values.failed&&!memcmp(cached.scene,uncached.scene,sizeof(cached.scene)));
}
static uint32_t pixel(int x,int y) {
 uint32_t p=cached.scene[y*WC_WIDTH+x];return ((p&255)<<16)|(p&0xff00)|((p>>16)&255);
}
static uint32_t color(lv_t owner,const char *name) {
 lv_t value=lv_get(&values,NULL,name,owner);assert(lv_type(value)==LV_COLOR);return (uint32_t)lv_integer(&values,value);
}
int main(void) {
 build_test_assets();
 dg_init(&director,&values,(dg_platform_t){0},NULL,NULL,0,1);assert(dg_enter(&director,&movie,1,NULL,0));
 wc_init(&cached,(wc_host_t){.read=asset},1024);wc_init(&uncached,(wc_host_t){.read=asset},1024);uncached.cache_disabled=true;
 director.sprites[1]=(dg_sprite_t){.value={.member=members[0].id,.type=1,.x=30,.y=30,.width=16,.height=12,.blend=100,.ink=8,.fore=255,.back=0},.visible=true};
 dg_sprite_changed(&director,1);lv_t owner=lv_make(LV_MEMBER,members[0].id);
 assert(color(owner,"fillcolor")==0x334455&&color(owner,"strokecolor")==0x112233);
 lv_set(&values,NULL,"strokecolor",owner,lv_make(LV_COLOR,0xff0000));render();
 assert(pixel(30,30)==0x334455&&pixel(24,30)==0xff0000);
 lv_t snapshot=lv_get(&values,NULL,"image",owner);values.roots[DG_SCRATCH_ROOT]=snapshot;
 lv_t vertices=lv_get(&values,NULL,"vertexlist",owner);assert(lv_count(&values,vertices)==4);
 const int xy[8]={-10,-5,10,-5,10,5,-10,5};
 for(unsigned i=0;i<4;i++)lv_set(&values,NULL,"vertex",lv_at(&values,vertices,i+1),lv_point(&values,xy[i*2],xy[i*2+1]));
 lv_set(&values,NULL,"vertexlist",owner,vertices);
 lv_set(&values,NULL,"fillcolor",owner,lv_make(LV_COLOR,0x43ae4a));render();
 const dg_pixel_image_t *image=dg_member_image(&director,members[0].id);
 assert(image&&image->width==24&&image->height==14&&image->reg_x==12&&image->reg_y==7);
 assert(!(image->pixels[0]>>24));
 assert(pixel(30,30)==0x43ae4a&&pixel(20,30)==0xff0000);
 assert(color(owner,"fillcolor")==0x43ae4a&&color(owner,"strokecolor")==0xff0000);
 lv_frame_t caller={.movie=&code};
 lv_t previous=lv_call(&values,&caller,"getpixel",3,(lv_t[]){snapshot,lv_num(8),lv_num(6)});
 assert((uint32_t)lv_integer(&values,previous)==0x334455);
 lv_set(&values,NULL,"strokecolor",owner,lv_make(LV_COLOR,0x43ae4a));render();
 assert(pixel(20,30)==0x43ae4a);
 lv_set(&values,NULL,"fillcolor",owner,lv_make(LV_COLOR,0xe85943));render();assert(pixel(30,30)==0xe85943);
 values.roots[DG_SCRATCH_ROOT]=(lv_t){0};

 // Director 10.1.1r16 (native Windows probe): non-centered vectorShape
 // preserves authored regPoint across vertexList edits, and ink 36 keeps white
 // vector/Flash fills opaque while leaving outside pixels transparent.
 movie.stage_color = 0x0064c8;
 assert(dg_enter(&director, &movie, 1, NULL, 0));
 director.sprites[2] = (dg_sprite_t){
   .value = {.member = members[1].id, .type = 1, .x = 60, .y = 60,
             .width = 8, .height = 8, .blend = 100, .ink = 36, .fore = 255, .back = 0},
   .visible = true};
 director.sprites[3] = (dg_sprite_t){
   .value = {.member = members[2].id, .type = 1, .x = 120, .y = 60,
             .width = 8, .height = 8, .blend = 100, .ink = 36, .fore = 255, .back = 0},
   .visible = true};
 director.sprites[4] = (dg_sprite_t){
   .value = {.member = members[3].id, .type = 16, .x = 150, .y = 60,
             .width = 8, .height = 8, .blend = 100, .ink = 36, .fore = 255, .back = 0},
   .visible = true, .puppet = true};
 director.sprites[5] = (dg_sprite_t){
   .value = {.member = members[4].id, .type = 16, .x = 180, .y = 60,
             .width = 8, .height = 8, .blend = 100, .ink = 36, .fore = 255, .back = 0},
   .visible = true, .puppet = true};
 for (unsigned ch = 1; ch <= 5; ch++) dg_sprite_changed(&director, ch);
 dg_flash_sync(&director);
 assert(dg_flash_service(&director, 100000));
 render();
 // Static FDI1 vectorShape with ink 36: white fill opaque, exterior transparent.
 assert(pixel(60 - 2 + 0, 60 - 2 + 0) == 0x0064c8);
 assert(pixel(60 - 2 + 4, 60 - 2 + 4) == 0xffffff);
 // Static FDI2 Flash with ink 36: white fill opaque, exterior transparent.
 assert(pixel(120, 60) == 0x0064c8 && pixel(124, 64) == 0xffffff);
 // Dynamic Flash clip with ink 36: white fill opaque, exterior transparent.
 assert(pixel(150, 60) == 0x0064c8 && pixel(154, 64) == 0xffffff);
 // Multi-frame filmLayers Flash (no flash_clip_count) with ink 36: white fill opaque.
 assert(pixel(180, 60) == 0x0064c8 && pixel(184, 64) == 0xffffff);
 // Live vertexList edit on fixed_reg_point vectorShape preserves regPoint (2, 2)
 // and keeps white interior opaque under ink 36.
 lv_t fixed_owner = lv_make(LV_MEMBER, members[1].id);
 lv_t fixed_vl = lv_get(&values, NULL, "vertexlist", fixed_owner);
 const int box[8] = {-19, -15, 19, -15, 19, 15, -19, 15};
 for (unsigned i = 0; i < 4; i++)
   lv_set(&values, NULL, "vertex", lv_at(&values, fixed_vl, i + 1),
          lv_point(&values, box[i * 2], box[i * 2 + 1]));
 lv_set(&values, NULL, "vertexlist", fixed_owner, fixed_vl);
 render();
 const dg_pixel_image_t *fixed_img = dg_member_image(&director, members[1].id);
 assert(fixed_img && fixed_img->width == 42 && fixed_img->height == 34);
 assert(fixed_img->reg_x == 2 && fixed_img->reg_y == 2);
 // Placed at (60, 60) with reg (2, 2) -> rect [58, 58, 100, 92].
 assert(pixel(58, 58) == 0x0064c8); // Outer stroke padding stays transparent.
 assert(pixel(60, 60) == 0xff0000); // Top-left stroke at (2, 2) local -> (60, 60).
 assert(pixel(79, 75) == 0xffffff); // White interior stays opaque under ink 36!

 // Cubic Bezier vertexList edit (D8.5 springboard pattern): handles round-trip
 // through vertexList and bow the rendered contour beyond straight vertices.
 lv_t bow_pts[4];
 lv_t v0[] = {lv_symbol(&values, "vertex"), lv_point(&values, -20, -2),
              lv_symbol(&values, "handle1"), lv_point(&values, 10, 20)};
 lv_t v1[] = {lv_symbol(&values, "vertex"), lv_point(&values, 20, -2),
              lv_symbol(&values, "handle2"), lv_point(&values, -10, 20)};
 lv_t v2[] = {lv_symbol(&values, "vertex"), lv_point(&values, 20, 2)};
 lv_t v3[] = {lv_symbol(&values, "vertex"), lv_point(&values, -20, 2)};
 bow_pts[0] = lv_list(&values, 4, v0, true);
 bow_pts[1] = lv_list(&values, 4, v1, true);
 bow_pts[2] = lv_list(&values, 2, v2, true);
 bow_pts[3] = lv_list(&values, 2, v3, true);
 lv_t bow = lv_list(&values, 4, bow_pts, false);
 lv_set(&values, NULL, "vertexlist", fixed_owner, bow);
 const dg_pixel_image_t *bow_img = dg_member_image(&director, members[1].id);
 assert(bow_img && bow_img->height > 12); // Curved sag expands height well past straight 4px.
 lv_t readback = lv_get(&values, NULL, "vertexlist", fixed_owner);
 assert(lv_count(&values, readback) == 4);
 lv_t h1_rb = lv_get(&values, NULL, "handle1", lv_at(&values, readback, 1));
 lv_t h2_rb = lv_get(&values, NULL, "handle2", lv_at(&values, readback, 2));
 assert(lv_integer(&values, lv_at(&values, h1_rb, 1)) == 10 &&
        lv_integer(&values, lv_at(&values, h1_rb, 2)) == 20);
 assert(lv_integer(&values, lv_at(&values, h2_rb, 1)) == -10 &&
        lv_integer(&values, lv_at(&values, h2_rb, 2)) == 20);
 // Recoloring a curved vector preserves its handles and curved geometry.
 lv_set(&values, NULL, "fillcolor", fixed_owner, lv_make(LV_COLOR, 0x00ff00));
 const dg_pixel_image_t *bow_recolored = dg_member_image(&director, members[1].id);
 assert(bow_recolored && bow_recolored->height == bow_img->height);
 lv_t readback2 = lv_get(&values, NULL, "vertexlist", fixed_owner);
 lv_t h1_rb2 = lv_get(&values, NULL, "handle1", lv_at(&values, readback2, 1));
 assert(lv_integer(&values, lv_at(&values, h1_rb2, 2)) == 20);

 // A compound polygon retains its hole and leaves no edge between contours.
 const int contours[8][2] = {{-16,-12},{16,-12},{16,12},{-16,12},
                              {-6,-5},{6,-5},{6,5},{-6,5}};
 lv_t compound_entries[10];
 const lv_t separator = lv_symbol(&values, "newCurve");
 compound_entries[4] = lv_list(&values, 1, &separator, false);
 compound_entries[9] = compound_entries[4];
 for (unsigned i = 0; i < 8; i++) {
   const lv_t pair[] = {lv_symbol(&values, "vertex"),
                        lv_point(&values, contours[i][0], contours[i][1])};
   compound_entries[i + (i >= 4)] = lv_list(&values, 2, pair, true);
 }
 lv_set(&values, NULL, "vertexlist", fixed_owner, lv_list(&values, 10, compound_entries, false));
 const dg_pixel_image_t *compound = dg_member_image(&director, members[1].id);
 assert(compound && compound->width == 36 && compound->height == 28);
 assert(compound->pixels[14 * 36 + 18] >> 24 == 0);
 assert(compound->pixels[17 * 36 + 7] == 0xff00ff00);
 assert(compound->pixels[14 * 36 + 28] == 0xff00ff00);
 lv_set(&values, NULL, "fillcolor", fixed_owner, lv_make(LV_COLOR, 0x0000ff));
 compound = dg_member_image(&director, members[1].id);
 assert(compound->pixels[14 * 36 + 28] == 0xffff0000);

 // addVertex indexes the complete vertex list, including contour separators.
 lv_t result;
 const lv_t add_args[] = {fixed_owner, lv_num(10), lv_point(&values, -6, 0)};
 assert(dg_imaging_call(&director, "addVertex", 3, add_args, &result));
 lv_t updated = lv_get(&values, NULL, "vertexlist", fixed_owner);
 assert(lv_count(&values, updated) == 11);
 for (unsigned i = 5; i <= 11; i += 6) {
   const lv_t entry = lv_at(&values, updated, i);
   assert(lv_count(&values, entry) == 1);
   assert(!strcmp(lv_cstr(&values, lv_at(&values, entry, 1)), lv_cstr(&values, separator)));
 }
 lv_t inserted = lv_get(&values, NULL, "vertex", lv_at(&values, updated, 10));
 assert(lv_integer(&values, lv_at(&values, inserted, 1)) == -6);

 assert(!values.failed);
 wc_release(&cached);wc_release(&uncached);dg_images_dispose(&director);
 puts("vector styles: authored resize, fixed regPoint, Bezier curves, Flash/vector ink 36, snapshots and cached pixels passed");
}
