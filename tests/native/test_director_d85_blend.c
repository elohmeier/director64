// Birthday keeps a 30% popup blocker over its room while looping inside one
// placeholder behavior span. Original 8.5.1r104 under Wine retains the room;
// losing the scripted blend on a rewind makes the blocker fully opaque.
// ScummVM 41ac2b31847622d0662d22c03fe6979e3b43cfbc also marks blend as an
// automatic property (lingo/lingo-the.cpp); no reference code is copied.
#include "director.h"
#include <assert.h>
#include <stdio.h>
static dg_runtime_t director;
static lv_runtime_t values;
static unsigned order_log[4], order_count;
static lv_flow_t begin(lv_runtime_t *r,lv_frame_t *f){(void)r;(void)f;return LV_RETURN;}
static lv_flow_t frame_begin(lv_runtime_t *r,lv_frame_t *f){
 (void)r;(void)f;order_log[order_count++]=0;return LV_RETURN;
}
static lv_flow_t sprite_begin(lv_runtime_t *r,lv_frame_t *f){
 (void)r;(void)f;order_log[order_count++]=1;return LV_RETURN;
}
static lv_flow_t frame_end(lv_runtime_t *r, lv_frame_t *f){
 (void)r;
 if(!f->pc++)return LV_YIELD;
 order_log[order_count++]=2;return LV_RETURN;
}
static lv_flow_t jump_exit(lv_runtime_t *r,lv_frame_t *f){
 if(!f->pc++)return lv_invoke(r,f,"go",1,(lv_t[]){lv_num(2)});
 order_log[order_count++]=3;return LV_RETURN;
}
static const char *const locals[]={"me"};
static const lv_handler_t handlers[]={
 {.name="beginsprite",.member=2,.cast="Internal",.kind="BehaviorScript",
  .arguments=1,.locals=1,.local_names=locals,.step=begin},
 {.name="exitframe",.member=3,.cast="Internal",.kind="BehaviorScript",
  .arguments=1,.locals=1,.local_names=locals,.step=jump_exit},
 {.name="beginsprite",.member=4,.cast="Internal",.kind="BehaviorScript",
  .arguments=1,.locals=1,.local_names=locals,.step=frame_begin},
 {.name="beginsprite",.member=5,.cast="Internal",.kind="BehaviorScript",
  .arguments=1,.locals=1,.local_names=locals,.step=sprite_begin},
 {.name="endsprite",.member=3,.cast="Internal",.kind="BehaviorScript",
  .arguments=1,.locals=1,.local_names=locals,.step=frame_end},
};
static const lv_movie_t code={.name="POPUP.DXR",.count=5,.handlers=handlers};
static const dg_cast_t cast={.name="Internal",.file=1,.cast=1};
static const dg_member_t members[]={
 {.id=DG_ID(1,1,1),.number=1,.cast=1,.type=1,.width=8,.height=8},
 {.id=DG_ID(1,1,2),.number=2,.cast=1,.type=11},
 {.id=DG_ID(1,1,3),.number=3,.cast=1,.type=11},
 {.id=DG_ID(1,1,4),.number=4,.cast=1,.type=11},
 {.id=DG_ID(1,1,5),.number=5,.cast=1,.type=11},
 {.id=DG_ID(1,1,6),.number=6,.cast=1,.type=1,.width=12,.height=12},
};
static const dg_behavior_t behavior={DG_ID(1,1,2),""};
static const dg_behavior_t jump_behavior={DG_ID(1,1,3),""};
static const dg_behavior_t frame_init_behavior={DG_ID(1,1,4),""};
static const dg_behavior_t sprite_init_behavior={DG_ID(1,1,5),""};
static const dg_delta_t deltas[]={
 {.channel=6,.mask=DG_ALL|DG_SPAN,.value={.member=DG_ID(1,1,1),.type=16,
  .width=8,.height=8,.blend=100,.fore=255,.behaviors=&behavior,.behavior_count=1}},
 {.channel=7,.mask=DG_ALL|DG_SPAN,.value={.member=DG_ID(1,1,1),.type=16,
  .width=8,.height=8,.blend=100,.fore=35}},
 {.channel=8,.mask=DG_ALL|DG_SPAN,.value={.member=DG_ID(1,1,1),.type=16,
  .width=8,.height=8,.blend=100,.fore=255}},
 {.channel=7,.mask=DG_ALL,.value={.type=0,.fore=0,.back=0,.blend=100}},
 {.channel=6,.mask=DG_BLEND,.value={.blend=75}},
};
static const dg_frame_t frames[]={{0,3},{3,1},{4,1}};
static const dg_movie_t movie={.id=1,.code=&code,.casts=&cast,.cast_count=1,
 .members=members,.member_count=6,.frames=frames,.frame_count=3,.deltas=deltas,.tempo=30};
static const dg_delta_t order_deltas[]={
 {.channel=0,.mask=DG_ALL,.value={.script=DG_ID(1,1,3),.behaviors=&jump_behavior,.behavior_count=1}},
 {.channel=0,.mask=DG_ALL,.value={.script=DG_ID(1,1,4),.behaviors=&frame_init_behavior,.behavior_count=1}},
 {.channel=6,.mask=DG_ALL|DG_SPAN,.value={.member=DG_ID(1,1,1),.type=16,
  .width=8,.height=8,.blend=100,.behaviors=&sprite_init_behavior,.behavior_count=1}},
};
static const dg_frame_t order_frames[]={{0,1},{1,2}};
static const dg_movie_t order_movie={.id=1,.code=&code,.casts=&cast,.cast_count=1,
 .members=members,.member_count=5,.frames=order_frames,.frame_count=2,.deltas=order_deltas,.tempo=30};
int main(void){
 dg_init(&director,&values,(dg_platform_t){0},NULL,NULL,0,42);
 assert(dg_enter(&director,&movie,1,NULL,0));
 lv_set(&values,NULL,"blend",lv_make(LV_SPRITE,1),lv_num(30));
 // Behaviorless sprite span (e.g. Gespenster SCHIESSB.DXR target sprites
 // 100..245) must also retain scripted member overrides on a rewind within
 // the same span instead of reverting to the score placeholder ("dumdum").
 lv_set(&values,NULL,"member",lv_make(LV_SPRITE,3),lv_make(LV_MEMBER,(int32_t)DG_ID(1,1,6)));
 assert(dg_opacity(&director.sprites[1])==30);
 assert(director.sprites[3].value.member==DG_ID(1,1,6));
 assert(dg_seek(&director,2));
 assert(dg_seek(&director,1));
 assert(dg_opacity(&director.sprites[1])==30); // Same span rewind retains Lingo.
 assert(director.sprites[3].value.member==DG_ID(1,1,6));
 assert(dg_seek(&director,3));
 assert(dg_opacity(&director.sprites[1])==75); // An authored blend delta releases it.
 assert(director.sprites[3].value.member==DG_ID(1,1,6));
 // Untouched and cleared D7+ sprite channels default to black foreground (255)
 // and white background (0 / 0xffffff) so puppeted RGBA bitmaps are not tinted white.
 assert(director.sprites[52].value.fore==255 && director.sprites[52].value.back==0);
 assert(director.sprites[52].value.back_rgb==0xffffffu);
 assert(director.sprites[2].value.type==0 && director.sprites[2].value.fore==255);
 lv_set(&values,NULL,"puppet",lv_make(LV_SPRITE,52),lv_num(1));
 lv_set(&values,NULL,"member",lv_make(LV_SPRITE,52),lv_make(LV_MEMBER,(int32_t)DG_ID(1,1,1)));
 assert(director.sprites[52].value.fore==255 && !(director.sprites[52].value.flags&16));
 lv_set(&values,NULL,"forecolor",lv_make(LV_SPRITE,52),lv_num(0));
 assert(director.sprites[52].value.fore==0);
 assert(!values.failed);
 // Entering a span via go() from exitFrame must run channel-0 beginSprite
 // before sprite channels 1..N (Optik LICHTLAB initBH -> timeDisplayBH).
 dg_init(&director,&values,(dg_platform_t){0},NULL,NULL,0,42);
 assert(dg_enter(&director,&order_movie,1,NULL,0));
 for(unsigned i=0;i<6 && director.frame<2;i++)
  assert(dg_tick(&director,0,0,false,1000));
 assert(!values.failed && director.frame==2);
 // The suspended go caller can use objects created by the destination's
 // beginSprite even when leaving the old span had to run its endSprite.
 assert(order_count==4 && order_log[0]==2 && order_log[1]==0 &&
        order_log[2]==1 && order_log[3]==3);
 puts("Director 8.5 popup: scripted blend retained within span, channel-0 beginSprite precedes sprites");
}
