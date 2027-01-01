#include "director.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

// LZ8 revisits a labelled page after its heading was played. beginSprite
// clears the sound name while exitFrame still calls playFile("@:Sounds:" &
// EMPTY). An empty filename leaves playback alone, including a current voice.
// Original-projector evidence: tools/reference/stream-empty[-control].lingo,
// loaded Director 8.5.1r104 under Wine. This differs from the null-stream stop
// in clean ScummVM 41ac2b31847622d0662d22c03fe6979e3b43cfbc sound.cpp.
static dg_runtime_t director;
static lv_runtime_t values;
static bool busy;
static unsigned starts, stops, lookups;
static const lv_movie_t code = {.name="STREAM.DXR"};
static const dg_frame_t frames[] = {{0,0}};
static const dg_movie_t movie = {.code=&code,.id=1,.tempo=30,
  .frame_count=1,.frames=frames};

static const char *movie_path(void *context) {
  (void)context;
  return "C:\\DATA\\LEXIKON\\";
}
static const char *stream_name(void *context, const char *name) {
  (void)context;
  lookups++;
#ifdef DIRECTOR64_STREAM_PATHS
  const char *folder = "lexikon/sounds/";
#else
  const char *folder = "sounds/";
#endif
  size_t prefix = strlen(folder);
  if (strncmp(name,folder,prefix)) return NULL;
  if (!strcmp(name+prefix,"title")) return "packaged-title";
  if (!strcmp(name+prefix,"absent-from-source")) return "";
  return NULL;
}
static void play_file(void *context, unsigned channel, const char *name) {
  (void)context;
  assert(channel == 0);
  if (name) {
    assert(!strcmp(name,"packaged-title"));
    starts++;
    busy = true;
  } else {
    stops++;
    busy = false;
  }
}
static void sound(void *context, unsigned channel, const dg_member_t *member) {
  assert(!member);
  play_file(context,channel,NULL);
}
static bool sound_busy(void *context, unsigned channel) {
  (void)context;
  return channel == 0 && busy;
}
static unsigned sound_position(void *context, unsigned channel) {
  return sound_busy(context,channel) ? 750 : 0;
}
static unsigned stream_duration(void *context, unsigned channel) {
  return sound_busy(context,channel) ? 3000 : 0;
}
static void boot(void) {
  busy = false;
  starts = stops = lookups = 0;
  dg_init(&director,&values,(dg_platform_t){.movie_path=movie_path,
    .stream_name=stream_name,.play_file=play_file,.stream_duration=stream_duration,
    .sound=sound,.sound_position=sound_position,.sound_busy=sound_busy},NULL,NULL,0,42);
  assert(dg_enter(&director,&movie,1,NULL,0));
}
static void play(int channel, const char *name) {
  lv_t out = {0};
  bool yield = false;
  lv_t args[] = {lv_num(channel),lv_text(&values,name,false)};
  assert(values.services.call(&values,"sound_playfile",2,args,&out,&yield));
  assert(!yield);
}
int main(void) {
  const char *empty_names[] = {"", "@:", "@:Sounds:", "C:\\", "C:\\absent\\",
    "Sounds/", "/absent/"};
  for (unsigned i=0; i<sizeof(empty_names)/sizeof(*empty_names); i++) {
    boot();
    play(1,"@:Sounds:TITLE.AIF");
    lv_t position = lv_get(&values,NULL,"currenttime",lv_make(LV_SOUND,1));
    lv_t duration = lv_get(&values,NULL,"endtime",lv_make(LV_SOUND,1));
    assert(lv_is_float(position) && lv_numeric(position) == 750);
    assert(lv_is_float(duration) && lv_numeric(duration) == 3000);
    assert(lv_numeric(lv_binary(&values,"/",position,duration)) == 0.25);
    assert(lv_numeric(lv_get(&values,NULL,"endtime",lv_make(LV_SOUND,2))) == 0);
    assert(!values.failed && busy && starts == 1 && lookups == 1);
    director.sound_paused[0] = true;
    director.fade_duration[0] = 60;
    unsigned serial = director.sound_serial[0];
    play(1,empty_names[i]);
    assert(!values.failed && !values.script_error_count);
    assert(busy && stops == 0 && starts == 1 && lookups == 1);
    assert(director.sound_paused[0] && director.fade_duration[0] == 60);
    assert(director.sound_puppet[0] && director.sound_serial[0] == serial);
    assert(director.linked_sound_owner[0] == &director);
    play(1,"@:Sounds:title.aif");
    assert(!values.failed && busy && starts == 2 && lookups == 2);
    boot();
    play(1,empty_names[i]);
    assert(!values.failed && !busy && !starts && !stops && !lookups);
    assert(!director.sound_puppet[0] && !director.linked_sound_owner[0]);
  }
  // A named file verified absent from this edition is ignored just like the
  // original projector. Test both a pending stream and an idle channel.
  boot();
  play(1,"@:Sounds:title.aif");
  director.sound_paused[0] = true;
  director.fade_duration[0] = 60;
  unsigned serial = director.sound_serial[0];
  play(1,"@:Sounds:ABSENT-FROM-SOURCE.AIF");
  assert(!values.failed && !values.script_error_count);
  assert(busy && starts == 1 && stops == 0 && lookups == 2);
  assert(director.sound_paused[0] && director.fade_duration[0] == 60);
  assert(director.sound_puppet[0] && director.sound_serial[0] == serial);
  assert(director.linked_sound_owner[0] == &director);
  boot();
  play(1,"@:Sounds:absent-from-source.aif");
  assert(!values.failed && !values.script_error_count);
  assert(!busy && !starts && !stops && lookups == 1);
  assert(!director.sound_puppet[0] && !director.linked_sound_owner[0]);

  // D7 quiz-missing-stream.lingo continues past an absent voice on an
  // idle channel. An unexplained package miss remains a hard failure.
  dg_profile_t profile = director.profile;
  profile.version = 700;
  profile.full_engine = true;
  profile.d85 = false;
  dg_set_profile(&director, profile);
  play(1,"@:Sounds:absent-from-source.aif");
  assert(!values.failed && !values.script_error_count);
  assert(!busy && !starts && !stops && lookups == 2);
  play(1,"@:Sounds:missing-title.aif");
  assert(values.failed && strstr(values.error,"missing packaged streamed sound"));

  boot();
  play(1,"@:Sounds:absent-from-source.aif");
  // An unexplained package miss still reports a completeness failure.
  play(1,"@:Sounds:title.aif");
  play(1,"@:Sounds:missing-title.aif");
  assert(values.failed && busy && starts == 1 && stops == 0 && lookups == 3);
  assert(strstr(values.error,"missing packaged streamed sound"));
  boot();
  play(0,"");
  assert(values.failed && !starts && !stops && !lookups);
  assert(strstr(values.error,"sound channel"));
  puts("Empty or source-absent stream retains playback; unexplained package miss fails");
}
