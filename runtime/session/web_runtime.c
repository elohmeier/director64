// The runtime host of the web player and Android TV: one shared engine
// instance, the platform services it calls, the save device and the service
// step. The page (site/player.js) and the Android host (jni/main.c) drive it
// frame by frame; the Node probe harness (node/probe.mjs) drives the same
// functions through a line protocol, so fuzzing and journeys exercise exactly
// what the players run.
#include "game_profile.h" // generated from the game's game.toml [player] table
#include "ink.h"
#include "web_runtime.h"
#include "compositor.h"
#include "game.h"
#include "stream_name.h"
#include "user_files.h"
#include "json_text.h"
#include "input.h"
#include "printing.h"
#include "session_input.h"
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <ctype.h>
#include <string.h>
#include <strings.h>
#ifdef __EMSCRIPTEN__
#include <emscripten.h>
#else
#define EMSCRIPTEN_KEEPALIVE
#endif

// The game arrives as a package (docs/package-format.md); this build links
// no game data, only the unified engine configured by game_profile.h.
#include "package.h"
static const uint8_t runtime_abi[DG_PACKAGE_ABI_BYTES] = DIRECTOR64_ABI;
static dg_package_t package;
static char package_error[256];
static const dg_movie_t *const *dg_registry;
static unsigned dg_registry_count;
static const char *const *global_names;
static unsigned global_count;

static lv_runtime_t values;
static dg_runtime_t director;
static input_state_t pointer;
static input_sample_t pad;
static uint32_t pad_arrow_owned[4];
static wc_t compositor;
static wc_gpu_t gpu_backend;
static web_host_t host;
static bool booted;
static bool probe_render;
static bool probe_trace;
#ifdef __EMSCRIPTEN__
static bool profile_render;
#endif
static uint64_t *probe_frames;
static unsigned probe_frame_count, probe_frame_capacity;
EMSCRIPTEN_KEEPALIVE void d64_probe_render(int enabled) { probe_render = enabled != 0; }
// Opt-in per-service-frame checksums catch transient corruption that heals
// before a multi-tick input command returns. No storage is kept in play mode.
EMSCRIPTEN_KEEPALIVE void d64_probe_trace(int enabled) {
  probe_trace = enabled != 0;
  probe_frame_count = 0;
  if (!enabled) { free(probe_frames); probe_frames = NULL; probe_frame_capacity = 0; }
}
EMSCRIPTEN_KEEPALIVE const uint64_t *d64_probe_trace_data(void) { return probe_frames; }
EMSCRIPTEN_KEEPALIVE unsigned d64_probe_trace_count(void) { return probe_frame_count; }
static unsigned stage_width(void) {
  return compositor.width ? compositor.width : dg_profile_default().stage_width;
}
static unsigned stage_height(void) {
  return compositor.height ? compositor.height : dg_profile_default().stage_height;
}
static void probe_sample(void) {
  if (!probe_trace) return;
  if (probe_frame_count == probe_frame_capacity) {
    unsigned capacity = probe_frame_capacity ? probe_frame_capacity * 2 : 64;
    if (capacity > 100000) capacity = 100000;
    if (probe_frame_count == capacity) { lv_fail(&values, "probe frame trace limit exceeded"); return; }
    uint64_t *frames = realloc(probe_frames, capacity * sizeof(*frames));
    if (!frames) { lv_fail(&values, "probe frame trace allocation failed"); return; }
    probe_frames = frames; probe_frame_capacity = capacity;
  }
  uint64_t hash = UINT64_C(14695981039346656037);
  size_t count = (size_t)stage_width() * stage_height();
  for (size_t i = 0; i < count; i++) {
    hash ^= compositor.pixels[i]; hash *= UINT64_C(1099511628211);
  }
  probe_frames[probe_frame_count++] = hash;
}
EMSCRIPTEN_KEEPALIVE void d64_render_cache(int enabled) {
  wc_cache_enabled(&compositor, enabled != 0);
}
EMSCRIPTEN_KEEPALIVE void d64_render_clip(int enabled) {
  if(compositor.film_clip_disabled != (enabled==0)) {
    compositor.film_clip_disabled=enabled==0;compositor.drawn=false;
  }
}
EMSCRIPTEN_KEEPALIVE void d64_render_work_reset(void) {
  memset(&compositor.work,0,sizeof(compositor.work));
#ifdef __EMSCRIPTEN__
  profile_render=true;
#endif
}
EMSCRIPTEN_KEEPALIVE int d64_render_budget(unsigned bytes) {
  if(bytes<1024u*1024u || bytes>512u*1024u*1024u)return 0;
  compositor.image_budget=bytes;return 1;
}
static unsigned seed;
static float served_gain[DG_SOUND_CHANNELS];
// The 128 KiB save image, erased. The host fills it from durable storage
// before boot and persists it after every committed save.
static uint8_t flash[WEB_FLASH_BYTES];
static bool flash_dirty;
static char output[1 << 20];
static size_t output_length;

static void emit(const char *format, ...) {
  if (output_length >= sizeof(output) - 1)
    return;
  va_list args;
  va_start(args, format);
  int n = vsnprintf(output + output_length, sizeof(output) - output_length,
                    format, args);
  va_end(args);
  if (n > 0)
    output_length += (size_t)n < sizeof(output) - output_length
                         ? (size_t)n
                         : sizeof(output) - output_length - 1;
}

static bool flash_read(void *ctx, size_t offset, void *data, size_t length) {
  (void)ctx;
  if (offset > sizeof(flash) || length > sizeof(flash) - offset)
    return false;
  memcpy(data, flash + offset, length);
  return true;
}
static bool flash_write(void *ctx, size_t offset, const void *data,
                        size_t length) {
  (void)ctx;
  if (offset > sizeof(flash) || length > sizeof(flash) - offset)
    return false;
  memcpy(flash + offset, data, length);
  flash_dirty = true;
  return true;
}
static bool read_file(void *ctx, const char *name, char *out, unsigned cap,
                      unsigned *length) {
  (void)ctx;
  if (game_read_file(name, out, cap, length)) return true;
#ifdef GAME_DATA_FOLDER
  // Installed defaults remain read-only; the save adapter takes precedence
  // after a profile has been edited. Resolve a basename in the declared
  // virtual data folder, without opening arbitrary host paths.
  const char *base = name;
  for (const char *p = name; *p; p++)
    if (*p == '/' || *p == '\\' || *p == ':') base = p + 1;
  char path[256];
  int n = snprintf(path, sizeof(path), "%s/%s", GAME_DATA_FOLDER, base);
  if (!*base || n < 0 || n >= (int)sizeof(path)) return false;
  for (int i = (int)strlen(GAME_DATA_FOLDER) + 1; i < n; i++)
    path[i] = (char)toupper((unsigned char)path[i]);
  int32_t size = host.data ? host.data(host.ctx, path, NULL, 0) : -1;
  if (size < 0 || (uint32_t)size >= cap) return false;
  int32_t read = host.data(host.ctx, path, (uint8_t *)out, cap);
  if (read != size) return false;
  out[size] = 0; *length = (unsigned)size;
  return true;
#else
  return false;
#endif
}
static bool write_file(void *ctx, const char *name, const char *data,
                       unsigned length) {
  (void)ctx;
  bool ok = game_write_file(name, data, length);
  // The archive has committed a generation to the flash image; the page makes
  // it durable and reports it only once its own write has succeeded.
  if (flash_dirty && host.save_commit)
    host.save_commit(host.ctx, ok);
  flash_dirty = false;
  return ok;
}
static bool file_exists(void *ctx, const char *name) {
  (void)ctx;
  if (game_file_exists(name)) return true;
#ifdef GAME_DATA_FOLDER
  const char *base = name;
  for (const char *p = name; *p; p++) if (*p == '/' || *p == '\\' || *p == ':') base = p + 1;
  char path[256];
  int n = snprintf(path, sizeof(path), "%s/%s", GAME_DATA_FOLDER, base);
  if (!*base || n < 0 || n >= (int)sizeof(path)) return false;
  for (int i = (int)strlen(GAME_DATA_FOLDER) + 1; i < n; i++) path[i] = (char)toupper((unsigned char)path[i]);
  return host.data && host.data(host.ctx, path, NULL, 0) >= 0;
#else
  return false;
#endif
}
static bool remove_file(void *ctx, const char *name) {
  (void)ctx;
  bool ok = game_remove_file(name);
  if (flash_dirty && host.save_commit) host.save_commit(host.ctx, ok);
  flash_dirty = false;
  return ok;
}
static bool rename_file(void *ctx, const char *old, const char *name) {
  (void)ctx;
  bool ok = game_rename_file(old, name);
  if (flash_dirty && host.save_commit) host.save_commit(host.ctx, ok);
  flash_dirty = false;
  return ok;
}
#include "audio.inc"
static void trace(void *ctx, const char *text) {
  (void)ctx;
  if (host.trace)
    host.trace(host.ctx, text);
}
// A playFile stream holds its channel for as long as it plays: the length
// the host answers.
static void play_file(void *ctx, unsigned channel, const char *name) {
  (void)ctx;
  if (channel >= DG_SOUND_CHANNELS)
    return;
  sound_loops[channel].looping = false;
  sound_loops[channel].rate = 0;
  sound_paused[channel] = false;
  unsigned milliseconds = host.stream ? host.stream(host.ctx, channel, name) : 0;
  busy_until[channel] = director.ticks + (milliseconds * 60u + 999u) / 1000u;
  sound_started[channel] = director.ticks;
  sound_is_stream[channel] = name != NULL && milliseconds > 0;
  sound_count++;
}
// Shipped read-only data (the exercise task databases), by the runtime's
// virtual "folder/path"; a file larger than the buffer reads as incomplete.
static bool read_data(void *ctx, const char *name, char *out, unsigned cap,
                      unsigned *length) {
  (void)ctx;
  int32_t size = host.data ? host.data(host.ctx, name, NULL, 0) : -1;
  if (size < 0)
    return false;
  if ((uint32_t)size > cap) {
    *length = 0;
    return false;
  }
  *length = (unsigned)host.data(host.ctx, name, (uint8_t *)out, cap);
  return true;
}
// A registered movie by authored stem (case-insensitive, extension ignored)
// or, with a NULL stem, by scene file id; every movie stays resident here.
static const dg_movie_t *find_movie(void *ctx, const char *stem, unsigned file) {
  (void)ctx;
  for (unsigned i = 0; i < dg_registry_count; i++) {
    const dg_movie_t *m = dg_registry[i];
    if (!stem) {
      if (m->id == file)
        return m;
      continue;
    }
    const char *n = m->code->name;
    unsigned k = 0;
    for (; stem[k] && n[k] && n[k] != '.'; k++) {
      char a = stem[k], b = n[k];
      if (a >= 'a' && a <= 'z') a -= 32;
      if (b >= 'a' && b <= 'z') b -= 32;
      if (a != b)
        break;
    }
    if (!stem[k] && (!n[k] || n[k] == '.'))
      return m;
  }
  return NULL;
}
static bool hit(void *ctx, const dg_member_t *m, unsigned ink, int x, int y) {
  (void)ctx;
  return wc_hit(&compositor, &values, m, ink, x, y);
}
static bool rich_text(void *ctx,const char *text,int width,int height,const dg_text_format_t *formats,unsigned count,uint32_t *out) {
  (void)ctx;return host.rich_text && host.rich_text(host.ctx,text,width,height,formats,count,out);
}
static int rich_layout(void *ctx,const char *text,int width,int height,const dg_text_format_t *formats,unsigned count,int16_t *boxes,int max) {
  (void)ctx;return host.rich_layout?host.rich_layout(host.ctx,text,width,height,formats,count,boxes,max):0;
}
static uint32_t read_asset(void *ctx, const char *name, uint8_t *out,
                           uint32_t cap) {
  (void)ctx;
  return host.asset ? host.asset(host.ctx, name, out, cap) : 0;
}
static const uint8_t *view_asset(void *ctx, const char *name, uint32_t *length) {
  (void)ctx;
  return host.asset_view ? host.asset_view(host.ctx, name, length) : NULL;
}
static bool video_frame(void *ctx, const dg_runtime_t *owner, unsigned sprite, uint32_t *out, uint32_t cap,
                        unsigned *width, unsigned *height) {
  (void)ctx;
  sprite = dg_video_player_id(owner, sprite);
  return host.video_frame &&
         host.video_frame(host.ctx, sprite, out, cap, width, height);
}
static bool video_yuv(void *ctx, const dg_runtime_t *owner, unsigned sprite,
                      wc_video_yuv_t *out) {
  (void)ctx;
  sprite = dg_video_player_id(owner, sprite);
  return host.video_yuv && host.video_yuv(host.ctx, sprite, out);
}
static bool text_position(void *ctx,uint32_t member,int position,int *x,int *y) {
  (void)ctx;dg_runtime_t *active=(dg_runtime_t *)values.context;
  if (dg_p_d10(&active->profile))
    active=dg_member_context(active,member);
  const dg_member_t *m=dg_member(active,member);if(!m)return false;
  const char *text=m->text;
  for(unsigned j=0;j<active->field_count;j++)if(active->field_members[j]==member)
    text=lv_cstr(&values,values.roots[DG_FIELD_TEXT_ROOT+j]);
  unsigned width=m->width,height=m->height;
  if (dg_p_cap_text_box(&active->profile))
    dg_text_dimensions(active,m->id,false,&width,&height);
  (void)height;return wc_text_position(&compositor,active,m,text,(int)width,position,x,y);
}
// The character of a text member under (x, y) of its box, as the host sets
// the text the compositor draws: the field's live text, in the sprite's
// rectangle or the member's own size.
static int text_height(void *ctx,uint32_t member,unsigned width) {
  (void)ctx;dg_runtime_t *active=(dg_runtime_t *)values.context;
  if (dg_p_d10(&active->profile))
    active=dg_member_context(active,member);
  const dg_member_t *m=dg_member(active,member);if(!m)return -1;
  const char *text=m->text;
  for(unsigned j=0;j<active->field_count;j++)if(active->field_members[j]==member)
    text=lv_cstr(&values,values.roots[DG_FIELD_TEXT_ROOT+j]);
  return wc_text_height(&compositor,active,m,text,(int)width);
}
static int text_char_at(void *ctx, uint32_t member, unsigned sprite, int x, int y) {
  (void)ctx;
  dg_runtime_t *active = (dg_runtime_t *)values.context;
  if (dg_p_d10(&active->profile))
    active=dg_member_context(active,member);
  const dg_member_t *m = dg_member(active, member);
  if (!m)
    return -1;
  const char *text = m->text;
  for (unsigned j = 0; j < active->field_count; j++)
    if (active->field_members[j] == m->id)
      text = lv_cstr(&values, values.roots[DG_FIELD_TEXT_ROOT + j]);
  unsigned member_width,member_height;dg_text_dimensions(active,m->id,false,&member_width,&member_height);
  int width=(int)member_width,height=(int)member_height;
  if (sprite && sprite < DG_SPRITES) {
    dg_sprite_t flat = active->sprites[sprite];
    flat.value.rotation = flat.value.skew = 0;
    flat.custom_quad = flat.flip_h = flat.flip_v = false;
    int l, t, r, b;
    dg_sprite_bounds(active, &flat, &l, &t, &r, &b);
    width = r - l;
    height = b - t;
  }
  return wc_text_char_at(&compositor, active, m, text, width, height, x, y);
}
static bool member_resident(void *ctx,uint32_t member,bool load) {
  (void)ctx;return wc_member_resident(&compositor,dg_member_context((dg_runtime_t *)values.context,member),member,load);
}
static bool read_image(void *ctx, uint32_t member, dg_pixel_image_t *out) {
  (void)ctx;
  return wc_read_image(&compositor, dg_member_context((dg_runtime_t *)values.context,member), member, out);
}
static bool flash_field_hit(void *ctx, dg_runtime_t *owner,
                            struct dg_flash_instance *field, float x, float y) {
  (void)ctx;
  return wc_flash_field_hit(&compositor, owner, field, x, y);
}
static void capture_stage(void *ctx, uint32_t member) {
  (void)ctx;
  wc_capture_stage(&compositor, member);
}
static bool rasterize(void *ctx, const char *text, int width, int height,
                      const wc_text_style_t *style, uint8_t *coverage) {
  (void)ctx;
  return host.text && host.text(host.ctx, text, width, height, style, coverage);
}
static int layout(void *ctx, const char *text, int width, int height,
                  const wc_text_style_t *style, int16_t *boxes, int max_chars) {
  (void)ctx;
  return host.layout ? host.layout(host.ctx, text, width, height, style, boxes, max_chars) : 0;
}

// The folder `the moviePath` names, or NULL for the drive root "C:\": a
// port's engine that locates itself from its folder answers its own.
static const char *game_movie_path(void *ctx) {
  (void)ctx;
#ifdef GAME_MOVIE_PATH
  return GAME_MOVIE_PATH;
#elif defined(GAME_STREAM_ROOT)
#ifdef GAME_MOVIE_PATHS
  static const char *const paths[][2] = {GAME_MOVIE_PATHS};
  const char *movie = director.movie ? director.movie->code->name : "";
  for (unsigned i = 0; paths[i][0]; i++) if (!strcmp(paths[i][0], movie)) return paths[i][1];
#endif
  static const char *const folders[][2] = {GAME_MOVIE_FOLDERS};
  const char *name=director.movie ? director.movie->code->name : "";
  const char *split=strstr(name,"__");
  for (unsigned i=0;split && folders[i][0];i++)
    if ((size_t)(split-name)==strlen(folders[i][0]) && !strncmp(name,folders[i][0],(size_t)(split-name)))
      return folders[i][1];
  return GAME_STREAM_ROOT;
#else
  return NULL;
#endif
}
static const char *game_stream_name(void *ctx, const char *name) {
  (void)ctx;
#ifdef GAME_STREAM_NAMES
  static const char *const names[] = {GAME_STREAM_NAMES};
  return dg_stream_name(names, name);
#else
  return name;
#endif
}
// The shipped read-only data folder FileIO reads from, or NULL.
static const char *game_data_folder(void *ctx) {
  (void)ctx;
#ifdef GAME_DATA_FOLDER
  return GAME_DATA_FOLDER;
#else
  return NULL;
#endif
}
// The authored long name find() last resolved through its 8.3 truncation.
static char found_alias[40];
static void remember_alias(const char *name) {
  size_t n = 0;
  for (; name[n] && n + 1 < sizeof(found_alias); n++)
    found_alias[n] = name[n];
  if (!strchr(name, '.'))
    for (const char *p = ".dxr"; *p && n + 1 < sizeof(found_alias); p++)
      found_alias[n++] = *p;
  found_alias[n] = 0;
}
static const dg_movie_t *find(const char *name) {
  char normalized[64];
  found_alias[0] = 0;
  snprintf(normalized, sizeof(normalized), "%s", name);
  for (char *p = normalized; *p; p++)
    if (*p >= 'a' && *p <= 'z')
      *p -= 32;
  if (!strchr(normalized, '.') && strlen(normalized) + 4 < sizeof(normalized))
    strcat(normalized, ".DXR");
  // Shockwave and unprotected movies convert as .DXR.
  char *ext = strrchr(normalized, '.');
  if (ext && (!strcmp(ext, ".DCR") || !strcmp(ext, ".DIR")))
    memcpy(ext, ".DXR", 4);
  for (unsigned i = 0; i < dg_registry_count; i++)
    if (!strcmp(dg_registry[i]->code->name, normalized))
      return dg_registry[i];
  // Joliet discs name movies by their long names ("Baumhoehle"); the
  // primary volume the importer reads holds the 8.3 truncation.
  char *dot = strchr(normalized, '.');
  // The stem after a folder qualifier ("SCHWEINESPIEL__SCHWEINE") is the
  // part the disc truncated.
  char *stem = normalized;
  for (char *q = strstr(normalized, "__"); q && q < dot; q = strstr(q + 2, "__"))
    stem = q + 2;
  if (dot && dot - stem > 8) {
    memmove(stem + 8, dot, strlen(dot) + 1);
    for (unsigned i = 0; i < dg_registry_count; i++)
      if (!strcmp(dg_registry[i]->code->name, normalized)) {
        if (dg_p_d10(&director.profile))
          remember_alias(name);
        return dg_registry[i];
      }
  }
  return NULL;
}
// A movie a folder-qualified port names by path (source.rs
// policy_source_files: FOLDER__NAME): the folder the path names, then the
// current movie's own folder, then the plain name.
static void qualifier(const char *from, size_t length, char *out, size_t size) {
  size_t n = 0;
  for (size_t i = 0; i < length && n + 1 < size; i++) {
    char c = from[i];
    c = (char)toupper((unsigned char)c);
    out[n++] = (isalnum((unsigned char)c) || c == '_' || c == '-') ? c : '_';
  }
  out[n] = 0;
}
// The disc's 8.3 spelling of a long name: letters and digits only, eight
// at most ("Intro_Dach" is INTRODAC).
static void short_name(const char *name, char *out, size_t size) {
  const char *dot = strrchr(name, '.');
  size_t n = 0;
  for (const char *p = name; *p && p != dot && n < 8 && n + 1 < size; p++)
    if (isalnum((unsigned char)*p))
      out[n++] = *p;
  snprintf(out + n, size - n, "%s", dot ? dot : "");
}
static const dg_movie_t *find_path_stem(const char *path, const char *movie) {
  char stem[64];
  const char *base = path;
  const char *folder = NULL;
  size_t folder_length = 0;
  for (const char *p = path; *p; p++)
    if (*p == ':' || *p == '\\' || *p == '/') {
      if (p > base && !(p - base == 1 && *base == '@')) {
        folder = base;
        folder_length = (size_t)(p - base);
      }
      base = p + 1;
    }
  snprintf(stem, sizeof(stem), "%s", movie);
  char candidate[160], prefix[64];
  if (folder) {
    qualifier(folder, folder_length, prefix, sizeof(prefix));
    snprintf(candidate, sizeof(candidate), "%s__%s", prefix, stem);
    const dg_movie_t *m = find(candidate);
    if (m) {
      remember_alias(stem);
      return m;
    }
  }
  const char *current = director.movie ? director.movie->code->name : "";
  const char *split = strstr(current, "__");
  if (split && (size_t)(split - current) < sizeof(prefix)) {
    snprintf(prefix, sizeof(prefix), "%.*s", (int)(split - current), current);
    snprintf(candidate, sizeof(candidate), "%s__%s", prefix, stem);
    const dg_movie_t *m = find(candidate);
    if (m) {
      remember_alias(stem);
      return m;
    }
  }
  return find(stem);
}
static const dg_movie_t *find_path(const char *path, const char *movie) {
  const dg_movie_t *m = find_path_stem(path, movie);
  char short_stem[64];
  short_name(movie, short_stem, sizeof(short_stem));
  if (m || !strcmp(short_stem, movie))
    return m;
  m = find_path_stem(path, short_stem);
  if (m)
    remember_alias(movie);
  return m;
}
static bool enter(const dg_movie_t *movie, unsigned frame) {
  const dg_movie_t *shared[DG_FILES];
  unsigned count = 0;
  if (!movie) {
    lv_fail(&values, "missing movie");
    return false;
  }
  for (unsigned i = 0; i < movie->cast_count; i++)
    if (movie->casts[i].file != movie->id)
      for (unsigned j = 0; j < dg_registry_count; j++)
        if (dg_registry[j]->id == movie->casts[i].file) {
          bool added = false;
          for (unsigned k = 0; k < count; k++)
            if (shared[k] == dg_registry[j])
              added = true;
          if (!added && count < DG_FILES)
            shared[count++] = dg_registry[j];
        }
  emit("ENTER %s frame=%u tick=%u\n", movie->code->name, frame, director.ticks);
  if (host.trace) {
    char line[96];
    snprintf(line, sizeof(line), "ENTER %s frame=%u tick=%u",
             movie->code->name, frame, director.ticks);
    host.trace(host.ctx, line);
  }
  if (dg_p_d10(&director.profile)) {
    memcpy(director.movie_alias, found_alias, sizeof(director.movie_alias));
    found_alias[0] = 0;
  }
  return dg_enter(&director, movie, frame, shared, count);
}

void web_runtime_host(web_host_t h) { host = h; }

EMSCRIPTEN_KEEPALIVE uint8_t *d64_flash(void) { return flash; }
EMSCRIPTEN_KEEPALIVE unsigned d64_flash_bytes(void) { return sizeof(flash); }
EMSCRIPTEN_KEEPALIVE int d64_flash_import(const uint8_t *data, unsigned length) {
  return game_save_import(flash, sizeof(flash), data, length);
}

// Loads the game package the runtime then boots. Returns false with
// d64_package_error() naming the check that rejected it.
EMSCRIPTEN_KEEPALIVE int d64_load_package(const uint8_t *data, size_t length) {
  if (booted)
    return 0; // the loaded movies back the running engine
  dg_package_free(&package);
  dg_registry = NULL;
  dg_registry_count = global_count = 0;
  if (!dg_package_load(&package, data, length, runtime_abi, package_error,
                       sizeof(package_error)))
    return 0;
  dg_registry = package.registry;
  dg_registry_count = package.movie_count;
  global_names = package.globals;
  global_count = package.global_count;
  lv_use_symbols(package.symbols);
  return 1;
}
EMSCRIPTEN_KEEPALIVE const char *d64_package_error(void) { return package_error; }

#include "video.inc"
#include "flash_audio.inc"
#include "lifecycle.inc"
// A fresh boot: volatile state resets, only the save image persists.
// Returns the save status; anything but valid or blank has already failed the
// runtime without touching the flash image.
EMSCRIPTEN_KEEPALIVE int d64_boot(unsigned random_seed) {
  if (!dg_registry_count) {
    lv_fail(&values, "no game package loaded");
    return -1;
  }
  release_runtime();
  booted = true;
  seed = random_seed;
  memset(busy_until, 0, sizeof(busy_until));
  memset(sound_paused, 0, sizeof(sound_paused));
  memset(sound_loops, 0, sizeof(sound_loops));
  memset(sound_started, 0, sizeof(sound_started));
  for (unsigned i = 0; i < DG_SOUND_CHANNELS; i++)
    served_gain[i] = -1.0f;
  dg_profile_t defaults = dg_profile_default();
  dg_profile_t profile = package.profile.version ? package.profile : defaults;
  profile.stage_width = defaults.stage_width;
  profile.stage_height = defaults.stage_height;
  profile.source_cursor_mask = defaults.source_cursor_mask;
  profile.color_depth = defaults.color_depth;
  profile.stream_paths = defaults.stream_paths;
  profile.save_slot_bytes = defaults.save_slot_bytes;
  profile.media_root = defaults.media_root;
  const bool modern = dg_p_modern(&profile);
  const bool d10 = dg_p_d10(&profile);
  const bool extended = dg_p_extended(&profile);
  const bool text_box = dg_p_cap_text_box(&profile);
  wc_init_stage(&compositor,
                (wc_host_t){.read = read_asset,
                            .view = host.asset_view ? view_asset : NULL,
                            .text = rasterize, .layout = layout,
                            .rich_text = modern ? rich_text : NULL,
                            .rich_layout = modern ? rich_layout : NULL,
                            .video_frame = video_frame,
                            .video_yuv = host.video_yuv ? video_yuv : NULL},
                (size_t)WEB_IMAGE_BUDGET, profile.stage_width, profile.stage_height);
  if (gpu_backend.begin_scene)
    wc_set_gpu(&compositor, gpu_backend);
  dg_platform_t platform = {
      .nth_file = game_nth_file, .directory = game_directory, .long_date = game_long_date,
#ifdef GAME_SAVE_PATHS
      .file_paths = true,
#endif
      .read_file = read_file, .write_file = write_file,
      .file_exists = file_exists,
      .sound = sound, .sound_pause = sound_pause, .sound_busy = sound_busy,
      .sound_break_loop = sound_break_loop,
      .trace = trace, .hit = hit};
  if (extended) {
    platform.sound_position = sound_position;
    platform.text_position = text_position;
  }
  if (d10) {
    platform.stream_name = game_stream_name;
    platform.remove_file = remove_file;
    platform.rename_file = rename_file;
    platform.play_file = play_file;
    platform.find_movie = find_movie;
    platform.movie_path = game_movie_path;
    platform.data_folder = game_data_folder;
    platform.read_data = read_data;
    platform.capture_stage = capture_stage;
    platform.read_image = read_image;
    platform.member_resident = member_resident;
    platform.flash_field_hit = flash_field_hit;
  }
  if (text_box) {
    platform.text_char_at = text_char_at;
    platform.text_height = text_height;
  }
  dg_init_profile(&director, &values, profile, platform, NULL, global_names, global_count,
                  random_seed);
  input_init_stage(&pointer, (int)profile.stage_width, (int)profile.stage_height);
  pad = (input_sample_t){0};
  memset(pad_arrow_owned, 0, sizeof(pad_arrow_owned));
  game_print_init(&values);
  save_status_t status = game_save_load((save_backend_t){flash_read, flash_write, NULL});
  if (status != SAVE_VALID && status != SAVE_BLANK) {
    lv_fail(&values, "Save data unreadable; existing saves were not changed");
    return (int)status;
  }
  enter(find(DIRECTOR64_ENTRY_MOVIE), 1);
  return (int)status;
}

static bool step(int x, int y, unsigned buttons) {
  input_sample_t sample = {.connected = true, .buttons = (uint16_t)buttons};
  if (game_print_input(&sample))
    return true;
  if (dg_transition_ready(&director)) {
    char movie[sizeof(director.next_movie)];
    snprintf(movie, sizeof(movie), "%s", director.next_movie);
    unsigned frame = director.next_movie_frame;
    const dg_movie_t *target;
    char path[96] = "";
    if (dg_p_d10(&director.profile)) {
      target = find_path(director.next_movie_path, movie);
      snprintf(path, sizeof(path), "%s", director.next_movie_path);
      director.next_movie_path[0] = 0;
    } else {
      target = find(movie);
    }
    if (!target && director.platform.trace) {
      char report[200];
      snprintf(report, sizeof(report), "MOVIE_MISSING %s %s", path, movie);
      director.platform.trace(director.context, report);
    }
    if (!enter(target, frame ? frame : 1))
      return false;
  }
#ifdef GAME_RIGHT_MOUSE_MOVIE
  const char *right_mouse_movie = GAME_RIGHT_MOUSE_MOVIE;
#else
  const char *right_mouse_movie = NULL;
#endif
  if (!dg_session_input(&director, &sample, right_mouse_movie))
    return true;
  bool ok = dg_tick(&director, x, y, (buttons & INPUT_A) != 0, DG_SERVICE_BUDGET);
  dg_update_stage(&director);
  // The compositor reads changed field values as text, without coercion.
  for (unsigned i = 0; i < director.field_count; i++)
    (void)lv_cstr(&values, values.roots[DG_FIELD_TEXT_ROOT + i]);
  return ok && !values.failed;
}
static void serve_gain(void) {
  if (!host.gain)
    return;
  float volume = director.sound_level <= 0   ? 0.0f
                 : director.sound_level >= 7 ? 1.0f
                                             : director.sound_level / 7.0f;
  const bool modern = dg_p_modern(&director.profile);
  for (unsigned ch = 0; ch < DG_SOUND_CHANNELS; ch++) {
    float gain = volume;
    if (modern)
      gain *= director.channel_volume[ch] / 255.0f;
    if (gain != served_gain[ch]) {
      served_gain[ch] = gain;
      host.gain(host.ctx, ch, gain);
    }
  }
}

static void sync_host_media(void) {
  serve_gain();
  if (dg_p_d5(&director.profile) || dg_p_d10(&director.profile)) {
    update_videos();
    if (dg_p_d10(&director.profile))
      update_flash_audio();
  }
}

// One 60 Hz service tick with the page's mouse; `buttons` are input.h bits
// (INPUT_A for the left button, INPUT_B for the right). Returns 0 while
// running, 1 once the runtime has failed and 2 once the movie has quit.
EMSCRIPTEN_KEEPALIVE int d64_step(int x, int y, int buttons) {
  if (!booted || values.failed)
    return 1;
  if (director.quit)
    return 2;
  step(x, y, (unsigned)buttons);
  sync_host_media();
  return values.failed ? 1 : director.quit ? 2 : 0;
}
// ---- One logical controller and pointer ----
EMSCRIPTEN_KEEPALIVE void d64_pad(int connected, unsigned buttons,
                                 int stick_x, int stick_y) {
  pad = (input_sample_t){
      .connected = connected != 0,
      .buttons = (uint16_t)(connected ? buttons : 0),
      .stick_x = (int8_t)(stick_x < -128 ? -128 : stick_x > 127 ? 127 : stick_x),
      .stick_y = (int8_t)(stick_y < -128 ? -128 : stick_y > 127 ? 127 : stick_y)};
}
// A controller continues at the last physical pointer location.
EMSCRIPTEN_KEEPALIVE void d64_pointer_warp(int x, int y) {
  int max_x = (int)stage_width() - 10, max_y = (int)stage_height() - 10;
  pointer.x = (x < 8 ? 8 : x > max_x ? max_x : x) * INPUT_ONE;
  pointer.y = (y < 8 ? 8 : y > max_y ? max_y : y) * INPUT_ONE;
  // Physical-pointer mode may have observed a release without a pad tick.
  // Re-entering controller mode starts fresh button edges at this position.
  pointer.held = pointer.pressed = pointer.released = 0;
}
EMSCRIPTEN_KEEPALIVE int d64_pointer_x(void) { return pointer.x / INPUT_ONE; }
EMSCRIPTEN_KEEPALIVE int d64_pointer_y(void) { return pointer.y / INPUT_ONE; }
EMSCRIPTEN_KEEPALIVE int d64_native_cursor(void) {
  return wc_native_cursor(&director);
}
EMSCRIPTEN_KEEPALIVE unsigned d64_text_field(int x, int y);
// Returns as d64_step does, or 3 when A opens host text entry. That tick
// does not run; the host opens the field at d64_pointer_x/y instead.
EMSCRIPTEN_KEEPALIVE int d64_step_pad(void) {
  if (!booted || values.failed)
    return 1;
  if (director.quit)
    return 2;
#ifdef GAME_PAD_ARROWS_MOVIE
  dg_session_pad_arrows(&director, &pad, GAME_PAD_ARROWS_MOVIE, pad_arrow_owned);
#endif
  input_update(&pointer, &pad);
  int x = pointer.x / INPUT_ONE, y = pointer.y / INPUT_ONE;
  if ((pointer.pressed & INPUT_A) && d64_text_field(x, y))
    return 3;
  return d64_step(x, y, pointer.held);
}
// Text entry. When a press lands on an editable field the page (or the
// Android host) opens a text box over the field and pauses the game while it
// is open. The same checks decide when a field accepts entry. The field's stage
// rectangle is filled in for the page to place the box.
static int text_field_rect[4];
static unsigned text_field_at(dg_runtime_t *d,int x,int y) {
  if(d->text_pending)
    return 0;
  unsigned sprite = dg_mouse_hit(d, x, y);
  if (!sprite || sprite >= DG_SPRITES || !dg_text_editable(d, sprite))
    return 0;
  const dg_member_t *m = dg_member(d, d->sprites[sprite].value.member);
  if (!m || (m->type != 3 && m->type != 7))
    return 0;
  lv_t text = lv_get(&values, NULL, "text", lv_make(LV_MEMBER, (int32_t)m->id));
  if (strlen(lv_cstr(&values, text)) > 20)
    return 0;
  dg_bounds(d, sprite, &text_field_rect[0], &text_field_rect[1],
            &text_field_rect[2], &text_field_rect[3]);
  return sprite;
}
EMSCRIPTEN_KEEPALIVE unsigned d64_text_field(int x, int y) {
  if(!dg_p_extended(&director.profile) || !booted || values.failed)return 0;
  if(dg_p_d10(&director.profile) && director.window_visible && director.window_runtime &&
      x>=director.window_rect[0] && x<director.window_rect[2] &&
      y>=director.window_rect[1] && y<director.window_rect[3]) {
    dg_runtime_t *child=dg_window_begin(&director);if(!child)return 0;
    unsigned sprite=text_field_at(child,x-director.window_rect[0],y-director.window_rect[1]);
    dg_window_end(&director);
    if(sprite) {
      text_field_rect[0]+=director.window_rect[0];text_field_rect[2]+=director.window_rect[0];
      text_field_rect[1]+=director.window_rect[1];text_field_rect[3]+=director.window_rect[1];
      return DG_WINDOW_SPRITE|sprite;
    }
    return 0; // An occluded stage field cannot take input through the panel.
  }
  return text_field_at(&director,x,y);
}
EMSCRIPTEN_KEEPALIVE const int *d64_text_field_rect(void) { return text_field_rect; }
// Key fields. Mucklas (D8) takes its player name through its own keyDown
// handlers, with their letter sounds and length limit, rather than a
// committed edit; the host opens its keyboard over the field and sends each
// character as a key. The field
// at the pointer, or with `anywhere` the one taking a name now, while it
// does; its stage rectangle is filled in as d64_text_field's.
// The field a port's own keyDown handlers type a name into (game.toml
// [player.key_field]): either a member name inside frame ranges, or a sprite
// gated on a global state value.
static bool game_key_field(dg_runtime_t *d, unsigned sprite) {
#if defined(GAME_KEY_FIELD_SPRITE)
  return dg_session_key_field_global(d, sprite, GAME_KEY_FIELD_MOVIE,
                                     GAME_KEY_FIELD_SPRITE,
                                     GAME_KEY_FIELD_GLOBAL,
                                     GAME_KEY_FIELD_VALUE);
#elif defined(GAME_KEY_FIELD_MOVIE)
  static const unsigned frames[] = {GAME_KEY_FIELD_FRAMES};
  if (!d->movie || strcasecmp(d->movie->code->name, GAME_KEY_FIELD_MOVIE)) return false;
  bool inside = false;
  for (unsigned i = 0; i + 1 < sizeof(frames) / sizeof(*frames); i += 2)
    inside |= d->frame >= frames[i] && d->frame <= frames[i + 1];
  const dg_member_t *m = inside ? dg_member(d, d->sprites[sprite].value.member) : NULL;
  return m && m->name && !strcasecmp(m->name, GAME_KEY_FIELD_MEMBER);
#else
  (void)d;
  (void)sprite;
  return false;
#endif
}
EMSCRIPTEN_KEEPALIVE unsigned d64_key_field(int x, int y, int anywhere) {
  if (!booted || values.failed || values.depth)
    return 0;
  if (!dg_p_cap_keyboard(&director.profile))
    return 0;
  unsigned first = anywhere ? 1 : dg_mouse_hit(&director, x, y);
  unsigned last = anywhere ? DG_SPRITES - 1 : first;
  for (unsigned sprite = first; sprite && sprite <= last && sprite < DG_SPRITES; sprite++)
    if (game_key_field(&director, sprite)) {
      dg_bounds(&director, sprite, &text_field_rect[0], &text_field_rect[1],
                &text_field_rect[2], &text_field_rect[3]);
      return sprite;
    }
  return 0;
}
// The field's text as the keyboard starts from: a lone space is empty.
EMSCRIPTEN_KEEPALIVE const char *d64_text_value(unsigned sprite) {
  if (!dg_p_extended(&director.profile) && !dg_p_cap_keyboard(&director.profile))
    return "";
  if (dg_p_d10(&director.profile) && (sprite & DG_WINDOW_SPRITE)) {
    if(!booted || !director.window_visible || !director.window_runtime)return "";
    dg_runtime_t *child=dg_window_begin(&director);if(!child)return "";
    unsigned channel=sprite&~DG_WINDOW_SPRITE;
    const dg_member_t *m=channel && channel<DG_SPRITES ? dg_member(child,child->sprites[channel].value.member):NULL;
    const char *text=m?lv_cstr(&values,lv_get(&values,NULL,"text",lv_make(LV_MEMBER,(int32_t)m->id))):"";
    dg_window_end(&director);return strcmp(text," ")?text:"";
  }
  if (booted && sprite && sprite < DG_SPRITES) {
    const dg_member_t *m = dg_member(&director, director.sprites[sprite].value.member);
    if (m) {
      const char *text = lv_cstr(&values, lv_get(&values, NULL, "text",
                                                 lv_make(LV_MEMBER, (int32_t)m->id)));
      return strcmp(text, " ") ? text : "";
    }
  }
  return "";
}
// Commits the entry the way the keyboard's Start does; 0 when the field
// refuses it (the page keeps the box open).
EMSCRIPTEN_KEEPALIVE int d64_edit_text(unsigned sprite, const char *text) {
  return dg_p_extended(&director.profile) && booted && !values.failed &&
         dg_edit_text(&director, sprite, text);
}
#include "keyboard.inc"
// The composited stage with the page's pointer, or NULL when nothing changed.
EMSCRIPTEN_KEEPALIVE uint32_t *d64_render(int x, int y, int pointer_shown) {
  if (!booted || values.failed)
    return NULL;
  unsigned externals = host.video_revision ? host.video_revision(host.ctx) : 0;
#ifdef __EMSCRIPTEN__
  double started=profile_render?emscripten_get_now():0;
#endif
  bool changed=wc_render(&compositor, &director, x, y, pointer_shown != 0, externals);
#ifdef __EMSCRIPTEN__
  if(profile_render && changed) {
    uint64_t elapsed=(uint64_t)((emscripten_get_now()-started)*1000);
    compositor.work.render_us+=elapsed;
    if(elapsed>compositor.work.peak_render_us) {
      compositor.work.peak_render_us=elapsed;compositor.work.peak_render_frame=director.frame;
      snprintf(compositor.work.peak_render_movie,sizeof(compositor.work.peak_render_movie),
               "%s",director.movie?director.movie->code->name:"");
    }
  }
#endif
  return changed?compositor.pixels:NULL;
}
// The print document the game asked for (1-16: book BAS then REZ, chapters
// 1 to 8), while its page is up; 0 otherwise. The web page opens the
// browser's print dialog for it, Android shows a notice that printing is not
// available, and both then dismiss the page with B (printing.c).
EMSCRIPTEN_KEEPALIVE unsigned d64_print_request(void) {
  return booted ? game_print_id() : 0;
}
EMSCRIPTEN_KEEPALIVE unsigned d64_user_request_id(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->id:0;
}
EMSCRIPTEN_KEEPALIVE unsigned d64_user_request_kind(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->kind:0;
}
EMSCRIPTEN_KEEPALIVE const char *d64_user_title(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->title:"";
}
EMSCRIPTEN_KEEPALIVE const char *d64_user_name(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->name:"";
}
EMSCRIPTEN_KEEPALIVE const char *d64_user_filter(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->filter:"";
}
EMSCRIPTEN_KEEPALIVE const uint8_t *d64_user_data(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->data:NULL;
}
EMSCRIPTEN_KEEPALIVE unsigned d64_user_size(void) {
  const dg_user_request_t *r=dg_user_request();return r?r->size:0;
}
EMSCRIPTEN_KEEPALIVE int d64_user_reply(unsigned id,const char *name,const uint8_t *data,unsigned size,
                                        const uint32_t *pixels,unsigned width,unsigned height) {
  return dg_user_reply(id,name,data,size,pixels,width,height);
}
EMSCRIPTEN_KEEPALIVE int d64_user_cancel(unsigned id) {return dg_user_cancel(id);}
EMSCRIPTEN_KEEPALIVE int d64_user_complete(unsigned id,int success) {return dg_user_complete(id,success!=0);}
EMSCRIPTEN_KEEPALIVE uint32_t *d64_pixels(void) { return compositor.pixels; }
void d64_set_gpu(wc_gpu_t gpu) {
  gpu_backend = gpu;
  wc_set_gpu(&compositor, gpu);
}
bool d64_gpu_rendered(void) { return wc_gpu_rendered(&compositor); }
bool d64_dirty_rect(int rect[4]) { return wc_dirty_rect(&compositor, rect); }
const wc_gpu_cursor_t *d64_gpu_cursor(void) { return &compositor.gpu_cursor; }
// The stage the page presents: 640x480, or the authored 800x600 (ink.h).
EMSCRIPTEN_KEEPALIVE unsigned d64_stage_width(void) { return stage_width(); }
EMSCRIPTEN_KEEPALIVE unsigned d64_stage_height(void) { return stage_height(); }
EMSCRIPTEN_KEEPALIVE const char *d64_error(void) {
  return values.failed ? values.error : "";
}
EMSCRIPTEN_KEEPALIVE const char *d64_movie(void) {
  return director.movie ? director.movie->code->name : "";
}
EMSCRIPTEN_KEEPALIVE unsigned d64_ticks(void) { return director.ticks; }
EMSCRIPTEN_KEEPALIVE unsigned d64_frame(void) { return director.frame; }
EMSCRIPTEN_KEEPALIVE unsigned d64_script_errors(void) {
  return values.script_error_count;
}
EMSCRIPTEN_KEEPALIVE const char *d64_last_script_error(void) {
  return values.last_script_error;
}
EMSCRIPTEN_KEEPALIVE unsigned d64_save_generation(void) {
  return game_save_generation();
}
EMSCRIPTEN_KEEPALIVE unsigned d64_image_bytes(void) {
  return (unsigned)compositor.image_bytes;
}
EMSCRIPTEN_KEEPALIVE unsigned d64_image_loads(void) { return compositor.loads; }

// ---- The probe line protocol (platforms/web/node/probe.mjs) ----

static void json_emit(void *ctx,const char *bytes,size_t length) {
  (void)ctx;emit("%.*s",(int)length,bytes);
}
static void quoted_bytes(const void *bytes,size_t length) {
  d64_json_quote(bytes,length,json_emit,NULL);
}
static void quoted(const char *text) { quoted_bytes(text,strlen(text)); }
EMSCRIPTEN_KEEPALIVE const char *d64_render_work_json(void) {
  const wc_work_t *w=&compositor.work;
  output_length=0;output[0]=0;
  emit("{\"version\":2,\"inverse_scan_ratio\":%u,\"stage_pixels\":%u,\"image_budget\":%llu,\"frames\":%llu,\"scene_frames\":%llu,"
       "\"bitmap_calls\":%llu,\"bitmap_pixels\":%llu,\"inverse_pixels\":%llu,"
       "\"translated_pixels\":%llu,\"translated_bounds_pixels\":%llu,"
       "\"mask_ink_pixels\":%llu,\"mask_ink_fallback_pixels\":%llu,\"per_pixel_film_pixels\":%llu,"
       "\"damage_frames\":%llu,\"damage_pixels\":%llu,"
       "\"peak_frame_pixels\":%llu,\"peak_frame_inverse_pixels\":%llu,"
       "\"peak_frame_loads\":%u,\"peak_frame_evictions\":%u,"
       "\"peak_frame_pressure_evictions\":%u,\"peak_cache_pressure_run\":%u,"
       "\"peak_image_bytes\":%llu,"
       "\"render_us\":%llu,\"peak_render_us\":%llu,\"peak_render_frame\":%u,\"peak_render_movie\":",
       WC_INVERSE_SCAN_RATIO,stage_width()*stage_height(),(unsigned long long)compositor.image_budget,
       (unsigned long long)w->frames,(unsigned long long)w->scene_frames,
       (unsigned long long)w->bitmap_calls,(unsigned long long)w->bitmap_pixels,
       (unsigned long long)w->inverse_pixels,(unsigned long long)w->translated_pixels,
       (unsigned long long)w->translated_bounds_pixels,
       (unsigned long long)w->mask_ink_pixels,(unsigned long long)w->mask_ink_fallback_pixels,
       (unsigned long long)w->per_pixel_film_pixels,
       (unsigned long long)w->damage_frames,(unsigned long long)w->damage_pixels,
       (unsigned long long)w->peak_frame_pixels,
       (unsigned long long)w->peak_frame_inverse_pixels,w->peak_frame_loads,w->peak_frame_evictions,
       w->peak_frame_pressure_evictions,w->peak_cache_pressure_run,
       (unsigned long long)w->peak_image_bytes,(unsigned long long)w->render_us,
       (unsigned long long)w->peak_render_us,w->peak_render_frame);
  quoted(w->peak_render_movie);
  emit(",\"worst_inverse\":{\"pixels\":%llu,\"sampled_pixels\":%llu,"
       "\"channel\":%u,\"member\":%u,\"frame\":%u,\"movie\":",
       (unsigned long long)w->worst_inverse_pixels,(unsigned long long)w->worst_inverse_samples,
       w->worst_channel,w->worst_member,w->worst_frame);
  quoted(w->worst_movie);
  const wc_inverse_work_t *bad=&w->wasteful_inverse;
  emit("},\"wasteful_inverse\":{\"pixels\":%llu,\"sampled_pixels\":%llu,"
       "\"channel\":%u,\"member\":%u,\"frame\":%u,\"movie\":",
       (unsigned long long)bad->pixels,(unsigned long long)bad->sampled_pixels,
       bad->channel,bad->member,bad->frame);
  quoted(bad->movie);emit("}}");
  return output;
}
// Property keys in the probe's state line, folded to lower case (Lingo
// property names are case-insensitive).
static void quoted_key(const char *text) {
  char folded[256];
  unsigned at = 0;
  for (; text[at] && at + 1 < sizeof(folded); at++)
    folded[at] =
        text[at] >= 'A' && text[at] <= 'Z' ? (char)(text[at] + 32) : text[at];
  folded[at] = 0;
  quoted(folded);
}
static void raw_state(void) {
  static char text[16384];
  dg_cursor_t cursor = dg_cursor_current(&director);
  dg_cursor_bitmap_t bitmap = {0};
  if (cursor.image) {
    const dg_member_t *m = dg_member(&director, cursor.image);
    const dg_member_t *mask = dg_member(&director, cursor.mask);
    if (director.suspended_stage) {
      if (!m) m = dg_member(director.suspended_stage, cursor.image);
      if (!mask) mask = dg_member(director.suspended_stage, cursor.mask);
    }
    (void)wc_cursor_bitmap(&compositor, &values, m, mask, &bitmap);
  } else {
    (void)dg_cursor_builtin(&bitmap, cursor.resource);
  }
  unsigned hot_x = bitmap.hot_x, hot_y = bitmap.hot_y;
  uint32_t cursor_hash = dg_cursor_bitmap_hash(&bitmap);
  if (!cursor.image && cursor.resource >= 0 && cursor.resource < 32 &&
      (director.profile.source_cursor_mask &
       (UINT32_C(1) << (unsigned)cursor.resource))) {
    const wc_resource_cursor_t *source =
        wc_source_cursor(&compositor, &values, (unsigned)cursor.resource);
    if (source) {
      hot_x = source->hot_x;
      hot_y = source->hot_y;
      cursor_hash = wc_resource_cursor_hash(source);
    }
  }
  emit("{\"movie\":");
  quoted(director.movie ? director.movie->code->name : "");
  emit(",\"cursor\":{\"resource\":%ld,\"image\":%lu,\"mask\":%lu,"
       "\"hotspot\":[%u,%u],\"hash\":%lu}",
       (long)cursor.resource, (unsigned long)cursor.image,
       (unsigned long)cursor.mask, hot_x, hot_y, (unsigned long)cursor_hash);
  emit(",\"print_id\":%u,\"print_paused\":%s,\"notice\":",
       game_print_id(), game_print_paused() ? "true" : "false");
  quoted(director.notice);
  emit(",\"frame\":%u,\"tick\":%u,\"depth\":%u,\"quit\":%s,\"text_pending\":%s,"
       "\"sounds\":%u,\"error\":",
       director.frame, director.ticks, values.depth,
       director.quit ? "true" : "false",
       director.text_pending ? "true" : "false", sound_count);
  quoted(values.failed ? values.error : "");
  emit(",\"frame_script\":%u,\"event_sprite\":%u,"
       "\"script_errors\":%u,\"last_script_error\":",
       director.score[0].script, director.current_event_sprite,
       values.script_error_count);
  quoted(values.last_script_error);
  emit(",\"handler\":");
  quoted(values.depth ? values.frames[values.depth - 1].handler->name : "");
  emit(",\"line\":%u,\"stack\":[",
       values.depth ? values.frames[values.depth - 1].line : 0);
  for (unsigned i = 0; i < values.depth; i++) {
    if (i) emit(",");
    emit("{\"handler\":");
    quoted(values.frames[i].handler->name);
    emit(",\"line\":%u,\"self\":", values.frames[i].line);
    char self_text[64];
    quoted(lv_format(&values, values.frames[i].self, self_text, sizeof(self_text))
               ? self_text
               : "?");
    emit(",\"locals\":[");
    for (unsigned j = 0; j < values.frames[i].handler->locals; j++) {
      if (j) emit(",");
      lv_t local = values.frames[i].locals[j];
      if (lv_type(local) == LV_NUMBER)
        emit("%.10g", lv_numeric(local));
      else
        emit("null");
    }
    emit("]}");
  }
  unsigned handles = 0;
  for (unsigned i = 0; i < LV_OBJECTS; i++)
    handles += values.objects[i].type != 0;
  emit("],\"heap_bytes\":%u,\"heap_high_water\":%u,\"object_handles\":%u",
       values.heap_used, values.heap_high_water, handles);
  emit(",\"channel_volumes\":[");
  for (unsigned i = 0; i < DG_SOUND_CHANNELS; i++)
    emit("%s%u", i ? "," : "", director.channel_volume[i]);
  emit("],\"channel_sounds\":[");
  for (unsigned i = 0; i < DG_SOUND_CHANNELS; i++)
    emit("%s%u", i ? "," : "", director.sounds[i]);
  emit("],\"channel_busy\":[");
  for (unsigned i = 0; i < DG_SOUND_CHANNELS; i++)
    emit("%s%s", i ? "," : "", sound_busy(NULL, i) ? "true" : "false");
  emit("],\"tempo\":%u", director.clock_tempo);
  if (dg_p_d10(&director.profile)) {
    emit(",\"window\":");
    quoted(director.window_movie ? director.window_movie->code->name
                                 : director.window_movie_name);
    emit(",\"window_visible\":%s,\"window_frame\":%u,\"window_tick\":%u,"
         "\"window_fields\":[",
         director.window_visible ? "true" : "false",
         director.window_runtime ? director.window_runtime->frame : 0,
         director.window_runtime ? director.window_runtime->ticks : 0);
    int window_mouse_line = -1;
    unsigned window_mouse_hit = 0;
    dg_runtime_t *window = dg_window_begin(&director);
    if (window) {
      for (unsigned i = 0; i < window->field_count; i++) {
        if (i) emit(",");
        emit("{\"member\":%u,\"text\":", window->field_members[i]);
        quoted(lv_cstr(&values,
                       lv_get(&values, NULL, "text",
                              lv_make(LV_MEMBER,
                                      (int32_t)window->field_members[i]))));
        emit("}");
      }
      emit("],\"window_editable\":[");
      bool first = true;
      for (unsigned i = 1; i < DG_SPRITES; i++) {
        if (!window->sprites[i].value.type || !window->sprites[i].visible ||
            !dg_text_editable(window, i))
          continue;
        int l, t, r, b;
        dg_bounds(window, i, &l, &t, &r, &b);
        if (!first) emit(",");
        first = false;
        emit("{\"id\":%u,\"bounds\":[%d,%d,%d,%d]}", DG_WINDOW_SPRITE | i,
             l + director.window_rect[0], t + director.window_rect[1],
             r + director.window_rect[0], b + director.window_rect[1]);
      }
      window_mouse_line =
          lv_integer(&values, lv_get(&values, NULL, "mouseline", (lv_t){0}));
      window_mouse_hit =
          dg_mouse_hit(window, window->mouse_x, window->mouse_y);
      dg_window_end(&director);
    } else {
      emit("],\"window_editable\":[");
    }
    unsigned window_sprites = 0;
    if (director.window_runtime)
      for (unsigned i = 1; i < DG_SPRITES; i++)
        window_sprites += director.window_runtime->sprites[i].value.type &&
                          director.window_runtime->sprites[i].visible;
    emit("],\"window_sprites\":%u,\"window_mouse_line\":%d,"
         "\"window_mouse_hit\":%u,\"flash\":[",
         window_sprites, window_mouse_line, window_mouse_hit);
    bool flash_comma = false;
    for (unsigned i = 0; i < director.flash_object_count; i++) {
      lv_t bag = values.roots[DG_FLASH_ROOT + i];
      if (lv_type(bag) != LV_PROPLIST) continue;
      unsigned channel = director.flash_objects[i].sprite;
      const dg_member_t *m =
          dg_member(&director, director.sprites[channel].value.member);
      const dg_flash_field_t *field =
          dg_flash_field_find(m, director.flash_objects[i].name);
      if (flash_comma) emit(",");
      flash_comma = true;
      emit("{\"sprite\":%u,\"name\":", channel);
      quoted(director.flash_objects[i].name);
      lv_t visible = lv_get(&values, NULL, "_visible", bag);
      lv_t ftext = lv_get(&values, NULL, "text", bag);
      lv_t height = lv_get(&values, NULL, "textheight", bag);
      emit(",\"field\":%s,\"visible\":%s,\"text\":", field ? "true" : "false",
           lv_truth(&values, visible) ? "true" : "false");
      quoted(lv_type(ftext) == LV_STRING ? lv_cstr(&values, ftext) : "");
      emit(",\"textheight\":%d}",
           lv_type(height) == LV_NUMBER ? (int)lv_numeric(height) : 0);
    }
    emit("]");
  }
  emit(",\"globals\":{");
  bool comma = false;
  for (unsigned i = 0; i < values.global_count; i++)
    if (lv_type(values.globals[i])) {
      if (!lv_format(&values, values.globals[i], text, sizeof(text)))
        break;
      if (comma) emit(",");
      comma = true;
      quoted(global_names[i]);
      emit(":");
      quoted(text);
    }
  emit("},\"objects\":{");
  comma = false;
  for (unsigned i = 0; i < values.global_count; i++)
    if (lv_type(values.globals[i]) == LV_INSTANCE) {
      lv_t instance = values.globals[i];
      unsigned count = values.objects[lv_id(instance)].count;
      if (comma) emit(",");
      comma = true;
      quoted(global_names[i]);
      emit(":{");
      for (unsigned j = 1; j < count; j += 2) {
        lv_t key = lv_at(&values, instance, j);
        lv_t value = lv_at(&values, instance, j + 1);
        if (!lv_format(&values, value, text, sizeof(text))) break;
        if (j > 1) emit(",");
        quoted_key(lv_cstr(&values, key));
        emit(":");
        quoted(text);
      }
      emit("}");
    }
  emit("},\"sprites\":[");
  comma = false;
  for (unsigned i = 1; i < DG_SPRITES; i++) {
    dg_sprite_t *s = &director.sprites[i];
    if (!s->value.type || !s->visible)
      continue;
    int l, t, r, b;
    dg_bounds(&director, i, &l, &t, &r, &b);
    if (director.native_dialog) {
      l += 112; t += 100; r += 112; b += 100;
    }
    if (comma) emit(",");
    comma = true;
    emit("{\"id\":%u,\"member\":%u,\"script\":%u,\"bounds\":[%d,%d,%d,%d],"
         "\"blend\":%u,\"loc\":[%d,%d],\"moveable\":%u,\"visible\":true,"
         "\"behaviors\":[",
         i, s->value.member, s->value.script, l, t, r, b,
         dg_sprite_opacity(&director, s), s->value.x, s->value.y, s->moveable);
    for (unsigned j = 0; j < s->value.behavior_count; j++)
      emit("%s%u", j ? "," : "", s->value.behaviors[j].script);
    emit("]");
    const dg_member_t *m = dg_member(&director, s->value.member);
    if (m && dg_is_video(m))
      emit(",\"video_time\":%.3f,\"video_rate\":%.3f",
           s->video_time, s->video_rate);
    if (m && m->source_xtra == 1)
      emit(",\"flash_frame\":%d",
           lv_integer(&values, lv_get(&values, NULL, "frame",
                                      lv_make(LV_SPRITE, (int32_t)i))));
    if (m && (m->type == 3 || m->type == 7)) {
      emit(",\"editable\":%s,\"text\":",
           dg_text_editable(&director, i) ? "true" : "false");
      quoted(lv_cstr(&values,
                     lv_get(&values, NULL, "text",
                            lv_make(LV_MEMBER, (int32_t)m->id))));
    }
    emit("}");
  }
  emit("],\"pointer\":{\"x\":%d,\"y\":%d},\"saves\":{",
       pointer.x / INPUT_ONE, pointer.y / INPUT_ONE);
  // The saved files by name, with their text.
  static char contents[16384];
  for (unsigned i = 0; game_save_name(i); i++) {
    unsigned length = 0;
    if (!game_read_file(game_save_name(i), contents, sizeof(contents), &length))
      length = 0;
    contents[length] = 0;
    if (i) emit(",");
    quoted(game_save_name(i));
    emit(":");
    quoted_bytes(contents, length);
  }
  emit("},\"save_generation\":%u}\n", game_save_generation());
}
#include "probe_state.inc"
// Runs one protocol command and returns everything it printed: ENTER lines
// for movies it entered, then the resulting state (or point) as one JSON line.
// An empty command boots with the given seed and reports the first state.
EMSCRIPTEN_KEEPALIVE const char *d64_rpc(const char *command) {
  output_length = 0;
  output[0] = 0;
  unsigned ticks, sprite, buttons;
  int x, y, down, consumed = 0;
  char entered[64];
  (void)entered;
#ifdef DIRECTOR64_DEV_LENIENT
  unsigned member_id;
#endif
  if (!strcmp(command, "reboot")) {
    d64_boot(seed);
  } else if (!strncmp(command, "inspect ", 8)) {
    // Read-only observation for gameplay assertions; no script invocation or
    // movie/sprite mutation is exposed by a production probe.
    char words[8][48];
    int n = sscanf(command + 8, "%47s %47s %47s %47s %47s %47s %47s %47s", words[0], words[1],
                   words[2], words[3], words[4], words[5], words[6], words[7]);
    lv_t v = {0};
    for (unsigned i = 0; i < values.global_count; i++)
      if (n > 0 && !strcmp(global_names[i], words[0])) v = values.globals[i];
    for (int i = 1; i < n && !values.failed; i++)
      v = lv_get(&values, NULL, words[i], v);
    static char text[16384];
    if (!lv_format(&values, v, text, sizeof(text))) strcpy(text, "<format failed>");
    emit("{\"inspect\":");
    quoted(text);
    emit("}\n");
    return output;
  } else if (!strcmp(command, "sprites")) {
    // Read-only observation for image comparisons: every occupied channel in
    // drawing order with its member, ink and stage bounds.
    const uint16_t *order;
    unsigned count = dg_draw_order(&director, &order);
    emit("{\"sprites\":[");
    for (unsigned k = 0; k < count; k++) {
      unsigned i = order[k];
      const dg_sprite_t *sp = &director.sprites[i];
      const dg_member_t *m = dg_member(&director, sp->value.member);
      int l, t, r, b;
      dg_bounds(&director, i, &l, &t, &r, &b);
      emit("%s{\"channel\":%u,\"member\":%u,\"cast\":%u,\"number\":%u,\"name\":", k ? "," : "",
           i, sp->value.member, m ? m->cast : 0, m ? m->number : 0);
      quoted(m && m->name ? m->name : "");
      emit(",\"member_type\":%u,\"ink\":%u,\"blend\":%u,\"visible\":%s,\"rect\":[%d,%d,%d,%d],"
           "\"film_frame\":%u}",
           m ? m->type : 0, sp->value.ink, sp->value.blend, sp->visible ? "true" : "false",
           l, t, r, b, sp->film_frame);
    }
    emit("]}\n");
    return output;
#ifdef DIRECTOR64_DEV_LENIENT
  } else if (sscanf(command, "member %u", &member_id) == 1) {
    // Development: what a sprite's member id names.
    const dg_member_t *m = dg_member(&director, member_id);
    emit("{\"member\":%u,\"found\":%s", member_id, m ? "true" : "false");
    if (m)
      emit(",\"name\":\"%s\",\"type\":%u,\"number\":%u,\"cast\":%u,\"width\":%u,\"height\":%u,\"asset\":\"%s\"",
           m->name ? m->name : "", m->type, m->number, m->cast, m->width, m->height, m->asset ? m->asset : "");
    emit("}\n");
    return output;
  } else if (sscanf(command, "movie %63s", entered) == 1) {
    // Development: enter a movie directly, as `go to movie` would, at an
    // optional label ("movie VIDEOMAT.DXR 06_02").
    snprintf(director.next_movie, sizeof(director.next_movie), "%s", entered);
    director.next_movie_frame = 1;
    if (dg_p_modern(&director.profile)) {
      director.next_movie_label[0] = 0;
      char label[32];
      if (sscanf(command, "movie %*s %31s", label) == 1)
        snprintf(director.next_movie_label, sizeof(director.next_movie_label), "%s", label);
    }
  } else if (sscanf(command, "hide %u", &member_id) == 1 && member_id < DG_SPRITES) {
    director.sprites[member_id].visible = false;
    director.visual_revision++;
    emit("{}\n");
    return output;
  } else if (sscanf(command, "spritetext %u", &member_id) == 1 && member_id < DG_SPRITES) {
    lv_t text = lv_get(&values, NULL, "text",
                       lv_make(LV_MEMBER, (int32_t)director.sprites[member_id].value.member));
    emit("{\"text\":");
    quoted(lv_cstr(&values, text));
    emit("}\n");
    return output;
  } else if (dg_p_d85(&director.profile) && !strcmp(command, "children")) {
    emit("{\"children\":[");
    for (unsigned i = 0; i < director.film_child_count; i++) {
      const dg_film_child_t *c = &director.film_children[i];
      emit("%s[%u,%u,%u,%d,%d,%u,%u]", i ? "," : "", c->parent, c->channel,
           c->value.member, c->value.x, c->value.y, c->value.ink, c->value.blend);
    }
    emit("]}\n");
    return output;
  } else if (!strcmp(command, "clock")) {
    emit("{\"clock\":%llu,\"deadline\":%llu,\"stalled\":%u,\"tempo\":%u,\"puppet_tempo\":%u,"
         "\"phase\":%u,\"event_cursor\":%u,\"score_delay\":%u,\"next_frame\":%u}\n",
         (unsigned long long)director.clock, (unsigned long long)director.frame_deadline,
         director.frame_stalled, director.tempo, director.puppet_tempo, director.phase,
         director.event_cursor,
         dg_p_modern(&director.profile) ? director.score_delay : 0u,
         director.next_frame);
    return output;
  } else if (sscanf(command, "sprite %u", &member_id) == 1 && member_id < DG_SPRITES) {
    const dg_sprite_t *sp = &director.sprites[member_id];
    const dg_member_t *m = dg_member(&director, sp->value.member);
    emit("{\"sprite\":%u,\"member\":%u,\"ink\":%u,\"blend\":%u,\"type\":%u,\"visible\":%u,\"puppet\":%u,"
         "\"fore\":%u,\"back\":%u,\"fore_rgb\":%u,\"back_rgb\":%u,\"rect\":[%d,%d,%d,%d],\"film_frame\":%u,"
         "\"member_type\":%u,\"shape\":%u,\"pattern\":%u,\"filled\":%u,\"line\":%u}\n",
         member_id, sp->value.member, sp->value.ink, sp->value.blend, sp->value.type, sp->visible, sp->puppet,
         sp->value.fore, sp->value.back,
         dg_p_modern(&director.profile) ? sp->value.fore_rgb : 0u,
         dg_p_modern(&director.profile) ? sp->value.back_rgb : 0u,
         sp->value.x, sp->value.y,
         sp->value.width, sp->value.height, sp->film_frame, m ? m->type : 0, m ? m->shape : 0, m ? m->pattern : 0,
         m ? m->filled : 0, m ? m->line_width : 0);
    return output;
#endif
  } else if (sscanf(command, "pad %u %d %d %u%n", &ticks, &x, &y, &buttons, &consumed) == 4 &&
             !command[consumed] &&
             ticks <= 100000 && x >= -128 && x <= 127 && y >= -128 && y <= 127 &&
             buttons <= UINT16_MAX) {
    input_sample_t sample = {.connected = true, .stick_x = x, .stick_y = y,
                             .buttons = buttons};
    for (unsigned i = 0; i < ticks && !values.failed && !director.quit; i++) {
      input_update(&pointer, &sample);
      const input_state_t *in = &pointer;
      bool ok = step(in->x / INPUT_ONE, in->y / INPUT_ONE, !!(in->held & INPUT_A));
      if (probe_render) {
        if (probe_trace) sync_host_media();
        d64_render(0, 0, 0);
        probe_sample();
      }
      if (!ok || values.failed) break;
    }
    if (!values.failed && !director.quit)
      sync_host_media();
  } else if (sscanf(command, "point %u", &sprite) == 1 && sprite > 0 &&
             sprite < DG_SPRITES) {
    point(sprite);
    return output;
  } else if (sscanf(command, "step %u %d %d %d", &ticks, &x, &y, &down) == 4 &&
             ticks <= 100000) {
    for (unsigned i = 0; i < ticks && !values.failed && !director.quit; i++) {
      bool ok = step(x, y, (unsigned)down);
      if (probe_render) {
        if (probe_trace) sync_host_media();
        d64_render(0, 0, 0);
        probe_sample();
      }
      if (!ok || values.failed) break;
    }
    if (!values.failed && !director.quit)
      sync_host_media();
  } else if (dg_p_cap_keyboard(&director.profile) && sscanf(command, "key %u %d %d", &ticks, &x, &down) == 3) {
    dg_key(&director, ticks, (unsigned)x, down != 0);
  } else if (dg_p_extended(&director.profile) && sscanf(command, "text %u %63[^\n]", &sprite, entered) == 2) {
    if (!dg_edit_text(&director, sprite, entered))
      lv_fail(&values, "invalid text entry");
  } else if (strcmp(command, "state")) {
    return NULL;
  }
  state();
  return output;
}
EMSCRIPTEN_KEEPALIVE const char *d64_boot_rpc(unsigned random_seed) {
  output_length = 0;
  output[0] = 0;
  d64_boot(random_seed);
  state();
  return output;
}
