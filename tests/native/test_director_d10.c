#include "director_internal.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
// The D10 profile shares D7's verified score semantics; its bounds come from
// the recovered Lernerfolg corpus (sprite channels through 983 in 1,006-channel
// scores, a window movie plus eleven linked external cast files).
static dg_runtime_t d;
static lv_runtime_t r;
static unsigned clicked, global_calls, sounds, empty_sounds;
static char saved[128];
static unsigned hit_calls;
static bool hit(void *ctx,const dg_member_t *m,unsigned ink,int x,int y) {
 (void)ctx;(void)m;(void)ink;(void)x;(void)y;hit_calls++;return true;
}
static const char *date(void *ctx) {(void)ctx;return "Sunday, December 24, 2000";}
static char ini[256];
static bool read_file(void *ctx,const char *name,char *out,unsigned cap,unsigned *length) {
 (void)ctx;
 if(!strcmp(name,"start.ini")) {
  if(!*ini)return false;
  assert(strlen(ini)<cap);strcpy(out,ini);*length=strlen(ini);return true;
 }
 if(strcmp(name,"Lernwort.txt"))return false;
 if(!*saved)return false;
 assert(strlen(saved)<cap);strcpy(out,saved);*length=strlen(saved);return true;
}
static bool write_file(void *ctx,const char *name,const char *data,unsigned length) {
 (void)ctx;
 if(!strcmp(name,"start.ini")) {
  assert(length<sizeof(ini));memcpy(ini,data,length);ini[length]=0;return true;
 }
 assert(!strcmp(name,"Lernwort.txt") && length<sizeof(saved));
 memcpy(saved,data,length);saved[length]=0;return true;
}
static void sound(void *ctx,unsigned channel,const dg_member_t *m) {(void)ctx;(void)channel;if(m)sounds++;}
static char played_stream[64];
static unsigned played_stream_channel, played_stream_count;
static bool stream_busy_flag;
static const char *stream_name_cb(void *ctx,const char *name) {
 (void)ctx;
 if(!strcmp(name,"sfx/music1") || !strcmp(name,"sfx/j9game"))return name;
 return NULL;
}
static void play_file_cb(void *ctx,unsigned channel,const char *name) {
 (void)ctx;
 played_stream_channel=channel;played_stream_count++;
 snprintf(played_stream,sizeof(played_stream),"%s",name);
}
static bool sound_busy_cb(void *ctx,unsigned channel) {
 (void)ctx;(void)channel;return stream_busy_flag;
}
static void trace(void *ctx,const char *s) {(void)ctx;if(strstr(s,"SCORE_SOUND_EMPTY"))empty_sounds++;}
static lv_flow_t local(lv_runtime_t *v,lv_frame_t *f) {
 assert(lv_type(f->self)==LV_VOID && lv_numeric(f->locals[0])==42);
 if(!f->pc++)return LV_YIELD;
 v->result=lv_num(99);clicked++;return LV_RETURN;
}
static lv_flow_t up(lv_runtime_t *v,lv_frame_t *f) {
 if(!f->pc++)return lv_invoke(v,f,"helper",1,(lv_t[]){lv_num(42)});
 assert(lv_numeric(v->result)==99);return LV_RETURN;
}
static lv_flow_t global(lv_runtime_t *v,lv_frame_t *f) {(void)v;(void)f;global_calls++;return LV_RETURN;}
static unsigned timer_calls;
static lv_flow_t timer(lv_runtime_t *v, lv_frame_t *f) {
  (void)v;
  assert(d.current_event_sprite == 63);
  assert(lv_type(f->locals[0]) == LV_INSTANCE);
  assert(lv_type(f->locals[1]) == LV_TIMEOUT);
  timer_calls++;
  return LV_RETURN;
}
static const lv_handler_t handlers[]={
 {.name="tick",.member=1,.cast="Internal",.kind="BehaviorScript",.arguments=2,.locals=2,.step=timer},
 {.name="mouseup",.member=1,.cast="Internal",.kind="BehaviorScript",.step=up},
 {.name="helper",.member=1,.cast="Internal",.kind="BehaviorScript",.arguments=1,.locals=1,.step=local},
 {.name="helper",.member=2,.cast="Internal",.kind="MovieScript",.step=global},
 {.name="mouseup",.member=2,.cast="Internal",.kind="MovieScript",.step=global},
};
static const lv_movie_t code={"D10.DXR",5,handlers,NULL, NULL, NULL, NULL, 0};
static const dg_cast_t casts[]={{.name="Internal",.file=1,.cast=1},{.name="Extra",.file=1,.cast=2}};
// The recorded dynamic surface of a converted Flash card: feedback-state
// frame labels and one named edit-text field with measured advances.
static const dg_label_t card_labels[]={{"normal",1},{"red",2},{"green",3}};
static const uint8_t card_advances[224]={
 [0]=6,[1]=6,['H'-32]=8,['a'-32]=6,['u'-32]=6,['s'-32]=5,['e'-32]=6,
 ['r'-32]=4,[0xE4-32]=6};
static const dg_text_style_t card_style={.font_name="TestFont",.font_id=1,
 .size=12,.align=1,.ascent=10,.descent=2,.leading=0,.line_height=12,
 .color=0x102030,.advances=card_advances,.advance_count=224};
static const dg_flash_field_t card_fields[]={
 {.name="my_txt",.variable="text1",.text="",.x=4,.y=6,.width=104,.height=40,
  .align=1,.word_wrap=1,.multiline=1,.style=&card_style}};
static const dg_member_t members[]={
 {.id=0x22000a,.number=10,.cast=2,.type=1,.width=16,.height=16,.name="first"},
 // A converted Flash member answers its authored type to scripts.
 {.id=0x22000b,.number=11,.cast=2,.type=1,.width=16,.height=16,.name="second",.source_xtra=1,
  .flash_label_count=3,.flash_labels=card_labels,
  .flash_field_count=1,.flash_fields=card_fields},
 // An editable name field for the on-screen keyboard contract.
 {.id=0x22000c,.number=12,.cast=2,.type=3,.name="entry",.text="",.editable=true},
 // A two-second speech member: room ambience sizes its waits from endTime.
 {.id=0x22000d,.number=13,.cast=2,.type=6,.name="speech",.samples=44100,.rate=22050},
 // Linked external sound cast member (bonus-game music/atmo pattern).
 {.id=0x22000e,.number=14,.cast=2,.type=6,.name="music",.text="C:\\data\\sfx:j9game.aif"},
 // Linked movie cast member (bonus-game LinkedDemo.dir pattern).
 {.id=0x22000f,.number=15,.cast=2,.type=9,.name="LinkedDemo.dir",.linked_movie=3,.width=320,.height=240},
};
static const dg_delta_t deltas[]={
 {.channel=0,.mask=DG_ALL,.value={.script=0x210001}},
 {.channel=3,.mask=DG_ALL,.value={.member=0x21007c}},
 // The last authorable channel: sprite 1000, beyond every earlier profile.
 {.channel=1005,.mask=DG_ALL,.value={.member=0x22000a,.type=1}},
};
static const dg_frame_t frames[]={{0,3}};
static const dg_movie_t movie={.code=&code,.id=1,.tempo=1,.cast_count=2,.casts=casts,.members=members,.member_count=6,
 .frame_count=1,.frames=frames,.deltas=deltas};
static lv_flow_t iface(lv_runtime_t *v,lv_frame_t *f) {(void)f;v->result=lv_num(77);return LV_RETURN;}
static const lv_handler_t control_handlers[]={
 {.name="geticommon",.member=1,.cast="Internal",.kind="MovieScript",.step=iface},
};
static const lv_movie_t control_code={"CONTROL.DXR",1,control_handlers,NULL, NULL, NULL, NULL, 0};
static const dg_frame_t empty_frames[]={{0,0}};
static const dg_delta_t empty_deltas[]={{0,0,{0}}};
static const dg_movie_t control={.code=&control_code,.id=2,.tempo=1,
 .frame_count=1,.frames=empty_frames,.deltas=empty_deltas};
static const lv_movie_t check_code={"CHECK.DXR",0,NULL,NULL, NULL, NULL, NULL, 0};
static const dg_movie_t check={.code=&check_code,.id=3,.tempo=1,
 .frame_count=1,.frames=empty_frames,.deltas=empty_deltas};
// An alternate cast archive: castLib fileName swaps rebind the "Extra"
// library onto this file's External cast.
static const dg_member_t extra2_members[]={
 {.id=0x81000a,.number=10,.cast=1,.type=1,.width=8,.height=8,.name="alt"},
};
static const dg_cast_t extra2_casts[]={{.name="External",.file=4,.cast=1}};
static const lv_movie_t extra2_code={"EXTRA2.CXT",0,NULL,NULL, NULL, NULL, NULL, 0};
static const dg_movie_t extra2={.code=&extra2_code,.id=4,.tempo=1,.cast_count=1,
 .casts=extra2_casts,.members=extra2_members,.member_count=1,
 .frame_count=1,.frames=empty_frames,.deltas=empty_deltas};
static const dg_member_t sub_extra2_members[]={
 {.id=0xa1000a,.number=10,.cast=1,.type=1,.width=8,.height=8,.name="sub_alt"},
};
static const dg_cast_t sub_extra2_casts[]={{.name="External",.file=5,.cast=1}};
static const lv_movie_t sub_extra2_code={"BAUWAGEN__EXTRA2.CXT",0,NULL,NULL, NULL, NULL, NULL, 0};
static const dg_movie_t sub_extra2={.code=&sub_extra2_code,.id=5,.tempo=1,.cast_count=1,
 .casts=sub_extra2_casts,.members=sub_extra2_members,.member_count=1,
 .frame_count=1,.frames=empty_frames,.deltas=empty_deltas};
static const dg_movie_t *find_movie(void *ctx,const char *stem,unsigned file) {
 (void)ctx;
 if(stem && (!strcmp(stem,"control") || !strcmp(stem,"CONTROL")))return &control;
 if(stem ? (!strcmp(stem,"check") || !strcmp(stem,"CHECK")) : file==3)return &check;
 if(stem?!strcmp(stem,"BAUWAGEN__extra2"):file==5)return &sub_extra2;
 if(stem?!strcmp(stem,"extra2"):file==4)return &extra2;
 return NULL;
}
// One shipped read-only data file: the exercise task databases resolve by
// their authored folder tail, with any Windows path above it discarded.
static char requested_data[64];
static bool read_data(void *ctx,const char *name,char *out,unsigned cap,unsigned *length) {
 (void)ctx;
 snprintf(requested_data,sizeof(requested_data),"%s",name);
 if(strcmp(name,"tests_db/Test1A/1-01-A.test.db"))return false;
 static const unsigned char blob[]={104,0,255,7};
 assert(cap>=sizeof(blob));memcpy(out,blob,sizeof(blob));*length=sizeof(blob);return true;
}
static const char *const global_names[]={"gone","gtwo"};
static lv_t call(const char *name,unsigned n,const lv_t *a) {
 lv_frame_t f={.movie=&code,.handler=&handlers[0]};return lv_call(&r,&f,name,n,a);
}
int main(void) {
 assert(DG_MAX_TEMPO==999 && DG_SPRITES==1001 && DG_SCORE_CHANNELS==1006);
 assert(DG_FILES==25 && LV_SHARED==24);
 dg_init(&d,&r,(dg_platform_t){.long_date=date,.read_file=read_file,.write_file=write_file,
  .sound=sound,.trace=trace,.hit=hit,.find_movie=find_movie,.read_data=read_data,
  .stream_name=stream_name_cb,.play_file=play_file_cb,.sound_busy=sound_busy_cb},
  NULL,global_names,2,42);
 assert(dg_enter(&d,&movie,1,NULL,0));
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"longdate",(lv_t){0})),date(NULL)));
 assert(dg_tick(&d,320,240,true,1000));
 for(unsigned i=0;i<4;i++)assert(dg_tick(&d,320,240,false,1000));
 assert(clicked==1 && !global_calls && !sounds && empty_sounds==1);
 // The channel-0 frame-behavior span delivered its beginSprite.
 assert(d.frame_script_member==0x210001 && !d.frame_script_begin_pending);
 assert(d.sprites[1000].value.member==0x22000a);
 for(unsigned i=0;i<2;i++) {
  lv_t file=call("fileio",3,(lv_t[]){lv_text(&r,"mnew",true),lv_text(&r,"append",false),lv_text(&r,"Lernwort.txt",false)});
  assert(lv_type(file)==LV_FILE);
  call("file_method",3,(lv_t[]){file,lv_text(&r,"mwritestring",true),lv_text(&r,i?"two\r":"one\r",false)});
  call("file_method",2,(lv_t[]){file,lv_text(&r,"mdispose",true)});
 }
 assert(!r.failed && !strcmp(saved,"one\rtwo\r"));
 // The on-screen keyboard commits through dg_edit_text: windows-1252
 // German letters type into names and spelling answers; other non-ASCII
 // and quote characters stay rejected.
 lv_set(&r,NULL,"member",lv_make(LV_SPRITE, 5),lv_make(LV_MEMBER, 0x22000c));
 assert(!dg_edit_text(&d,5,"B\"R"));
 assert(!dg_edit_text(&d,5,"B\x9FR"));
 assert(dg_edit_text(&d,5,"B\xC4R"));
 assert(d.text_pending && !strcmp(d.text_replacement,"B\xC4R"));
 d.text_pending=false;
 lv_set(&r,NULL,"alerthook",(lv_t){0},lv_num(0));
 assert(!r.failed);
 call("puppettransition",1,(lv_t[]){lv_num(9)});
 assert(!r.failed && d.transition_type==9 && d.transition_duration==15);
 lv_t packed=lv_reference(&r,"member",lv_num(131082),lv_num(2));
 assert(!r.failed && lv_type(packed)==LV_MEMBER && lv_id(packed)==0x22000a);
 lv_t dynamic=lv_make(LV_SPRITE, 8);
 lv_t behaviors=lv_list(&r,0,NULL,false);
 lv_set(&r,NULL,"scriptinstancelist",dynamic,behaviors);
 lv_t added=lv_instance(&r,lv_make(LV_SCRIPT,0x210001));
 call("append",2,(lv_t[]){behaviors,added});
 assert(!r.failed && lv_numeric(lv_get(&r,NULL,"spritenum",added))==8);
 lv_t replacement=lv_instance(&r,lv_make(LV_SCRIPT,0x210001));
 lv_set(&r,NULL,"scriptinstancelist",dynamic,lv_list(&r,1,&replacement,false));
 assert(!r.failed && lv_numeric(lv_get(&r,NULL,"spritenum",replacement))==8);
 lv_t parent=lv_instance(&r,lv_make(LV_SCRIPT,0x210002));
 lv_set(&r,NULL,"ancestor",replacement,parent);
 lv_set(&r,NULL,"channel",parent,lv_num(18));
 assert(lv_numeric(lv_index_get(&r,replacement,lv_text(&r,"channel",true)))==18);
 lv_set(&r,NULL,"scriptinstancelist",dynamic,lv_list(&r,0,NULL,false));
 lv_t sprite=lv_make(LV_SPRITE, 1);
 lv_set(&r,NULL,"membernum",sprite,lv_num(10));
 assert(!r.failed && d.sprites[1].value.member==0x21000a);
 lv_set(&r,NULL,"member",sprite,lv_make(LV_MEMBER, 0x22000a));
 assert(lv_numeric(lv_get(&r,NULL,"membernum",sprite))==10);
 assert(lv_numeric(lv_get(&r,NULL,"castnum",sprite))==131082);
 lv_set(&r,NULL,"membernum",sprite,lv_num(11));
 assert(d.sprites[1].value.member==0x22000b);
 lv_set(&r,NULL,"castnum",sprite,lv_num(131082));
 assert(d.sprites[1].value.member==0x22000a);
 lv_set(&r,NULL,"puppet",sprite,lv_num(1));
 assert(lv_numeric(lv_get(&r,NULL,"puppet",sprite))==1);
 call("cursor",1,(lv_t[]){lv_list(&r,2,(lv_t[]){lv_num(2000),lv_num(2001)},false)});
 assert(!r.failed && d.cursor.image==0);
 lv_set(&r,NULL,"moveablesprite",sprite,lv_num(1));
 lv_set(&r,NULL,"visible",sprite,lv_num(1));
 lv_t top=lv_make(LV_SPRITE, 1000);
 lv_set(&r,NULL,"moveablesprite",top,lv_num(1));
 lv_set(&r,NULL,"visible",top,lv_num(1));
 hit_calls=0;
 // The hover cache serves repeated polls, and the top authored channel wins.
 for(unsigned i=0;i<100;i++)assert(dg_mouse_hit(&d,5,5)==1000);
 assert(hit_calls==1);
 lv_set(&r,NULL,"visible",top,lv_num(0));
 assert(dg_mouse_hit(&d,5,5)==1);
 lv_set(&r,NULL,"visible",top,lv_num(1));
 assert(dg_mouse_hit(&d,5,5)==1000 && hit_calls==3);
 // Hover transitions sample once per tick: after a handler invalidates the
 // cached hit, further service passes in the same tick do not rescan the
 // score; the next tick samples again.
 assert(dg_tick(&d,5,5,false,1000) && hit_calls==4);
 d.mouse_hit_valid=false;
 assert(dg_service(&d,1000) && hit_calls==4);
 assert(dg_tick(&d,5,5,false,1000) && hit_calls==5);
 // A sprite answers the cast library of the member it shows.
 assert(lv_numeric(lv_get(&r,NULL,"castlibnum",top))==2);
 // baReadBinFile keeps the authored folder tail and answers the file's
 // bytes as a list; an absent file answers VOID, as the Xtra did.
 lv_t blob=call("bareadbinfile",1,(lv_t[]){
  lv_text(&r,"C:\\Programme\\Deutsch\\tests_db\\Test1A\\1-01-A.test.db",false)});
 assert(!strcmp(requested_data,"tests_db/Test1A/1-01-A.test.db"));
 // Byte storage: one byte per element, not a value each, and it answers the
 // list protocol the authored parser uses.
 assert(lv_type(blob)==LV_BYTES && lv_count(&r,blob)==4);
 assert(lv_numeric(lv_at(&r,blob,1))==104 && lv_numeric(lv_at(&r,blob,3))==255);
 assert(lv_numeric(lv_get(&r,NULL,"count",blob))==4);
 assert(lv_numeric(call("listp",1,(lv_t[]){blob}))==1);
 assert(!strcmp(lv_cstr(&r,call("ilk",1,(lv_t[]){blob})),"list"));
 assert(lv_numeric(lv_index_get(&r,blob,lv_num(2)))==0);
 assert(lv_type(call("bareadbinfile",1,(lv_t[]){lv_text(&r,"tests_db\\None\\x.db",false)}))==LV_VOID);
 // Flash sprites expose the named objects inside their timeline. A name
 // matching a recorded edit field seeds from its descriptor; writes read
 // back, setText decodes the authored percent-escapes and lays the text
 // out, and the sprite answers its own timeline root.
 lv_set(&r,NULL,"member",top,lv_make(LV_MEMBER, 0x22000b));
 lv_t root=lv_get(&r,NULL,"_root",top);
 assert(lv_type(root)==LV_SPRITE && lv_id(root)==lv_id(top));
 lv_t field=lv_get(&r,NULL,"my_txt",top);
 assert(!r.failed && lv_type(field)==LV_PROPLIST);
 assert(lv_numeric(lv_get(&r,NULL,"_y",field))==6);
 assert(lv_numeric(lv_get(&r,NULL,"_width",field))==104);
 assert(lv_numeric(lv_get(&r,NULL,"size",field))==12);
 lv_set(&r,NULL,"text",field,lv_text(&r,"Haus",false));
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"text",lv_get(&r,NULL,"my_txt",top))),"Haus"));
 // setText: "H%c3%a4user" decodes to UTF-8 Häuser; one 12-pixel line.
 call("settext",2,(lv_t[]){field,lv_text(&r,"H%c3%a4user",false)});
 assert(!r.failed);
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"text",field)),"H\xC3\xA4user"));
 assert(lv_numeric(lv_get(&r,NULL,"textheight",field))==12);
 // Wrapping: the field's 96-pixel inner width breaks at the space.
 call("settext",2,(lv_t[]){field,
  lv_text(&r,"Haus Haus Haus Haus Haus Haus",false)});
 assert(lv_numeric(lv_get(&r,NULL,"textheight",field))==24);
 // getTextFormat/setTextFormat carry the whole-field size and color; the
 // laid-out height follows the new size.
 call("settext",2,(lv_t[]){field,lv_text(&r,"Haus",false)});
 lv_t format=call("gettextformat",1,(lv_t[]){field});
 assert(lv_type(format)==LV_PROPLIST && lv_numeric(lv_get(&r,NULL,"size",format))==12);
 lv_set(&r,NULL,"size",format,lv_num(24));
 call("settextformat",2,(lv_t[]){field,format});
 assert(lv_numeric(lv_get(&r,NULL,"size",field))==24);
 assert(lv_numeric(lv_get(&r,NULL,"textheight",field))==24);
 // setVariable reaches the field through its bound variable name.
 call("setvariable",3,(lv_t[]){top,lv_text(&r,"text1",false),lv_text(&r,"neu",false)});
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"text",lv_get(&r,NULL,"my_txt",top))),"neu"));
 assert(!strcmp(lv_cstr(&r,call("getvariable",2,(lv_t[]){top,lv_text(&r,"text1",false)})),"neu"));
 // setFlashProperty visibility reads back; a field's toggle gates its overlay.
 call("setflashproperty",4,(lv_t[]){top,lv_text(&r,"my_txt",false),
  lv_text(&r,"visible",true),lv_num(0)});
 assert(lv_numeric(call("getflashproperty",3,(lv_t[]){top,lv_text(&r,"my_txt",false),
  lv_text(&r,"visible",true)}))==0);
 // Frame labels resolve on the flattened timeline; findLabel answers zero
 // for an unknown label so the authored fallback seeks frame one.
 assert(lv_numeric(call("findlabel",2,(lv_t[]){top,lv_text(&r,"red",false)}))==2);
 assert(lv_numeric(call("findlabel",2,(lv_t[]){top,lv_text(&r,"blau",false)}))==0);
 call("sprite_go",2,(lv_t[]){top,lv_text(&r,"green",false)});
 assert(d.sprites[1000].film_frame==2);
 call("sprite_go",2,(lv_t[]){top,lv_text(&r,"blau",false)});
 assert(d.sprites[1000].film_frame==2);
 // The recovered JavaScript-dialect handlers' native semantics.
 assert(!strcmp(lv_cstr(&r,call("js_int2hex",1,(lv_t[]){lv_num(195)})),"c3"));
 assert(!strcmp(lv_cstr(&r,call("js_int2hex",1,(lv_t[]){lv_num(10)})),"a"));
 call("js_cleargarbage",0,NULL);
 assert(!r.failed);
 lv_set(&r,NULL,"member",top,lv_make(LV_MEMBER, 0x22000a));
 // Flash playback settings on a converted member are accepted and ignored.
 lv_set(&r,NULL,"static",lv_make(LV_MEMBER, 0x22000b),lv_num(1));
 assert(!r.failed);
 // A playing channel answers the member's length in milliseconds.
 call("puppetsound",2,(lv_t[]){lv_num(1),lv_make(LV_MEMBER, 0x22000d)});
 assert(!r.failed);
 assert(lv_numeric(lv_get(&r,NULL,"endtime",lv_make(LV_SOUND, 1)))==2000);
 call("unload",2,(lv_t[]){lv_num(1),lv_num(9)});
 lv_frame_t caller={.movie=&code,.handler=&handlers[0]};
 assert(lv_invoke(&r,&caller,"go",2,(lv_t[]){lv_num(1),lv_text(&r,"check.dir",false)})==LV_YIELD);
 assert(!r.failed && !strcmp(d.next_movie,"check.DXR"));
 // Controller window: fileName attach keeps the window movie's code
 // resident, its handlers resolve from stage code, navigation inside a
 // tell retargets the window, and stage navigation appends .DXR to stems.
 lv_t win=call("window",1,(lv_t[]){lv_text(&r,"control",false)});
 assert(!r.failed && lv_type(win)==LV_WINDOW);
 lv_set(&r,NULL,"filename",win,lv_text(&r,"@:global:control.dir",false));
 assert(!r.failed && !strcmp(d.window_movie_name,"CONTROL.DXR") && d.window_movie==&control);
 assert(lv_numeric(call("windowpresent",1,(lv_t[]){lv_text(&r,"Control",false)}))==1);
 // Window navigation changes its independent context, never the stage.
 call("tell_window",1,(lv_t[]){win});
 assert(d.tell_window);
 assert(lv_invoke(&r,&caller,"gotomovie",1,(lv_t[]){lv_text(&r,"check",false)})==LV_YIELD);
 call("tell_end",0,NULL);
 assert(!r.failed && !strcmp(d.window_movie_name,"CONTROL.DXR") &&
        !strcmp(d.window_runtime->next_movie,"check.DXR"));
 dg_window_attach(&d,&control);
 assert(d.window_movie==&control && d.window_home==&control);
 assert(lv_numeric(call("geticommon",0,NULL))==77 && !r.failed);
 dg_window_loaded(&d);
 assert(d.window_movie==&control);
 dg_window_attach(&d,&check);
 assert(d.window_movie==&check && d.window_home==&control);
 // The home controller's handlers stay resident beside the focused movie.
 assert(lv_numeric(call("geticommon",0,NULL))==77 && !r.failed);
 assert(lv_numeric(call("baregister",2,(lv_t[]){lv_text(&r,"vendor",false),lv_num(1)}))==1);
 assert(lv_invoke(&r,&caller,"gotomovie",1,(lv_t[]){lv_text(&r,"mainscr",false)})==LV_YIELD);
 assert(!r.failed && !strcmp(d.next_movie,"mainscr.DXR"));
 lv_set(&r,NULL,"visible",win,lv_num(1));
 assert(d.window_visible);
 lv_set(&r,NULL,"rect",win,lv_rect(&r,4,53,174,578));
 lv_t bounds=lv_get(&r,NULL,"drawrect",win);
 assert(!r.failed && lv_integer(&r,lv_at(&r,bounds,1))==4 && lv_integer(&r,lv_at(&r,bounds,4))==578);
 lv_t gone=lv_get(&r,NULL,"forget",win);
 (void)gone;
 assert(!d.window_open && !d.window_visible);
 // Environment answers, existence probes and input drains for authored
 // startup checks.
 assert(lv_numeric(lv_get(&r,NULL,"lastchannel",(lv_t){0}))==1000);
 assert(lv_numeric(call("marker",1,(lv_t[]){lv_text(&r,"absent",false)}))==0);
 assert(lv_type(lv_get(&r,NULL,"rollover",(lv_t){0}))==LV_NUMBER);
 // Zero-argument rollover() matches rollover(0) (used during Paintbox/Fotoladen drags).
 assert(lv_numeric(call("rollover",0,NULL))==lv_numeric(call("rollover",1,(lv_t[]){lv_num(0)})));
 assert(!r.failed);
 // Two-argument alert() accepts MUI Xtra proplist alerts and extra info args,
 // returning 0 (cancel) cleanly without failing.
 lv_t mui_props=lv_list(&r,2,(lv_t[]){lv_text(&r,"message",true),lv_text(&r,"Online?",false)},true);
 assert(lv_numeric(call("alert",2,(lv_t[]){(lv_t){0},mui_props}))==0 && !r.failed);
 assert(lv_numeric(call("alert",2,(lv_t[]){lv_text(&r,"Unable to contact printer",false),lv_num(4096)}))==0 && !r.failed);
 lv_t volumes=call("fx_volumestolist",1,(lv_t[]){(lv_t){0}});
 assert(lv_type(volumes)==LV_LIST && lv_count(&r,volumes)==0);
 assert(lv_numeric(call("fx_fileexists",2,(lv_t[]){(lv_t){0},lv_text(&r,"C:\\data\\login.dxr",false)}))==1);
 assert(!strcmp(lv_cstr(&r,call("bamultidisplayinfo",2,
  (lv_t[]){lv_text(&r,"primary",false),lv_text(&r,"width",false)})),"800"));
 call("flushinputevents",0,NULL);
 assert(!r.failed);
 assert(lv_numeric(call("isbusy",1,(lv_t[]){lv_make(LV_SOUND, 1)}))==0);
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"type",lv_make(LV_MEMBER, 0x22000b))),"flash"));
 // Buddy API INI persistence: default when absent, roundtrip after writes,
 // and section preservation across a second key.
 lv_t ini_args[]={lv_text(&r,"Debug",false),lv_text(&r,"CheckCD",false),
  lv_text(&r,"1",false),lv_text(&r,"C:\\start.ini",false)};
 assert(!strcmp(lv_cstr(&r,call("bareadini",4,ini_args)),"1"));
 call("bawriteini",4,(lv_t[]){ini_args[0],ini_args[1],lv_text(&r,"0",false),ini_args[3]});
 call("bawriteini",4,(lv_t[]){lv_text(&r,"Settings",false),lv_text(&r,"Width",false),
  lv_text(&r,"800",false),ini_args[3]});
 assert(!strcmp(lv_cstr(&r,call("bareadini",4,ini_args)),"0"));
 assert(!strcmp(lv_cstr(&r,call("bareadini",4,(lv_t[]){lv_text(&r,"Settings",false),
  lv_text(&r,"Width",false),lv_text(&r,"9",false),ini_args[3]})),"800"));
 // The globals view reads and writes the named global slots directly.
 lv_t view=lv_get(&r,NULL,"globals",(lv_t){0});
 assert(lv_type(view)==LV_GLOBALS_VIEW && lv_count(&r,view)==2);
 lv_index_set(&r,view,lv_text(&r,"gtwo",true),lv_num(5));
 assert(lv_numeric(r.globals[1])==5);
 assert(lv_numeric(lv_index_get(&r,view,lv_text(&r,"gtwo",true)))==5);
 lv_t first_name=call("getpropat",2,(lv_t[]){view,lv_num(1)});
 assert(lv_type(first_name)==LV_SYMBOL && !strcmp(lv_cstr(&r,first_name),"gone"));
 // call(#handler, receiver) skips a receiver without the handler.
 lv_t inst=lv_instance(&r,lv_make(LV_SCRIPT, 0x210001));
 assert(lv_invoke(&r,&caller,"call",2,(lv_t[]){lv_text(&r,"nosuch",true),inst})==LV_CONTINUE);
 assert(!r.failed);
 // castLib fileName rebinds the named library onto another cast archive:
 // member lookups resolve into its External cast and the getter answers
 // the swapped stem.
 lv_t lib=lv_reference(&r,"castlib",lv_text(&r,"Extra",false),(lv_t){0});
 assert(lv_type(lib)==LV_CASTLIB && lv_id(lib)==2);
 lv_set(&r,NULL,"filename",lib,lv_text(&r,"C:\\data\\extra2.cst",false));
 assert(!r.failed && d.cast_swap_count==1 && d.cast_swaps[0].target==&extra2);
 lv_t swapped=lv_reference(&r,"member",lv_num(10),lv_text(&r,"Extra",false));
 assert(lv_type(swapped)==LV_MEMBER && (uint32_t)lv_id(swapped)==0x81000au);
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"name",swapped)),"alt"));
  assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"filename",lib)),"extra2"));
 // Folder-qualified castLib fileName resolves FOLDER__stem ahead of a root archive.
 lv_set(&r,NULL,"filename",lib,lv_text(&r,"@::Bauwagen:extra2",false));
 assert(!r.failed && d.cast_swap_count==1 && d.cast_swaps[0].target==&sub_extra2);
 lv_t sub_swapped=lv_reference(&r,"member",lv_num(10),lv_text(&r,"Extra",false));
 assert(lv_type(sub_swapped)==LV_MEMBER && (uint32_t)lv_id(sub_swapped)==0xa1000au);
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"name",sub_swapped)),"sub_alt"));
 lv_set(&r,NULL,"filename",lib,lv_text(&r,"C:\\data\\extra2.cst",false));
 assert(!r.failed && d.cast_swap_count==1 && d.cast_swaps[0].target==&extra2);
 // Functional member() inside value() literals (bonus-game EventsPopup tables).
 lv_t parsed=call("value",1,(lv_t[]){lv_text(&r,"[#member:member(\"alt\" ,\"Extra\"), #loc:point(10, 20)]",false)});
 assert(!r.failed && lv_type(parsed)==LV_PROPLIST);
 lv_t parsed_mem=lv_get(&r,NULL,"member",parsed);
 assert(lv_type(parsed_mem)==LV_MEMBER && (uint32_t)lv_id(parsed_mem)==0x81000au);
 // Linked movie fileName getter and same-target reload setter.
 lv_t linked=lv_make(LV_MEMBER,0x22000f);
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"filename",linked)),"CHECK.DXR"));
 assert(lv_numeric(lv_get(&r,NULL,"linked",linked))==1);
 lv_set(&r,NULL,"filename",linked,lv_text(&r,"C:\\Work\\CHECK.DXR",false));
 assert(!r.failed);
 // Linked external sound fileName getter/setter + D10 sound(n).queue() chaining.
 lv_t music=lv_make(LV_MEMBER,0x22000e);
 assert(!strcmp(lv_cstr(&r,lv_get(&r,NULL,"filename",music)),"C:\\data\\sfx:j9game.aif"));
 lv_set(&r,NULL,"filename",music,lv_text(&r,"C:\\data\\sfx:music1.aif",false));
 assert(!r.failed && !strcmp(lv_cstr(&r,lv_get(&r,NULL,"filename",music)),"C:\\data\\sfx:music1.aif"));
 lv_t ch8=lv_make(LV_SOUND,8);
 call("queue",2,(lv_t[]){ch8,music});
 lv_t pl=call("getplaylist",1,(lv_t[]){ch8});
 assert(!r.failed && lv_type(pl)==LV_LIST && lv_count(&r,pl)==1);
 stream_busy_flag=false;
 call("play",1,(lv_t[]){ch8});
 assert(!r.failed && played_stream_count==1 && played_stream_channel==7 && !strcmp(played_stream,"sfx/music1"));
 // sound(n).member & sound(n).playNext() advance queued sounds and stop when empty.
 call("queue",2,(lv_t[]){ch8,music});
 call("playnext",1,(lv_t[]){ch8});
 assert(!r.failed && played_stream_count==2);
 lv_t snd_mem=lv_get(&r,NULL,"member",ch8);
 assert(!r.failed && lv_type(snd_mem)==LV_MEMBER && (uint32_t)lv_id(snd_mem)==0x22000eu);
 call("playnext",1,(lv_t[]){ch8});
 assert(!r.failed && lv_type(lv_get(&r,NULL,"member",ch8))==LV_VOID);
 // System properties, stage proplist fields, window.close/modal, timeout.forget(arg),
 // 3D vector/distanceTo, FileIO readToken, and Buddy API helpers.
 {
  lv_t ll = lv_get(&r, NULL, "labellist", (lv_t){0});
  assert(!r.failed && lv_type(ll) == LV_STRING);
  assert(lv_type(lv_get(&r, NULL, "framescript", (lv_t){0})) == LV_NUMBER);
  assert(lv_type(lv_get(&r, NULL, "framepalette", (lv_t){0})) == LV_NUMBER);
  assert(lv_numeric(lv_get(&r, NULL, "pausestate", (lv_t){0})) == 0);
  assert(lv_numeric(lv_get(&r, NULL, "colorqd", (lv_t){0})) == 1);
  assert(lv_numeric(lv_get(&r, NULL, "centerstage", (lv_t){0})) == 1);
  lv_set(&r, NULL, "centerstage", (lv_t){0}, lv_num(1));
  lv_set(&r, NULL, "idlereadchunksize", (lv_t){0}, lv_num(65536));
  lv_set(&r, NULL, "keyupscript", (lv_t){0}, lv_text(&r, "onKeyUp", false));
  assert(!strcmp(lv_cstr(&r, lv_get(&r, NULL, "keyupscript", (lv_t){0})), "onKeyUp"));
  lv_t env = lv_get(&r, NULL, "environment", (lv_t){0});
  assert(lv_type(env) == LV_PROPLIST &&
         !strcmp(lv_cstr(&r, lv_get(&r, NULL, "runmode", env)), "Projector"));
  assert(strlen(lv_cstr(&r, lv_get(&r, NULL, "abbrdate", (lv_t){0}))) > 0);
  lv_t stage = lv_get(&r, NULL, "stage", (lv_t){0});
  assert(lv_type(lv_get(&r, NULL, "drawrect", stage)) == LV_LIST);
  assert(lv_type(lv_get(&r, NULL, "bgcolor", stage)) == LV_COLOR);
  assert(lv_type(lv_get(&r, NULL, "picture", stage)) == LV_IMAGE);
  // timeout.forget(extra_arg) accepts extra arguments without error.
  lv_t to = call("timeout", 1, (lv_t[]){lv_text(&r, "picken", false)});
  call("new", 3, (lv_t[]){to, lv_num(500), lv_symbol(&r, "tick")});
  call("forget", 2, (lv_t[]){to, lv_num(2000)});
  assert(!r.failed && lv_count(&r, lv_get(&r, NULL, "timeoutlist", (lv_t){0})) == 0);
  // Sprite-targeted timeouts resolve the live behavior on the channel.
  lv_t target = lv_make(LV_SPRITE, 63);
  lv_t listener = lv_instance(&r, lv_make(LV_SCRIPT, 0x210001));
  call("new", 4, (lv_t[]){to, lv_num(0), lv_symbol(&r, "tick"), target});
  lv_set(&r, NULL, "scriptinstancelist", target, lv_list(&r, 1, &listener, false));
  assert(d10_timeouts(&d) && lv_run(&r, 100) && timer_calls == 1);
  call("forget", 1, &to);
  // Sub-tick periods accrue multiple callbacks without rounding each
  // deadline to a whole score frame. The time property is absolute ms.
  uint64_t saved_clock = d.clock;
  d.clock = 60000 * 100;
  call("new", 4, (lv_t[]){to, lv_num(4), lv_symbol(&r, "tick"), target});
  assert(lv_integer(&r, lv_get(&r, NULL, "time", to)) == 104);
  d.clock += 1000000;
  for (int i = 0; i < 4; ++i) assert(d10_timeouts(&d) && lv_run(&r, 100));
  assert(!d10_timeouts(&d) && timer_calls == 5);
  assert(lv_integer(&r, lv_get(&r, NULL, "time", to)) == 120);
  lv_set(&r, NULL, "period", to, lv_num(25));
  assert(lv_integer(&r, lv_get(&r, NULL, "time", to)) == 141);
  lv_set(&r, NULL, "time", to, lv_num(117));
  assert(!d10_timeouts(&d));
  d.clock += 60000;
  assert(d10_timeouts(&d) && lv_run(&r, 100) && timer_calls == 6);
  assert(lv_integer(&r, lv_get(&r, NULL, "time", to)) == 142);
  call("forget", 1, &to);
  d.clock = saved_clock;
  lv_set(&r, NULL, "scriptinstancelist", target, 0);
  // window.modal & window.close().
  lv_t w = lv_make(LV_WINDOW, 1);
  lv_set(&r, NULL, "modal", w, lv_num(1));
  assert(!r.failed && lv_type(lv_get(&r, NULL, "sourcerect", w)) == LV_LIST);
  call("close", 1, (lv_t[]){w});
  assert(!r.failed && !d.window_open && !d.window_visible);
  // 3D vector(x, y, z) & v1.distanceTo(v2).
  lv_t v1 = call("vector", 3, (lv_t[]){lv_num(0), lv_num(0), lv_num(0)});
  lv_t v2 = call("vector", 3, (lv_t[]){lv_num(3), lv_num(4), lv_num(0)});
  lv_t dist = call("distanceto", 2, (lv_t[]){v1, v2});
  assert(!r.failed && lv_number(&r, dist) > 4.999 && lv_number(&r, dist) < 5.001);
  // member.linePosToLocV(line) and member fillMode/defaultRect.
  lv_t tmem = lv_make(LV_MEMBER, 0x220001);
  lv_t lv_y = call("linepostolocv", 2, (lv_t[]){tmem, lv_num(1)});
  assert(!r.failed && lv_integer(&r, lv_y) == 0);
  assert(lv_type(lv_get(&r, NULL, "fillmode", tmem)) == LV_SYMBOL);
  assert(lv_type(lv_get(&r, NULL, "defaultrect", tmem)) == LV_LIST);
  // Buddy API additions: baReadFile, baRenameFile, baSystemTime, baFolderExist,
  // baFilePermissions, baCopyFileProgress, baFileAge, copyFile.
  call("bawritefile", 2, (lv_t[]){lv_text(&r, "C:\\Lernwort.txt", false), lv_text(&r, "TR:O12:#:", false)});
  lv_t rd = call("bareadfile", 1, (lv_t[]){lv_text(&r, "C:\\Lernwort.txt", false)});
  assert(!r.failed && !strcmp(lv_cstr(&r, rd), "TR:O12:#:"));
  call("barenamefile", 2, (lv_t[]){lv_text(&r, "C:\\Lernwort.txt", false), lv_text(&r, "C:\\start.ini", false)});
  lv_t rd2 = call("bareadfile", 1, (lv_t[]){lv_text(&r, "C:\\start.ini", false)});
  assert(!r.failed && !strcmp(lv_cstr(&r, rd2), "TR:O12:#:"));
  // FileIO readToken(file, EMPTY, ":") includes break char when skip is empty.
  lv_t fio = call("new", 1, (lv_t[]){call("xtra", 1, (lv_t[]){lv_text(&r, "fileio", false)})});
  call("openfile", 3, (lv_t[]){fio, lv_text(&r, "C:\\start.ini", false), lv_num(1)});
  lv_t tok1 = call("readtoken", 3, (lv_t[]){fio, lv_text(&r, "", false), lv_text(&r, ":", false)});
  lv_t tok2 = call("readtoken", 3, (lv_t[]){fio, lv_text(&r, "", false), lv_text(&r, ":", false)});
  assert(!r.failed && !strcmp(lv_cstr(&r, tok1), "TR:") && !strcmp(lv_cstr(&r, tok2), "O12:"));
  call("closefile", 1, (lv_t[]){fio});
  lv_t st = call("basystemtime", 1, (lv_t[]){lv_text(&r, "%0H:%0M:%0S", false)});
  assert(!r.failed && strlen(lv_cstr(&r, st)) == 8);
  assert(lv_numeric(call("bafolderexist", 1, (lv_t[]){lv_text(&r, "C:\\", false)})) == 1);
  assert(lv_numeric(call("bafileage", 1, (lv_t[]){lv_text(&r, "C:\\start.ini", false)})) == 0);
  assert(lv_numeric(call("copyfile", 2, (lv_t[]){lv_text(&r, "C:\\start.ini", false), lv_text(&r, "C:\\Lernwort.txt", false)})) == 1);
  // set the timeoutList = [], set the windowList = [], ticks()/key() under D10,
  // and member paletteRef/palette/dither/html/comments/member properties.
  {
    lv_t t2 = call("timeout", 1, (lv_t[]){lv_text(&r, "t2", false)});
    call("new", 3, (lv_t[]){t2, lv_num(500), lv_symbol(&r, "tick")});
    assert(lv_count(&r, lv_get(&r, NULL, "timeoutlist", (lv_t){0})) == 1);
    lv_set(&r, NULL, "timeoutlist", (lv_t){0}, lv_list(&r, 0, NULL, false));
    assert(!r.failed && lv_count(&r, lv_get(&r, NULL, "timeoutlist", (lv_t){0})) == 0);
    lv_set(&r, NULL, "windowlist", (lv_t){0}, lv_list(&r, 0, NULL, false));
    assert(!r.failed && !d.window_open);
    assert(lv_type(call("ticks", 0, NULL)) == LV_NUMBER);
    assert(lv_type(call("key", 0, NULL)) == LV_STRING);
    lv_set(&r, NULL, "paletteref", tmem, lv_symbol(&r, "systemmac"));
    lv_set(&r, NULL, "palette", tmem, lv_symbol(&r, "systemwin"));
    lv_set(&r, NULL, "dither", tmem, lv_num(1));
    assert(lv_type(lv_get(&r, NULL, "paletteref", tmem)) == LV_SYMBOL);
    assert(lv_numeric(lv_get(&r, NULL, "dither", tmem)) == 0);
    assert(lv_type(lv_get(&r, NULL, "comments", tmem)) == LV_STRING);
    assert(lv_id(lv_get(&r, NULL, "member", tmem)) == lv_id(tmem));
    assert(strstr(lv_cstr(&r, lv_get(&r, NULL, "html", tmem)), "<html>") != NULL);
    // member.rtf getter/setter, member.preloadTime, locVToLinePos, lineHeight, printFrom.
    lv_t entry = lv_make(LV_MEMBER, 0x22000c);
    lv_set(&r, NULL, "rtf", entry, lv_text(&r, "{\\rtf1 Hello\\par World}", false));
    assert(!r.failed && strstr(lv_cstr(&r, lv_get(&r, NULL, "rtf", entry)), "Hello") != NULL);
    lv_set(&r, NULL, "preloadtime", entry, lv_num(5));
    assert(!r.failed);
    assert(lv_integer(&r, call("locvtolinepos", 2, (lv_t[]){entry, lv_num(20)})) >= 1);
    assert(lv_integer(&r, call("lineheight", 2, (lv_t[]){entry, lv_num(1)})) > 0);
    call("printfrom", 2, (lv_t[]){lv_num(1), lv_num(1)});
    assert(!r.failed);
    // window.name setter, sprite.scaleMode/tweened/mouseOverButton, sound.pan under D10.
    lv_t w2 = lv_make(LV_WINDOW, 1);
    lv_set(&r, NULL, "name", w2, lv_text(&r, "popup", false));
    assert(!r.failed);
    lv_t sp1000 = lv_make(LV_SPRITE, 1000);
    lv_set(&r, NULL, "scalemode", sp1000, lv_symbol(&r, "autoSize"));
    lv_set(&r, NULL, "tweened", sp1000, lv_num(1));
    assert(lv_numeric(lv_get(&r, NULL, "mouseoverbutton", sp1000)) == 0);
    lv_set(&r, NULL, "pan", lv_make(LV_SOUND, 1), lv_num(-25));
    assert(!r.failed);
    // getYear(), pause()/continue() toggling pauseState, and script.handlers() on D10.
    assert(lv_integer(&r, call("getyear", 0, NULL)) >= 2000);
    call("pause", 0, NULL);
    assert(!r.failed && lv_numeric(lv_get(&r, NULL, "pausestate", (lv_t){0})) == 1);
    call("continue", 0, NULL);
    assert(!r.failed && lv_numeric(lv_get(&r, NULL, "pausestate", (lv_t){0})) == 0);
    lv_t hlist = call("handlers", 1, (lv_t[]){lv_make(LV_SCRIPT, 0x210001)});
    assert(!r.failed && lv_type(hlist) == LV_LIST && lv_count(&r, hlist) >= 1);
    // 640x480 stage under full_engine=true (willy-werkel-cars) reports 640x480 stageRight/Bottom.
    unsigned saved_w = d.profile.stage_width, saved_h = d.profile.stage_height;
    d.profile.stage_width = 640;
    d.profile.stage_height = 480;
    assert(lv_integer(&r, lv_get(&r, NULL, "stageright", (lv_t){0})) == 640);
    assert(lv_integer(&r, lv_get(&r, NULL, "stagebottom", (lv_t){0})) == 480);
    assert(lv_integer(&r, call("bascreeninfo", 1, (lv_t[]){lv_text(&r, "width", false)})) == 640);
    assert(lv_integer(&r, call("bascreeninfo", 1, (lv_t[]){lv_text(&r, "height", false)})) == 480);
    d.profile.stage_width = saved_w;
    d.profile.stage_height = saved_h;
    // Color mutator builtin (used by compiler for `c.red/green/blue = ...`) + colorType.
    lv_t col = lv_make(LV_COLOR, 0x010203);
    assert(!strcmp(lv_cstr(&r, lv_get(&r, NULL, "colortype", col)), "rgb"));
    col = call("set_color_prop", 3, (lv_t[]){col, lv_symbol(&r, "red"), lv_num(200)});
    col = call("set_color_prop", 3, (lv_t[]){col, lv_symbol(&r, "green"), lv_num(150)});
    col = call("set_color_prop", 3, (lv_t[]){col, lv_symbol(&r, "blue"), lv_num(100)});
    assert(!r.failed && lv_type(col) == LV_COLOR && lv_id(col) == 0xc89664);
    assert(lv_integer(&r, lv_get(&r, NULL, "red", col)) == 200);
    assert(lv_integer(&r, lv_get(&r, NULL, "green", col)) == 150);
    assert(lv_integer(&r, lv_get(&r, NULL, "blue", col)) == 100);
    // Non-color receiver passed to set_color_prop still mutates the proplist in place.
    lv_t plist = lv_list(&r, 2, (lv_t[]){lv_symbol(&r, "red"), lv_num(1)}, true);
    lv_t same = call("set_color_prop", 3, (lv_t[]){plist, lv_symbol(&r, "red"), lv_num(99)});
    assert(!r.failed && same == plist && lv_integer(&r, lv_get(&r, NULL, "red", plist)) == 99);
    // Member overrides: directToStage, trimWhiteSpace, sound, scriptsEnabled, shapeType, lineDirection.
    assert(lv_integer(&r, lv_get(&r, NULL, "directtostage", tmem)) == 0);
    lv_set(&r, NULL, "directtostage", tmem, lv_num(1));
    assert(!r.failed && lv_integer(&r, lv_get(&r, NULL, "directtostage", tmem)) == 1);
    assert(lv_integer(&r, lv_get(&r, NULL, "trimwhitespace", tmem)) == 1);
    lv_set(&r, NULL, "trimwhitespace", tmem, lv_num(0));
    assert(!r.failed && lv_integer(&r, lv_get(&r, NULL, "trimwhitespace", tmem)) == 0);
    assert(lv_integer(&r, lv_get(&r, NULL, "sound", tmem)) == 1);
    lv_set(&r, NULL, "sound", tmem, lv_num(0));
    assert(!r.failed && lv_integer(&r, lv_get(&r, NULL, "sound", tmem)) == 0);
    lv_set(&r, NULL, "scriptsenabled", tmem, lv_num(1));
    assert(!r.failed && lv_integer(&r, lv_get(&r, NULL, "scriptsenabled", tmem)) == 1);
    lv_t shp = call("new", 1, (lv_t[]){lv_symbol(&r, "shape")});
    assert(!r.failed && lv_type(shp) == LV_MEMBER);
    lv_set(&r, NULL, "shapetype", shp, lv_symbol(&r, "oval"));
    assert(!r.failed && !strcmp(lv_cstr(&r, lv_get(&r, NULL, "shapetype", shp)), "oval"));
    lv_set(&r, NULL, "shapetype", shp, lv_symbol(&r, "line"));
    lv_set(&r, NULL, "linedirection", shp, lv_num(1));
    assert(!r.failed && lv_integer(&r, lv_get(&r, NULL, "linedirection", shp)) == 1);
    lv_set(&r, NULL, "linedirection", shp, lv_num(0));
    assert(!r.failed && lv_integer(&r, lv_get(&r, NULL, "linedirection", shp)) == 0);
    // window.picture / window.image, sprite.duration, and sprite.frame setter.
    assert(lv_type(lv_get(&r, NULL, "picture", w2)) == LV_IMAGE);
    assert(lv_type(lv_get(&r, NULL, "image", w2)) == LV_IMAGE);
    assert(lv_type(lv_get(&r, NULL, "duration", sp1000)) == LV_NUMBER);
    lv_set(&r, NULL, "frame", sp1000, lv_num(1));
    assert(!r.failed);
  }
  assert(!r.failed);
 }
 // Emergency in-place collection: when one step outgrows the free
 // remainder, garbage from earlier steps frees without moving anything —
 // rooted values keep their content AND their raw heap addresses, and
 // values born during the current step survive unrooted.
 {
  static char junk[8192];
  memset(junk,'x',sizeof(junk)-1);junk[sizeof(junk)-1]=0;
  lv_collect(&r);
  lv_t keep=lv_text(&r,"keepsake",false);
  r.globals[0]=keep;
  const char *keep_raw=lv_cstr(&r,keep);
  while (LV_HEAP_BYTES-r.heap_used>2*sizeof(junk))
   lv_text(&r,junk,false); // unrooted garbage from "earlier steps"
  r.step_serial=r.allocation_serial; // the failing step begins here
  lv_t fresh=lv_text(&r,"fresh",false); // unrooted but current-step
  lv_t grown=lv_list(&r,0,NULL,false);
  r.globals[1]=grown;
  for (unsigned i=1;i<=4096 && !r.failed;i++)
   lv_set_at(&r,grown,i,lv_num(i)); // 64 KiB growth needs the emergency pass
  assert(!r.failed);
  assert(lv_count(&r,grown)==4096 && lv_numeric(lv_at(&r,grown,4096))==4096);
  assert(lv_cstr(&r,keep)==keep_raw && !strcmp(keep_raw,"keepsake"));
  assert(!strcmp(lv_cstr(&r,fresh),"fresh"));
  lv_t big=lv_text(&r,junk,false); // allocation failure path, same step
  assert(!r.failed && !strcmp(lv_cstr(&r,big),junk));
  r.globals[0]=(lv_t){0};r.globals[1]=lv_num(5);
  lv_collect(&r); // the between-steps compactor clears the holes
  assert(!r.failed);
 }
 call("undecompiled_bytecode",1,(lv_t[]){lv_text(&r,"unk26",false)});
 assert(r.failed);
 dg_linked_dispose(&d);dg_films_dispose(&d);dg_images_dispose(&d);
 puts("D10 profile bounds, top-channel staging, hover cache, controller window services, FileIO and transition passed");
}
