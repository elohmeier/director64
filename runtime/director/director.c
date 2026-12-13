#include "palette.h"
#include <time.h>
#include "director.h"
#include "director_internal.h"
#include "buttons.h"
#include "user_files.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "flash_runtime.h"
#include "film_render.h"

static inline void apply(const dg_runtime_t *d, dg_sprite_t *s,
                         const dg_spec_t *v, unsigned mask) {
  dg_apply_spec(d, s, v, mask);
}
static inline lv_t reference(lv_runtime_t *r, const char *kind, lv_t value, lv_t lib) {
  return dg_reference(r, kind, value, lib);
}
static inline void sprite_rect(dg_runtime_t *d, const dg_sprite_t *s, int *l,
                               int *t, int *r, int *b) {
  dg_sprite_rect(d, s, l, t, r, b);
}
static inline bool sprite_event(dg_runtime_t *d, const char *event,
                                unsigned channel, unsigned mask) {
  return dg_sprite_event(d, event, channel, mask);
}
static inline unsigned frame_number(dg_runtime_t *d, lv_t value) {
  return dg_frame_number(d, value);
}
static inline void event_channel_changed(dg_runtime_t *d, unsigned i) {
  dg_event_channel_changed(d, i);
}
static inline const lv_handler_t *resolve_script(lv_runtime_t *r, lv_t script,
                                                 const char *name,
                                                 const lv_movie_t **owner) {
  return dg_resolve_script(r, script, name, owner);
}
static inline bool palette_command(dg_runtime_t *d, uint32_t id, bool score_cmd) {
  return dg_palette_command(d, id, score_cmd);
}
static inline void set_position(dg_runtime_t *d, dg_sprite_t *s, int x, int y) {
  dg_set_position(d, s, x, y);
}
static inline lv_t get(lv_runtime_t *r, const char *name, lv_t owner) {
  return dg_get(r, name, owner);
}
static inline void set(lv_runtime_t *r, const char *name, lv_t owner, lv_t value) {
  dg_set(r, name, owner, value);
}

_Static_assert(DG_FIELD_COLOR_ROOT + DG_FIELDS <= LV_ROOTS,
               "field text and style must fit in the GC roots");

unsigned dg_native_xtra_count(const dg_profile_t *p) {
  if (dg_p_d85(p)) return 6;
  if (dg_p_d10(p)) return 3;
  return 2;
}
unsigned dg_native_xtra_index(const dg_profile_t *p, unsigned number) {
  if (dg_p_d10(p) && !dg_p_d85(p) && number == 3) return 6;
  return number <= dg_native_xtra_count(p) ? number : 0;
}
const char *dg_native_xtra_name(unsigned id) {
  static const char *const names[]={"", "FileIO", "Glu32", "XMLParser", "vList", "Amplitude", "PrintOMatic"};
  return id < sizeof(names)/sizeof(*names) ? names[id] : "";
}
void dg_cancel_fade(dg_runtime_t *d, unsigned channel) {
  if (d->fade_duration[channel] && d->fade_restore[channel])
    d->channel_volume[channel] = d->fade_volume[channel];
  d->fade_duration[channel] = 0;
}
static inline void cancel_fade(dg_runtime_t *d, unsigned channel) {
  dg_cancel_fade(d, channel);
}
void dg_start_fade(dg_runtime_t *d, unsigned channel, unsigned from,
                   unsigned to, uint32_t ticks, bool restore) {
  d->fade_start[channel] = d->ticks;
  d->fade_duration[channel] = ticks;
  d->fade_volume[channel] = (uint16_t)from;
  d->fade_target[channel] = (uint16_t)to;
  d->fade_restore[channel] = restore;
  d->channel_volume[channel] = (uint16_t)(ticks ? from : to);
}
unsigned dg_film_pose(const dg_member_t *m, const dg_sprite_t *s) {
  if (!m || m->type != 2 || !m->film_count)
    return 0;
  return m->film_loop                    ? s->film_frame % m->film_count
         : s->film_frame < m->film_count ? s->film_frame
                                         : m->film_count - 1u;
}
unsigned dg_film_storage_pose(const dg_member_t *m, const dg_sprite_t *s) {
  if (!m || !m->film_count) return 0;
  unsigned pose=dg_film_pose(m,s);
  unsigned variants=m->flash_variant_count;
  if (variants > 1) {
    unsigned initial=s->flash_variant ? s->flash_variant - 1u : 0;
    unsigned phase=(initial + s->flash_clock + variants - pose % variants) % variants;
    return pose * variants + phase;
  }
  return pose;
}
const char *dg_film_asset(const dg_member_t *m, const dg_sprite_t *s) {
  if (!m || !m->film_count || !m->film_assets) return NULL;
  return m->film_assets[dg_film_storage_pose(m,s)];
}
void dg_film_stop_action(const dg_member_t *m, dg_sprite_t *s) {
  if (!m) return;
  for (unsigned i = 0; i < m->flash_stop_count; i++)
    if (m->flash_stops[i] == dg_film_pose(m, s) + 1)
      s->film_paused = true;
}
static inline void film_stop_action(const dg_member_t *m, dg_sprite_t *s) {
  dg_film_stop_action(m, s);
}
void dg_set_member(dg_sprite_t *s, uint32_t id) {
  if (s->value.member != id) {
    s->film_frame = 0;
    s->film_paused = false;
    s->flash_variant = s->flash_clock = 0;
    s->flash_phase = 0;
    s->flash_settings = 0;
  }
  s->value.member = id;
}
static inline void set_member(dg_sprite_t *s, uint32_t id) {
  dg_set_member(s, id);
}

static inline bool eq(const char *a, const char *b) { return dg_eq(a, b); }
const dg_flash_field_t *dg_flash_field_find(const dg_member_t *m,
                                            const char *name) {
  if (!m || !name || !*name)
    return NULL;
  for (unsigned i = 0; i < m->flash_field_count; i++)
    if (eq(m->flash_fields[i].name, name))
      return &m->flash_fields[i];
  return NULL;
}
// A measured advance where the table covers the codepoint; half an em per
// character is the recorded metrics fallback everywhere else.
unsigned dg_style_advance(const dg_text_style_t *style, unsigned cp) {
  if (style && style->advances && cp >= 32 && cp - 32 < style->advance_count &&
      style->advances[cp - 32])
    return style->advances[cp - 32];
  return style ? ((unsigned)style->size + 1) / 2 : 6;
}
unsigned dg_flash_field_wrap(const dg_flash_field_t *f, unsigned size,
                             const char *text, int width, char *out,
                             unsigned capacity) {
  const dg_text_style_t *style = f->style;
  unsigned base = style && style->size ? style->size : 12;
  if (!size)
    size = base;
  // The SWF renderer keeps a two-pixel gutter inside the field bounds.
  int inner = width - f->margin_left - f->margin_right - 4;
  if (inner < 1)
    inner = 1;
  unsigned lines = 1, used = 0, line_start = 0, break_out = 0;
  int pen = f->indent, pen_break = 0;
  while (*text && used + 8 < capacity) {
    const char *at = text;
    unsigned cp = dg_utf8_next(&text);
    if (cp == '\r' || cp == '\n') {
      if (cp == '\r' && *text == '\n')
        text++;
      out[used++] = '\n';
      lines++;
      pen = 0;
      break_out = 0;
      line_start = used;
      continue;
    }
    int advance = (int)(dg_style_advance(style, cp) * size / base);
    if (f->word_wrap && cp != ' ' && pen + advance > inner &&
        break_out > line_start) {
      // The last space becomes the break; the carried word keeps its width.
      out[break_out] = '\n';
      lines++;
      pen -= pen_break;
      line_start = break_out + 1;
      break_out = 0;
      pen_break = 0;
    }
    if (cp == ' ') {
      break_out = used;
      pen_break = pen + advance;
    }
    while (at < text && used + 1 < capacity)
      out[used++] = *at++;
    pen += advance;
  }
  out[used] = 0;
  unsigned line_height = size + (unsigned)(f->leading < 0 ? 0 : f->leading);
  return lines * line_height;
}
void dg_error(dg_runtime_t *d, const char *operation, const char *name) {
  char text[100];
  snprintf(text, sizeof(text), "%.40s: %.56s", operation, name);
  lv_fail(d->values, text);
}
static inline void error(dg_runtime_t *d, const char *operation, const char *name) {
  dg_error(d, operation, name);
}
// Failures the original raises as a script alert before playing on.
void dg_script_error(dg_runtime_t *d, const char *operation,
                     const char *name) {
  char text[100];
  snprintf(text, sizeof(text), "%.40s: %.56s", operation, name);
  lv_script_fail(d->values, text);
}
static bool recover_script_error(dg_runtime_t *d) {
  lv_runtime_t *r = d->values;
  // Answer the question lv_recover_script would, before spending anything on
  // a report: the service loop asks on the way past whenever a failure is
  // pending, and most of those are not recoverable script errors.
  if (!r->failed || !r->script_error)
    return false;
  char text[192];
  snprintf(text, sizeof(text), "SCRIPT_ERROR %s", r->error);
  // Recovery discards every call context, so the chain that reached the
  // failing handler has to be read off before it goes. The innermost frame
  // is the one the message already names; what costs an afternoon is the
  // caller that passed it the wrong thing.
  char chain[192];
  unsigned at = (unsigned)snprintf(chain, sizeof(chain), "CALL_CHAIN");
  for (unsigned i = r->depth; i-- > 0 && at + 48 < sizeof(chain);)
    at += (unsigned)snprintf(chain + at, sizeof(chain) - at, " %.20s:%.20s:%u",
                             r->frames[i].movie ? r->frames[i].movie->name : "?",
                             r->frames[i].handler ? r->frames[i].handler->name : "?",
                             r->frames[i].line);
  if (!lv_recover_script(r))
    return false;
  if (d->platform.trace) {
    d->platform.trace(d->context, text);
    d->platform.trace(d->context, chain);
  }
  return true;
}
void dg_set_position(dg_runtime_t *d, dg_sprite_t *s, int x, int y) {
  if (dg_p_cap_constraints(&d->profile) && s->constraint > 0 &&
      (unsigned)s->constraint < dg_p_sprite_limit(&d->profile)) {
    int l, t, r, b;
    dg_bounds(d, (unsigned)s->constraint, &l, &t, &r, &b);
    // Channel::setPosition constrains the registration point, inclusively.
    x = x < l ? l : x > r ? r : x;
    y = y < t ? t : y > b ? b : y;
  }
  s->value.x = x;
  s->value.y = y;
}
void dg_key(dg_runtime_t *d, unsigned code, unsigned character, bool down) {
  if (code >= 128 || character > 255) {
    error(d, "keyboard input", "out of range");
    return;
  }
  uint32_t bit = UINT32_C(1) << (code & 31);
  bool held = (d->keys_down[code >> 5] & bit) != 0;
  if (held == down) return;
  bool routed = false;
  if (dg_p_d10(&d->profile)) {
    routed = window_key(d, code, character, down);
    if (!routed) routed = linked_key(d, code, character, down);
    if (!routed) dg_flash_key(d,code,down?character:d->key_chars[code],down);
  }
  if (!routed) {
    if (d->key_count == 32) {
      error(d, "keyboard input", "event queue full");
      return;
    }
    unsigned index = (d->key_first + d->key_count++) % 32;
    d->key_events[index].code = code;
    d->key_events[index].character = down ? character : d->key_chars[code];
    d->key_events[index].down = down;
  }
  if (dg_p_d10(&d->profile) && down)
    d->last_input_tick = d->ticks;
  if (down) {
    d->keys_down[code >> 5] |= bit;
    d->key_chars[code] = (uint8_t)character;
  } else {
    d->keys_down[code >> 5] &= ~bit;
    d->key_chars[code] = 0;
  }
}
const dg_movie_t *dg_loaded(dg_runtime_t *d, unsigned file) {
  for (unsigned i = 0; i < d->loaded_count; i++)
    if (d->loaded[i]->id == file)
      return d->loaded[i];
  if (dg_p_d10(&d->profile)) {
    const dg_runtime_t *host = d;
    while (host->linked_parent || host->window_parent)
      host = host->linked_parent ? host->linked_parent : host->window_parent;
    if (host->window_runtime) {
      const dg_movie_t *found = linked_loaded(host->window_runtime, file, NULL);
      if (found) return found;
    }
    return linked_loaded(host, file, NULL);
  }
  return NULL;
}
const dg_member_t *dg_member(dg_runtime_t *d, uint32_t id) {
  if (!id)
    return NULL;
  if (d->dynamic_count && dg_p_extended(&d->profile)) {
    for (unsigned i = 0; i < d->dynamic_count; i++)
      if (d->dynamic_members[i].member.id == id) return &d->dynamic_members[i].member;
  }
  if (d->member_cache_movie != d->movie ||
      d->member_cache_window != d->window_runtime ||
      d->member_cache_loaded != d->loaded_count ||
      d->member_cache_linked != d->linked_next_instance) {
    memset(d->member_cache_id, 0, sizeof(d->member_cache_id));
    d->member_cache_movie = d->movie;
    d->member_cache_window = d->window_runtime;
    d->member_cache_loaded = d->loaded_count;
    d->member_cache_linked = d->linked_next_instance;
  }
  unsigned slot = ((id ^ (id >> 16)) * 2654435761u) >> 26;
  if (d->member_cache_id[slot] == id)
    return d->member_cache_ptr[slot];
  const dg_movie_t *movie = dg_loaded(d, DG_ID_FILE(id));
  const dg_member_t *found = NULL;
  if (movie) {
    unsigned first = 0, end = movie->member_count;
    while (first < end) {
      unsigned middle = first + (end - first) / 2;
      uint32_t key = movie->members[middle].id;
      if (key == id) {
        found = &movie->members[middle];
        break;
      }
      if (key < id)
        first = middle + 1;
      else
        end = middle;
    }
  }
  if (found) {
    d->member_cache_id[slot] = id;
    d->member_cache_ptr[slot] = found;
  }
  return found;
}
bool dg_member_looping(dg_runtime_t *d, const dg_member_t *m) {
  for (unsigned i = 0; i < d->loop_count; i++)
    if (d->loop_members[i] == m->id)
      return d->loop_values[i];
  if ((dg_p_d5(&d->profile) || dg_p_d10(&d->profile)) && dg_is_video(m))
    return (m->video_flags & 16) != 0;
  return m->type == 2 ? m->film_loop : m->looping;
}
static inline bool member_looping(dg_runtime_t *d, const dg_member_t *m) {
  return dg_member_looping(d, m);
}
dg_runtime_t *dg_sound_host(dg_runtime_t *d) {
  while (d->linked_parent || d->window_parent)
    d = d->linked_parent ? d->linked_parent : d->window_parent;
  return d;
}
static inline dg_runtime_t *sound_host(dg_runtime_t *d) { return dg_sound_host(d); }
void dg_play_member(dg_runtime_t *d, unsigned channel,
                    const dg_member_t *m) {
  d->sound_paused[channel] = false;
  // Director 10 (not D8.5) streams linked external sound cast members through
  // the packaged streams namespace (e.g. lernerfolg-deutsch-1-2 game music).
  if (dg_p_d10(&d->profile) && !dg_p_d85(&d->profile) && m && m->type == 6 &&
      !m->source_xtra && (!m->asset || !*m->asset)) {
    const char *path = dg_sound_member_file(d, m);
    if (path && *path) {
      dg_play_stream_path(d, channel, path);
      return;
    }
  }
  if (!d->platform.sound)
    return;
  if (dg_p_d10(&d->profile))
    sound_host(d)->linked_sound_owner[channel] = m ? d : NULL;
  if (dg_p_modern(&d->profile) && m) {
    // Callbacks consume this snapshot synchronously, like the immutable member
    // metadata previously passed here. Persistent overrides retain IDs only.
    dg_member_t effective = *m;
    effective.looping = member_looping(d, m);
    if (effective.looping && effective.loop_end <= effective.loop_start) {
      effective.loop_start = 0;
      effective.loop_end = effective.samples;
    }
    d->platform.sound(d->context, channel, &effective);
    return;
  }
  d->platform.sound(d->context, channel, m);
}
static inline void play_member(dg_runtime_t *d, unsigned channel,
                               const dg_member_t *m) {
  dg_play_member(d, channel, m);
}
static void d10_score_sounds(dg_runtime_t *d) {
  for (unsigned ch = 0; ch < 2; ch++) {
    dg_runtime_t *owner = sound_host(d)->linked_sound_owner[ch];
    if (d->sound_puppet[ch] || (owner && owner != d && owner->sound_puppet[ch])) continue;
    uint32_t id = d->score[ch ? 3 : 4].member;
    unsigned selected = 0, pose = 0, instance = 0;
    // Main-score audio wins; otherwise the highest sprite with an enabled
    // film sound supplies the channel. Format/priority reference: clean
    // ScummVM 41ac2b31847622d0662d22c03fe6979e3b43cfbc score.cpp.
    for (unsigned i = DG_SPRITES - 1; !id && i; i--) {
      const dg_sprite_t *s = &d->sprites[i];
      const dg_member_t *m = d->film_loop_member[i];
      if (s->value.type && m) {
        id = dg_film_sound(d, i, ch, &pose, &instance);
        if (id) selected = i;
      }
    }
    bool restart = selected && selected == d->film_sound_sprite[ch] &&
        (instance != d->film_sound_instance[ch] || pose < d->film_sound_pose[ch]);
    d->film_sound_sprite[ch] = (uint16_t)selected;
    d->film_sound_pose[ch] = (uint16_t)pose;
    d->film_sound_instance[ch] = instance;
    if (id == d->sounds[ch] && !restart) continue;
    const dg_member_t *m = dg_member(d, id);
    if (id && (!m || m->type != 6)) {
      if (selected || m) { error(d, "score/film sound missing", d->movie->code->name); return; }
      if (d->platform.trace) d->platform.trace(d->context, "SCORE_SOUND_EMPTY");
    }
    d->sounds[ch] = id; d->sound_serial[ch]++;
    // A child's empty frame must not stop a later host/sibling playback.
    if (id || !owner || owner == d) play_member(d, ch, m);
  }
}
static uint32_t reference_id(dg_runtime_t *d, unsigned cast, unsigned member) {
  if (!member)
    return 0;
  if (!cast || cast > d->movie->cast_count || member > 65535) {
    error(d, "invalid cast", "reference");
    return 0;
  }
  const dg_cast_t *lib = &d->movie->casts[cast - 1];
  if (dg_p_d10(&d->profile)) {
    const dg_movie_t *swap = d10_cast_target(d, lib->name);
    // A swapped library's members live in the target archive's External cast.
    if (swap)
      return DG_ID(swap->id, 1u, member);
  }
  return DG_ID(lib->file, lib->cast, member);
}
unsigned dg_member_cast(dg_runtime_t *d, uint32_t id) {
  for (unsigned c = 0; c < d->movie->cast_count; c++) {
    if (dg_p_d10(&d->profile)) {
      const dg_movie_t *swap = d10_cast_target(d, d->movie->casts[c].name);
      if (swap) {
        if (swap->id == DG_ID_FILE(id) && DG_ID_CAST(id) == 1)
          return c + 1;
        continue;
      }
    }
    if (d->movie->casts[c].file == DG_ID_FILE(id) &&
        d->movie->casts[c].cast == DG_ID_CAST(id))
      return c + 1;
  }
  return 0;
}
static inline unsigned member_cast(dg_runtime_t *d, uint32_t id) {
  return dg_member_cast(d, id);
}
unsigned dg_member_pattern(const dg_runtime_t *d, const dg_member_t *m) {
  if (!m) return 1;
  for(unsigned i=0;i<d->field_count;i++)
    if(d->field_members[i]==m->id && d->field_patterns[i])return d->field_patterns[i];
  return m->pattern;
}
const char *dg_shape_texture(const dg_runtime_t *d, const dg_member_t *m, unsigned pattern) {
  if(!m || pattern<57 || pattern>64)return NULL;
  if (dg_p_modern(&d->profile)) {
    const dg_movie_t *owner=dg_loaded((dg_runtime_t *)d,DG_ID_FILE(m->id));
    if(owner) {
      unsigned cast=DG_ID_CAST(m->id);
      if(cast && cast<=owner->cast_count && owner->casts[cast-1].shape_patterns)
        return owner->casts[cast-1].shape_patterns[pattern-57];
    }
  }
  return pattern==m->pattern ? m->asset : NULL;
}
bool dg_palette_command(dg_runtime_t *d, uint32_t id, bool score_command) {
  if(!id)return true;
  int number=(int16_t)(id&65535u);
  if(number==-3) {
    for(unsigned i=0;i<256;i++)d->active_palette[i]=(255u-i)*0x010101u;
    d->palette_active=true;
    d->visual_revision++;
    return true;
  }
  if(number==-1 || number==-102) {
    dg_system_palette(d->active_palette,number==-102);
    d->palette_active=true;
    d->visual_revision++;
    return true;
  }
  const dg_member_t *member=dg_member(d,id);
  if(member && member->type==4 && member->palette_count==256 && member->palette) {
    memcpy(d->active_palette,member->palette,sizeof(d->active_palette));
    d->palette_active=true;
    d->visual_revision++;
    return true;
  }
  // Recovered scores can retain references to deleted/non-palette cast
  // slots. ScummVM41ac score.cpp renderPrePaletteCycle likewise leaves the
  // active palette intact when its lookup is absent; this is distinct from
  // a real palette whose color format is unsupported.
  if(score_command && number>0 && (!member || member->type!=4)) {
    if(d->platform.trace) {
      char message[256];
      snprintf(message,sizeof(message),"SCORE_PALETTE_UNAVAILABLE movie=%s frame=%u member=%u reason=%s",
               d->movie->code->name,d->frame,(unsigned)id,member?"not-palette":"missing");
      d->platform.trace(d->context,message);
    }
    return true;
  }
  error(d,"unsupported score palette",d->movie->code->name);
  return false;
}
static bool format_reference(lv_runtime_t *r, lv_t value, char *out,
                              size_t capacity) {
  dg_runtime_t *d = r->context;
  int n;
  if (lv_type(value) == LV_CASTLIB)
    n = snprintf(out, capacity, "castLib %ld", (long)lv_id(value));
  else if (lv_type(value) == LV_MEMBER || lv_type(value) == LV_FIELD)
    n = snprintf(out, capacity, "member %u of castLib %u",
                 (unsigned)lv_id(value) & 65535, member_cast(d, (uint32_t)lv_id(value)));
  else
    return false;
  if (n < 0 || (size_t)n >= capacity)
    lv_fail(r, "reference string capacity");
  return true;
}
const lv_handler_t *dg_resolve_script(lv_runtime_t *r, lv_t script,
                                      const char *name,
                                      const lv_movie_t **owner) {
  dg_runtime_t *d = r->context;
  const dg_movie_t *movie = dg_loaded(d, DG_ID_FILE(lv_id(script)));
  unsigned cast = DG_ID_CAST(lv_id(script));
  if (!movie || !cast || cast > movie->cast_count)
    return NULL;
  const char *cast_name = movie->casts[cast - 1].name;
  unsigned member = (uint32_t)lv_id(script) & 65535;
  if (name) {
    // The generated handler index answers a named lookup from one bucket.
    const lv_handler_t *h = lv_scan(movie->code, name, member, cast_name);
    if (h) *owner = movie->code;
    return h;
  }
  for (unsigned i = 0; i < movie->code->count; i++) {
    const lv_handler_t *h = &movie->code->handlers[i];
    if (h->member == member && eq(h->cast, cast_name)) {
      *owner = movie->code;
      return h;
    }
  }
  return NULL;
}
static lv_t script_identity(lv_runtime_t *r, const lv_movie_t *code,
                            const lv_handler_t *handler) {
  dg_runtime_t *d = r->context;
  const dg_movie_t *movie = NULL;
  for (unsigned i = 0; i < d->loaded_count; i++)
    if (d->loaded[i]->code == code) { movie = d->loaded[i]; break; }
  if (!movie && dg_p_d10(&d->profile)) {
    const dg_runtime_t *host = d;
    while (host->linked_parent || host->window_parent)
      host = host->linked_parent ? host->linked_parent : host->window_parent;
    movie = linked_loaded(host, 0, code);
    if (!movie && host->window_runtime) movie = linked_loaded(host->window_runtime, 0, code);
  }
  if (movie)
    for (unsigned cast = 0; cast < movie->cast_count; cast++)
      if (eq(movie->casts[cast].name, handler->cast))
        return lv_make(LV_SCRIPT, (int32_t)DG_ID(movie->id, cast + 1, handler->member));
  return (lv_t){0};
}
uint32_t dg_member_name_hash(const char *name) { return lv_text_hash(name); }
// The member number a name search would have found by walking the whole table.
// Every candidate still goes through eq, so a hash collision costs one extra
// comparison and folding disagreements cannot resolve the wrong member.
static unsigned indexed_member(const dg_movie_t *file, unsigned cast,
                               const char *name, uint32_t hash) {
  // Director 8.5.1r104 verified on native Windows (schatten-probe): member("")
  // does not match unnamed authored cast members (it returns member -1 of castLib 1).
  if (!name || !name[0])
    return 0;
  // Hand-written movies (tests, fixtures) carry no index; walk the table the
  // way this always did rather than making the index a construction rule.
  if (!file->member_index) {
    for (unsigned i = 0; i < file->member_count; i++)
      if (file->members[i].cast == cast && file->members[i].name &&
          eq(file->members[i].name, name))
        return file->members[i].number;
    return 0;
  }
  unsigned low = 0, high = file->member_count;
  while (low < high) {
    unsigned middle = low + (high - low) / 2;
    if (file->member_index[middle].hash < hash)
      low = middle + 1;
    else
      high = middle;
  }
  for (unsigned i = low;
       i < file->member_count && file->member_index[i].hash == hash; i++) {
    const dg_member_t *m = &file->members[file->member_index[i].member];
    if (m->cast == cast && eq(m->name, name))
      return m->number;
  }
  return 0;
}
static lv_t reference_value(lv_runtime_t *r, const char *kind, lv_t value,
                      lv_t library) {
  unsigned ln = lv_name_id(r, kind);
  dg_runtime_t *d = r->context;
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  if (modern && ln == LN_CASTLIB) {
    int32_t cast = 0;
    if (lv_type(value) == LV_STRING || lv_type(value) == LV_SYMBOL) {
      if (d10) {
        // Resident controller-window casts answer under their encoded ids.
        cast = d10_castlib_id(d, lv_cstr(r, value));
      } else {
        const char *wanted = lv_cstr(r, value);
        for (unsigned c = 0; c < d->movie->cast_count; c++)
          if (eq(wanted, d->movie->casts[c].name)) {
            cast = (int32_t)c + 1;
            break;
          }
      }
    } else
      cast = (int32_t)lv_integer(r, value);
    return lv_make(LV_CASTLIB, cast);
  }
  if (lv_type(value) == LV_MEMBER || lv_type(value) == LV_FIELD ||
      (modern && lv_type(value) == LV_SCRIPT)) {
    if (modern && ln == LN_SCRIPT)
      value = lv_make(LV_SCRIPT, lv_id(value));
    return value;
  }
  unsigned cast = 1, member = 0;
  if (lv_type(library) == LV_STRING || lv_type(library) == LV_SYMBOL) {
    cast = 0;
    const char *wanted = lv_cstr(r, library);
    for (unsigned i = 0; i < d->movie->cast_count; i++)
      if (eq(d->movie->casts[i].name, wanted))
        cast = i + 1;
    if (!cast) {
      if (d10) {
        // Resident controller-window code names its own cast libraries while
        // any stage movie plays; resolve them against the window's castlist.
        uint32_t window_id = 0;
        int window_hit = d10_window_member(d, lv_cstr(r, library), value, &window_id);
        if (window_hit == 1)
          return lv_make((ln == LN_FIELD)    ? LV_FIELD
                                : (ln == LN_SCRIPT) ? LV_SCRIPT
                                                     : LV_MEMBER, (int32_t)window_id);
        if (window_hit == 2) {
          // The window cast exists but has no member of that name: authored
          // probes observe #empty, exactly as an absent stage member does.
          if (!(ln == LN_SCRIPT))
            return lv_make((ln == LN_FIELD) ? LV_FIELD : LV_MEMBER, 0);
          error(d, "unknown member name", lv_cstr(r, value));
          return (lv_t){0};
        }
      }
      error(d, "unknown cast library", lv_cstr(r, library));
      return (lv_t){0};
    }
  } else if (lv_type(library) == LV_CASTLIB) {
    if (d10 && lv_id(library) >= 256) {
      const dg_cast_t *window_lib = d10_castlib(d, lv_id(library));
      uint32_t window_id = 0;
      int hit = window_lib
                    ? d10_window_member(d, window_lib->name, value, &window_id)
                    : 0;
      if (hit == 1)
        return lv_make((ln == LN_FIELD)    ? LV_FIELD
                              : (ln == LN_SCRIPT) ? LV_SCRIPT
                                                   : LV_MEMBER, (int32_t)window_id);
      if (hit == 2 && !(ln == LN_SCRIPT))
        return lv_make((ln == LN_FIELD) ? LV_FIELD : LV_MEMBER, 0);
      error(d, "unknown cast library", "window");
      return (lv_t){0};
    }
    cast = (unsigned)lv_id(library);
  } else if (lv_type(library) != LV_VOID)
    cast = (unsigned)lv_integer(r, library);
  if (lv_type(value) == LV_STRING || lv_type(value) == LV_SYMBOL) {
    // Every search below compares the same requested name against a whole
    // cast; resolving it once per scan instead of once per member is what
    // makes entering a behavior-heavy scene affordable.
    const char *wanted_member = lv_cstr(r, value);
    const uint32_t wanted_hash = dg_member_name_hash(wanted_member);
    if (dg_p_extended(&d->profile) && wanted_member[0]) {
      for (unsigned i = 0; i < d->dynamic_count; i++) {
        const dg_member_t *m = &d->dynamic_members[i].member;
        if (!m->type || !eq(m->name, wanted_member)) continue;
        for (unsigned k = 0; k < d->movie->cast_count; k++)
          if ((lv_type(library) == LV_VOID || k + 1 == cast) &&
              d->movie->casts[k].file == DG_ID_FILE(m->id))
            return lv_make(LV_MEMBER, (int32_t)m->id);
      }
    }
    if (!cast || cast > d->movie->cast_count) {
      // member(name, 0) — the castLibNum of an absent member — probes
      // nothing and answers the authored #empty reference.
      if (d10 && !(ln == LN_SCRIPT))
        return lv_make((ln == LN_FIELD) ? LV_FIELD : LV_MEMBER, 0);
      error(d, "invalid cast", "name search");
      return (lv_t){0};
    }
    const dg_cast_t *lib = &d->movie->casts[cast - 1];
    const dg_movie_t *file = dg_loaded(d, lib->file);
    unsigned lib_cast = lib->cast;
    if (d10) {
      const dg_movie_t *swap = d10_cast_target(d, lib->name);
      if (swap) {
        file = swap;
        lib_cast = 1;
      }
    }
    if (file)
      member = indexed_member(file, lib_cast, wanted_member, wanted_hash);
    if (modern && !member && lv_type(library) == LV_VOID) {
      for (unsigned k = 1; k <= d->movie->cast_count && !member; k++) {
        const dg_cast_t *other = &d->movie->casts[k - 1];
        const dg_movie_t *file = dg_loaded(d, other->file);
        unsigned other_cast = other->cast;
        if (d10) {
          const dg_movie_t *swap = d10_cast_target(d, other->name);
          if (swap) {
            file = swap;
            other_cast = 1;
          }
        }
        if (!file)
          continue;
        member = indexed_member(file, other_cast, wanted_member, wanted_hash);
        if (member)
          cast = k;
      }
    }
    if (!member) {
      if (d10) {
        uint32_t window_id = 0;
        if (lv_type(library) == LV_VOID &&
            d10_window_member(d, NULL, value, &window_id) == 1)
          return lv_make((ln == LN_FIELD)    ? LV_FIELD
                                : (ln == LN_SCRIPT) ? LV_SCRIPT
                                                     : LV_MEMBER, (int32_t)window_id);
      }
      if (modern && !(ln == LN_SCRIPT))
        return lv_make((ln == LN_FIELD) ? LV_FIELD : LV_MEMBER, 0);
      error(d, "unknown member name", lv_cstr(r, value));
      return (lv_t){0};
    }
  } else {
    member = (unsigned)lv_integer(r, value);
    if (lv_type(library) == LV_VOID && member >= 131072) {
      cast = 1 + (member >> 17);
      member &= 131071;
    }
  }
  unsigned referenced_type = (ln == LN_FIELD) ? LV_FIELD :
                             (modern && ln == LN_SCRIPT) ? LV_SCRIPT :
                             LV_MEMBER;
  return lv_make(referenced_type, (int32_t)reference_id(d, cast, member));
}
void dg_bounds(dg_runtime_t *d, unsigned index, int *left, int *top, int *right,
               int *bottom) {
  if (!index || index >= dg_p_sprite_limit(&d->profile)) {
    *left = *top = *right = *bottom = 0;
    return;
  }
  dg_sprite_bounds(d, &d->sprites[index], left, top, right, bottom);
}
void dg_sprite_rect(dg_runtime_t *d, const dg_sprite_t *s, int *left,
                    int *top, int *right, int *bottom) {
  const dg_member_t *m = dg_member(d, s->value.member);
  // Script-created pixels retain their own dimensions and registration.
  dg_member_t resized;
  if (dg_p_d10(&d->profile) || dg_p_modern(&d->profile)) {
    const dg_pixel_image_t *image = m ? dg_member_image(d, m->id) : NULL;
    if (m && m->type == 1 && image) {
      resized = *m;
      resized.width = (uint16_t)image->width;
      resized.height = (uint16_t)image->height;
      resized.reg_x = (int16_t)image->reg_x;
      resized.reg_y = (int16_t)image->reg_y;
      m = &resized;
    }
  }
  dg_member_t text_box;
  if (dg_p_cap_text_box(&d->profile)) {
    unsigned text_width,text_height;
    if (m && dg_text_dimensions(d,m->id,false,&text_width,&text_height)) {
      text_box=*m;text_box.width=(uint16_t)text_width;text_box.height=(uint16_t)text_height;m=&text_box;
    }
  }
  int width = s->value.width, height = s->value.height, rx = width / 2,
      ry = height / 2;
  if (m) {
    rx = m->reg_x;
    ry = m->reg_y;
    // Director 7+ text/field cast members size to their member box rather than
    // clipping to a stale score height when a tween span sets byte 1 bit 0x80
    // (verified on native Windows Director 8.5.1r104 VORSPANN f344 / LOGIN f12).
    bool unstretched_text = dg_p_modern(&d->profile) &&
        (m->type == 3 || m->type == 7) && !dg_button_kind(m) &&
        !(s->auto_mask & DG_SIZE);
    if ((!s->stretch || unstretched_text) && ((m->width && m->height) ||
                        (dg_p_extended(&d->profile) && m->type == 1)) &&
        (!dg_p_modern(&d->profile) || !dg_button_kind(m))) {
      width = m->width;
      height = m->height;
    } else {
      if (m->width)
        rx = rx * width / m->width;
      if (m->height)
        ry = ry * height / m->height;
    }
  }
  *left = s->value.x - rx;
  *top = s->value.y - ry;
  *right = *left + width;
  *bottom = *top + height;
}
void dg_sprite_quad(dg_runtime_t *d, const dg_sprite_t *s, float q[8]) {
  if (dg_p_modern(&d->profile) && s->custom_quad) {
    for (unsigned i = 0; i < 4; i++) {
      q[i * 2] = s->quad[i * 2] + s->value.x;
      q[i * 2 + 1] = s->quad[i * 2 + 1] + s->value.y;
    }
    return;
  }
  int l, t, r, b;
  sprite_rect(d, s, &l, &t, &r, &b);
  float x[4] = {l, r, r, l}, y[4] = {t, t, b, b};
  if (dg_p_modern(&d->profile)) {
    float radians = s->value.rotation * (3.14159265358979323846f / 18000.0f);
    float cs = cosf(radians), sn = sinf(radians);
    float shear = tanf(s->value.skew * (3.14159265358979323846f / 18000.0f));
    for (unsigned i = 0; i < 4; i++) {
      float xx = x[i] - s->value.x, yy = y[i] - s->value.y;
      if (s->flip_h)
        xx = -xx;
      if (s->flip_v)
        yy = -yy;
      xx += shear * yy;
      q[2 * i] = s->value.x + cs * xx - sn * yy;
      q[2 * i + 1] = s->value.y + sn * xx + cs * yy;
    }
  } else {
    for (unsigned i = 0; i < 4; i++) {
      q[2 * i] = x[i];
      q[2 * i + 1] = y[i];
    }
  }
}
bool dg_quad_uv(const float q[8], float x, float y, float *u, float *v) {
  float bx = q[2] - q[0], by = q[3] - q[1], cx = q[6] - q[0], cy = q[7] - q[1];
  float ex = q[0] - q[2] + q[4] - q[6], ey = q[1] - q[3] + q[5] - q[7];
  float determinant = bx * cy - by * cx;
  if (fabsf(determinant) < 0.0001f)
    return false;
  *u = ((x - q[0]) * cy - (y - q[1]) * cx) / determinant;
  *v = (bx * (y - q[1]) - by * (x - q[0])) / determinant;
  if (ex || ey)
    for (unsigned i = 0; i < 6; i++) {
      float px = q[0] + bx * *u + cx * *v + ex * *u * *v - x;
      float py = q[1] + by * *u + cy * *v + ey * *u * *v - y;
      float ux = bx + ex * *v, uy = by + ey * *v, vx = cx + ex * *u,
            vy = cy + ey * *u;
      determinant = ux * vy - uy * vx;
      if (fabsf(determinant) < 0.0001f)
        return false;
      *u -= (px * vy - py * vx) / determinant;
      *v -= (ux * py - uy * px) / determinant;
    }
  return *u >= 0 && *u < 1 && *v >= 0 && *v < 1;
}
void dg_sprite_bounds(dg_runtime_t *d, const dg_sprite_t *s, int *left,
                      int *top, int *right, int *bottom) {
  if (dg_p_modern(&d->profile) &&
      (s->value.rotation || s->value.skew || s->flip_h || s->flip_v ||
       s->custom_quad)) {
    float q[8];
    dg_sprite_quad(d, s, q);
    float l = q[0], t = q[1], r = q[0], b = q[1];
    for (unsigned i = 1; i < 4; i++) {
      if (q[2 * i] < l)
        l = q[2 * i];
      if (q[2 * i] > r)
        r = q[2 * i];
      if (q[2 * i + 1] < t)
        t = q[2 * i + 1];
      if (q[2 * i + 1] > b)
        b = q[2 * i + 1];
    }
    *left = floorf(l + 0.0001f);
    *top = floorf(t + 0.0001f);
    *right = ceilf(r - 0.0001f);
    *bottom = ceilf(b - 0.0001f);
    return;
  }
  sprite_rect(d, s, left, top, right, bottom);
}
static bool draw_after(const dg_runtime_t *d,unsigned left,unsigned right) {
  if (dg_p_d10(&d->profile)) {
    bool a=!!(d->flash_direct_channels[left>>5]&(UINT32_C(1)<<(left&31)));
    bool b=!!(d->flash_direct_channels[right>>5]&(UINT32_C(1)<<(right&31)));
    if(a!=b)return a;
  }
  return d->sprites[left].value.loc_z>d->sprites[right].value.loc_z;
}
unsigned dg_draw_order(dg_runtime_t *d, const uint16_t **out) {
  *out = d->order_cache;
  if (d->order_valid && d->order_cached == d->order_serial)
    return d->order_count;
  uint16_t *order = d->order_cache;
  unsigned count = 0;
  d->order_valid = true;
  d->order_cached = d->order_serial;
  const unsigned limit = dg_p_sprite_limit(&d->profile);
  const bool modern = dg_p_modern(&d->profile);
  // Walking every channel strides the whole sprite table, and this runs about
  // once per tick for the mouse hit test as well as once per render.
  // `active_sprites` is a superset of the occupied channels, so skipping its
  // empty words cannot drop a live sprite. Trails draw from every channel.
  if (modern && !d->trail_count) {
    for (unsigned word = 0; word < (limit + 31) / 32; word++) {
      uint32_t bits = d->active_sprites[word];
      if (!bits) continue;
      unsigned base = word * 32, last = base + 32;
      if (last > limit) last = limit;
      for (unsigned i = base ? base : 1; i < last; i++) {
        if (!(bits & (UINT32_C(1) << (i & 31))) || !d->sprites[i].value.type)
          continue;
        unsigned at = count;
        while (at && draw_after(d,order[at - 1],i)) {
          order[at] = order[at - 1];
          at--;
        }
        order[at] = i;
        count++;
      }
    }
    d->order_count = count;
    return count;
  }
  for (unsigned i = 1; i < limit; i++) {
    unsigned at = count;
    if (modern) {
      if (!d->sprites[i].value.type && !d->trail_count)
        continue;
      while (at && draw_after(d,order[at - 1],i)) {
        order[at] = order[at - 1];
        at--;
      }
    }
    order[at] = i;
    count++;
  }
  d->order_count = count;
  return count;
}
static bool picture_changed(dg_runtime_t *d, const dg_sprite_t *a,
                            const dg_sprite_t *b) {
  if (dg_p_modern(&d->profile)) {
    if (a->custom_quad != b->custom_quad ||
        (a->custom_quad && memcmp(a->quad, b->quad, sizeof(a->quad))))
      return true;
    if (a->value.rotation != b->value.rotation ||
        a->value.skew != b->value.skew || a->value.loc_z != b->value.loc_z ||
        a->flip_h != b->flip_h || a->flip_v != b->flip_v ||
        a->value.fore_rgb != b->value.fore_rgb ||
        a->value.back_rgb != b->value.back_rgb)
      return true;
  }
  if (a->visible != b->visible || a->stretch != b->stretch ||
      a->value.member != b->value.member || a->value.x != b->value.x ||
      a->value.y != b->value.y || a->value.width != b->value.width ||
      a->value.height != b->value.height ||
      dg_sprite_opacity(d, a) != dg_sprite_opacity(d, b) ||
      a->value.type != b->value.type || a->value.ink != b->value.ink ||
      a->value.fore != b->value.fore || a->value.back != b->value.back ||
      (a->value.thickness & 15) != (b->value.thickness & 15))
    return true;
  // Native-film presentation compares effective child pictures separately.
  // A changed clock alone (held poses or script-populated templates) is not
  // a changed picture. Flattened legacy films retain their pose comparison.
  if (dg_p_d10(&d->profile) && a->film_instance) {
    const dg_member_t *m=dg_member(d,a->value.member);
    if(m&&m->type==2&&!m->source_xtra&&(m->film_tracks||m->film_frames))
      return film_picture_changed(d,a);
  }
  if (a->film_frame == b->film_frame)
    return false;
  const dg_member_t *m = dg_member(d, a->value.member);
  return dg_film_pose(m, a) != dg_film_pose(m, b);
}
static bool overlaps(dg_runtime_t *d, const dg_sprite_t *a,
                     const dg_sprite_t *b) {
  int l, t, r, bb, ll, tt, rr, bbb;
  dg_sprite_bounds(d, a, &l, &t, &r, &bb);
  dg_sprite_bounds(d, b, &ll, &tt, &rr, &bbb);
  return l < rr && ll < r && t < bbb && tt < bb;
}
// Whether channel i's member is a film loop, refreshed when its member
// changes. Every member change reaches event_channel_changed, so this runs
// there; the frame advance then reads only the film channels.
static void film_channel_changed(dg_runtime_t *d, unsigned i) {
  dg_sprite_t *s = &d->sprites[i];
  if (s->value.member == d->film_member[i]) return;
  if (dg_p_d10(&d->profile)) {
    dg_film_reset(d, i);
    // A changed parent member starts a new set of film subchannels.
    for (unsigned n = 0; n < d->film_child_count;) {
      if (d->film_children[n].parent == i)
        d->film_children[n] = d->film_children[--d->film_child_count];
      else n++;
    }
    s->flash_variant = s->flash_clock = 0;
    s->flash_phase = 0;
  }
  d->film_member[i] = s->value.member;
  const dg_member_t *m = dg_member(d, s->value.member);
  bool loop = m && m->type == 2 && m->film_count;
  d->film_loop_channel[i] = loop;
  d->film_loop_member[i] = loop ? m : NULL;
  uint32_t bit = UINT32_C(1) << (i & 31);
  if (dg_p_d10(&d->profile)) {
    if (m && m->source_xtra == 1 && m->flash_rate)
      s->film_paused = dg_flash_initial_paused(d,m);
    film_stop_action(m, s);
    if (m && m->type == 9) d->linked_channels[i >> 5] |= bit;
    else d->linked_channels[i >> 5] &= ~bit;
    if (m && m->source_xtra==1 && m->flash_direct_to_stage) d->flash_direct_channels[i>>5]|=bit;
    else d->flash_direct_channels[i>>5]&=~bit;
  }
  if (loop)
    d->film_channels[i >> 5] |= bit;
  else
    d->film_channels[i >> 5] &= ~bit;
}
void dg_event_channel_changed(dg_runtime_t *d, unsigned i) {
  if (dg_p_d7_or_d10(&d->profile))
    d->mouse_hit_valid = false;
  film_channel_changed(d, i);
  uint32_t bit = UINT32_C(1) << (i & 31);
  for (unsigned phase = 0; phase < 3; phase++)
    d->event_quiet[phase][i >> 5] &= ~bit;
  bool eligible = d->sprites[i].value.member ||
                  (d->values &&
                   lv_type(d->values->roots[DG_BEHAVIOR_ROOT + i]) != LV_VOID);
  if (eligible)
    d->event_channels[i >> 5] |= bit;
  else
    d->event_channels[i >> 5] &= ~bit;
}
void dg_sprite_changed(dg_runtime_t *d, unsigned i) {
  if (!i || i >= DG_SPRITES)
    return;
  if (dg_p_modern(&d->profile))
    event_channel_changed(d, i);
  if (dg_p_d10(&d->profile)) {
    dg_sprite_t *s=&d->sprites[i];
    const dg_member_t *m=dg_member(d,s->value.member);
    if (m && m->flash_variant_count > 1 && !s->flash_variant && d->values) {
      uint32_t x=d->values->random_state;
      x ^= x << 13; x ^= x >> 17; x ^= x << 5;
      d->values->random_state=x;
      s->flash_variant=(uint8_t)(1 + x % m->flash_variant_count);
    }
  }
  d->order_serial++;
  d->active_sprites[i >> 5] |= UINT32_C(1) << (i & 31);
  if (!d->stage_dirty[i]) {
    d->stage_dirty[i] = true;
    d->stage_channels[d->stage_count++] = (uint16_t)i;
  }
}
void dg_update_stage(dg_runtime_t *d) {
  if (dg_p_d10(&d->profile) && d->movie && !d->values->failed)
    d10_score_sounds(d);
  // Trails preserve each committed image of a moved/recast sprite, even when
  // several updateStage calls occur between physical display refreshes.
  // A normal sprite's dirty area erases intersecting trails, including the
  // source game's hide/show of the arithmetic text panels to clear glyphs.
  for (unsigned n = 0; n < d->stage_count; n++) {
    unsigned i = d->stage_channels[n];
    const dg_sprite_t *s = &d->sprites[i], *old = &d->staged[i];
    if (!picture_changed(d, s, old))
      continue;
    d->visual_revision++;
    if (old->trails && old->visible && old->value.type &&
        (dg_sprite_opacity(d, old) ||
         (dg_p_d10(&d->profile) &&
          dg_film_container_effects(d, dg_member(d, old->value.member))))) {
      if (d->trail_count == DG_TRAILS) {
        error(d, "sprite trail capacity", "exceeded");
        break;
      }
      d->trails[d->trail_count++] = (dg_trail_t){i, *old};
      d->order_serial++; // trails draw from every channel
    }
  }
  for (unsigned n = 0; n < d->stage_count; n++) {
    unsigned i = d->stage_channels[n];
    const dg_sprite_t *s = &d->sprites[i], *old = &d->staged[i];
    if (s->trails || old->trails || !picture_changed(d, s, old))
      continue;
    for (unsigned j = 0; j < d->trail_count;) {
      if ((s->value.type && overlaps(d, &d->trails[j].sprite, s)) ||
          (old->value.type && overlaps(d, &d->trails[j].sprite, old))) {
        memmove(&d->trails[j], &d->trails[j + 1],
                (--d->trail_count - j) * sizeof(d->trails[0]));
      } else
        j++;
    }
  }
  for (unsigned n = 0; n < d->stage_count; n++) {
    unsigned i = d->stage_channels[n];
    d->staged[i] = d->sprites[i];
    if (dg_p_d10(&d->profile))
      film_picture_committed(d,&d->sprites[i]);
    if (!d->sprites[i].value.type) {
      d->active_sprites[i >> 5] &= ~(UINT32_C(1) << (i & 31));
      d->order_serial++;
    }
    d->stage_dirty[i] = false;
  }
  d->stage_count = 0;
}
// Three questions about one member/script ID, answered by walking the whole
// handler table of the owning movie: cast-script click handlers, any mouse
// handler (including hover), and click-specific handlers (mouseDown/mouseUp).
enum { MOUSE_CAST = 1u, MOUSE_SCRIPT = 2u, MOUSE_CLICK = 4u };
static bool declares_mouse(dg_runtime_t *d, uint32_t id, unsigned query) {
  const dg_movie_t *m = dg_loaded(d, DG_ID_FILE(id));
  unsigned cast = DG_ID_CAST(id);
  if (!m || !cast || cast > m->cast_count)
    return false;
  for (unsigned i = 0; i < m->code->count; i++) {
    const lv_handler_t *h = &m->code->handlers[i];
    if (h->member != (id & 65535) || !eq(h->cast, m->casts[cast - 1].name))
      continue;
    if (query == MOUSE_CAST) {
      if (eq(h->kind, "CastScript") &&
          (eq(h->name, "mousedown") || eq(h->name, "mouseup")))
        return true;
    } else if (query == MOUSE_CLICK) {
      if (eq(h->name, "mousedown") || eq(h->name, "mouseup") ||
          eq(h->name, "mouseupoutside") || eq(h->name, "rightmousedown") ||
          eq(h->name, "rightmouseup"))
        return true;
    } else if (eq(h->name, "mousedown") || eq(h->name, "mouseup") ||
               eq(h->name, "mouseupoutside") || eq(h->name, "mouseenter") ||
               eq(h->name, "mouseleave") || eq(h->name, "mousewithin"))
      return true;
  }
  return false;
}
static bool memo_mouse(dg_runtime_t *d, uint32_t id, unsigned query) {
  // Fowler-Noll-Vo style spread over the packed file/cast/member ID, whose low
  // bits alone would collide across every cast of one movie.
  unsigned slot = (id * UINT32_C(0x9e3779b1)) >> 26;
  if (d->mouse_memo[slot].id != id) {
    d->mouse_memo[slot].id = id;
    d->mouse_memo[slot].known = d->mouse_memo[slot].mouse = 0;
  }
  if (!(d->mouse_memo[slot].known & query)) {
    d->mouse_memo[slot].known |= (uint8_t)query;
    if (declares_mouse(d, id, query))
      d->mouse_memo[slot].mouse |= (uint8_t)query;
  }
  return d->mouse_memo[slot].mouse & query;
}
static bool cast_mouse(dg_runtime_t *d, uint32_t id) {
  return memo_mouse(d, id, MOUSE_CAST);
}
static bool mouse_behavior_query(dg_runtime_t *d, unsigned channel,
                                 unsigned query) {
  lv_runtime_t *r = d->values;
  lv_t list = r->roots[DG_BEHAVIOR_ROOT + channel];
  if (lv_type(list) != LV_LIST) return false;
  for (unsigned i = 1; i <= lv_count(r, list); i++) {
    lv_t receiver = lv_at(r, list, i);
    // The list and the ancestor chain are live state, so they are still walked
    // every time; only the per-script answer comes from the memo.
    for (unsigned depth = 0; lv_type(receiver) == LV_INSTANCE && depth < 64; depth++) {
      lv_t script = lv_get(r, NULL, "script", receiver);
      if (memo_mouse(d, (uint32_t)lv_id(script), query))
        return true;
      receiver = lv_get(r, NULL, "ancestor", receiver);
    }
  }
  return false;
}
static bool mouse_behavior(dg_runtime_t *d, unsigned channel) {
  return mouse_behavior_query(d, channel, MOUSE_SCRIPT);
}
static unsigned hit_sprite(dg_runtime_t *d, int x, int y, bool active,
                           bool cursor_only, bool click_only) {
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const uint16_t *order;
  unsigned count = dg_draw_order(d, &order);
  while (count) {
    unsigned i = order[--count];
    dg_sprite_t *s = &d->sprites[i];
    if (!s->visible || !s->value.type)
      continue;
    if (cursor_only && !dg_cursor_active(s->cursor))
      continue;
    if (!extended && active && !s->value.script && !s->moveable &&
        (!modern || !dg_button_kind(dg_member(d,s->value.member))) &&
        !cast_mouse(d, s->value.member))
      continue;
    int l, t, r, b;
    dg_bounds(d, i, &l, &t, &r, &b);
    if (x >= l && x < r && y >= t && y < b) {
      // A behavior that only animates a sprite is not a mouse receiver.
      // Likewise, under D8.5 a hover-only overlay (e.g. KALENDER's M2SoundPlay
      // with only mouseEnter/mouseLeave) receives hover but must not swallow
      // mouseDown/mouseUp clicks aimed at the button channel beneath it.
      if (extended && active && !s->moveable &&
          !dg_button_kind(dg_member(d,s->value.member)) &&
          !dg_text_editable(d, i)) {
        const dg_member_t *hm = dg_member(d, s->value.member);
        const dg_text_extra_t *txe = (d85 && hm) ? dg_text_extra(d, hm->id) : NULL;
        bool has_links = txe && txe->link_count > 0;
        bool wants_event = click_only
                               ? (has_links || mouse_behavior_query(d, i, MOUSE_CLICK) ||
                                  cast_mouse(d, s->value.member))
                               : (mouse_behavior(d, i) || cast_mouse(d, s->value.member));
        if (!wants_event) continue;
      }
      const dg_member_t *m = dg_member(d, s->value.member);
      int tx = x - l, ty = y - t, tw = r - l, th = b - t;
      if (modern) {
        float q[8];
        dg_sprite_quad(d, s, q);
        float u, v;
        if (!dg_quad_uv(q, x + 0.5f, y + 0.5f, &u, &v))
          continue;
        if (s->custom_quad) {
          if (s->flip_h)
            u = 1 - u;
          if (s->flip_v)
            v = 1 - v;
        }
        tx = u * 65536;
        ty = v * 65536;
        if (tx > 65535) tx = 65535;
        if (ty > 65535) ty = 65535;
        tw = th = 65536;
      }
      if (d10) {
        const dg_pixel_image_t *image = m ? dg_member_image(d, m->id) : NULL;
        if (image) {
          unsigned px = (unsigned)tx * image->width / (unsigned)tw;
          unsigned py = (unsigned)ty * image->height / (unsigned)th;
          if (s->value.ink == 8) {
            if (px >= image->width || py >= image->height) continue;
            size_t at = (size_t)py * image->width + px;
            if (image->use_alpha) {
              if (!(image->pixels[at] >> 24)) continue;
            } else {
              const uint8_t *matte = dg_image_matte(d, image);
              if (!matte || !matte[at]) continue;
            }
          }
          return i;
        }
      }
      if (m && (m->type == 1 || m->type == 5 || m->type == 12) && d->platform.hit &&
          !d->platform.hit(d->context, m, s->value.ink, tx * m->width / tw,
                           ty * m->height / th))
        continue;
      return i;
    }
  }
  return 0;
}
unsigned dg_hit(dg_runtime_t *d, int x, int y) {
  return hit_sprite(d, x, y, false, false, false);
}
unsigned dg_mouse_hit(dg_runtime_t *d, int x, int y) {
  if (dg_p_d7_or_d10(&d->profile)) {
    // Frame dispatch repeatedly polls hover between script calls. Geometry and
    // behavior state are unchanged there; avoid rescanning the full sprite score.
    if (d->mouse_hit_valid && d->mouse_hit_x == x && d->mouse_hit_y == y)
      return d->mouse_hit_result;
    d->mouse_hit_x = x; d->mouse_hit_y = y;
    d->mouse_hit_result = hit_sprite(d, x, y, true, false, false);
    d->mouse_hit_valid = true;
    return d->mouse_hit_result;
  }
  if (dg_p_modern(&d->profile) && !dg_p_extended(&d->profile))
    return hit_sprite(d, x, y, false, false, false);
  return hit_sprite(d, x, y, true, false, false);
}
static unsigned dg_click_hit(dg_runtime_t *d, int x, int y) {
  if (dg_p_d85(&d->profile) && dg_p_extended(&d->profile))
    return hit_sprite(d, x, y, true, false, true);
  return dg_mouse_hit(d, x, y);
}
dg_cursor_t dg_cursor_at(dg_runtime_t *d, int x, int y) {
  // Score::renderCursor searches for a cursor-bearing channel independently
  // of click handlers, then uses the movie default (including hidden 200).
  unsigned channel = hit_sprite(d, x, y, false, true, false);
  return channel ? d->sprites[channel].cursor : d->cursor;
}
dg_cursor_t dg_cursor_current(dg_runtime_t *d) {
  if (dg_p_d5(&d->profile) && d->native_dialog && d->suspended_stage &&
      (d->mouse_x < 0 || d->mouse_y < 0 || d->mouse_x >= 416 || d->mouse_y >= 240))
    return dg_cursor_at(d->suspended_stage, d->mouse_x + 112, d->mouse_y + 100);
  return dg_cursor_at(d, d->mouse_x, d->mouse_y);
}

const dg_text_extra_t *dg_text_extra(dg_runtime_t *d, uint32_t member) {
  const dg_movie_t *movie = dg_loaded(d, DG_ID_FILE(member));
  for (unsigned i = 0; movie && i < movie->text_extra_count; i++)
    if (movie->text_extras[i].member == member)
      return &movie->text_extras[i];
  return NULL;
}
void dg_cursor_set(dg_runtime_t *d, dg_cursor_t *target, lv_t value) {
  lv_runtime_t *r = d->values;
  dg_cursor_t next = {0};
  if (dg_p_d10(&d->profile) && lv_type(value) == LV_MEMBER) {
    const dg_member_t *m = dg_member(d, (uint32_t)lv_id(value));
    if (!m || m->source_xtra != 5 || m->type != 1 || !m->asset ||
        !m->width || !m->height || m->width > 16 || m->height > 16) {
      error(d, "cursor member", "invalid converted Cursor Xtra");
      return;
    }
    next.image = m->id;
  } else if (lv_type(value) == LV_LIST) {
    unsigned count = lv_count(r, value);
    if (!count) { error(d, "cursor bitmap list", "empty"); return; }
    for (unsigned i = 0; i < 2 && i < count; i++) {
      lv_t item = lv_at(r, value, i + 1), ref;
      if (lv_type(item) == LV_NUMBER) {
        int32_t n = lv_integer(r, item);
        if (i && !n) continue; // Getter represents an absent mask as zero.
        if (n < 0) { error(d, "cursor bitmap member", "negative"); return; }
        ref = reference(r, "member", lv_num(n & 131071), lv_num(1 + (n >> 17)));
      } else ref = reference(r, "member", item, (lv_t){0});
      const dg_member_t *m = dg_member(d, (uint32_t)lv_id(ref));
      if (r->failed) return;
      if (dg_p_d7_or_d10(&d->profile)) {
        // D7 readFromCast leaves the current cursor intact for an absent cast.
        // DAG13 retains references 2000/2001 without corresponding media.
        if (!m) {
          if (d->platform.trace) d->platform.trace(d->context, "CURSOR_MEMBER_EMPTY");
          return;
        }
        // So does a member that is no bitmap: Löwenzahn 7's piano names
        // "Hotspot" and its own shape member of that name answers first.
        if (m->type != 1 || !m->width || !m->height) {
          if (d->platform.trace) d->platform.trace(d->context, "CURSOR_MEMBER_NOT_BITMAP");
          return;
        }
      }
      if (!m || m->type != 1 || !m->width || !m->height) {
        error(d, "cursor bitmap member", i ? "invalid mask" : "invalid image");
        return;
      }
      if (i) next.mask = m->id; else next.image = m->id;
    }
  } else {
    if (lv_type(value) != LV_NUMBER) {
      error(d, "cursor value", "expected built-in number, Cursor Xtra member or bitmap list");
      return;
    }
    next.resource = lv_integer(r, value);
    if (r->failed) return;
    if (!dg_cursor_supported(next.resource)) {
      char detail[96];
      snprintf(detail,sizeof(detail),"%d: expected standard cursor ID or Cursor Xtra member",(int)next.resource);
      error(d, "unsupported cursor resource", detail);
      return;
    }
  }
  *target = next;
}
lv_t dg_cursor_get(dg_runtime_t *d, dg_cursor_t value) {
  if (!value.image) return lv_num(value.resource);
  if (dg_p_d10(&d->profile)) {
    const dg_member_t *m = dg_member(d, value.image);
    if (m && m->source_xtra == 5) return lv_make(LV_MEMBER, (int32_t)m->id);
  }
  uint32_t ids[] = {value.image, value.mask};
  lv_t pair[2];
  for (unsigned i = 0; i < 2; i++) {
    unsigned cast = member_cast(d, ids[i]);
    pair[i] = lv_num(ids[i] ? (ids[i] & 65535) + (cast ? (cast - 1) << 17 : 0) : 0);
  }
  return lv_list(d->values, 2, pair, false);
}
dg_sprite_t *dg_sprite(dg_runtime_t *d, lv_t owner) {
  if (lv_type(owner) != LV_SPRITE || lv_id(owner) < 0 ||
      (unsigned)lv_id(owner) >= dg_p_sprite_limit(&d->profile)) {
    // Rollover helpers probe offset channels beyond the score; an absent
    // sprite answers empty values, exactly as the original.
    if (dg_p_d10(&d->profile) && lv_type(owner) == LV_SPRITE) return NULL;
    error(d, "invalid sprite", "property access");
    return NULL;
  }
  return &d->sprites[lv_id(owner)];
}
lv_t dg_behavior_property(dg_runtime_t *d, unsigned channel, const char *name) {
  lv_runtime_t *r = d->values;
  lv_t list = r->roots[DG_BEHAVIOR_ROOT + channel];
  if (lv_type(list) == LV_LIST) for (unsigned i = 1; i <= lv_count(r, list); i++) {
    lv_t instance = lv_at(r, list, i);
    if (lv_type(instance) != LV_INSTANCE) continue;
    if (lv_has_property(r, instance, name)) return instance;
    // Declared behavior properties exist before their first assignment. The
    // instance getter already returns VOID for those uninitialized values.
    const lv_movie_t *owner = NULL;
    lv_t script = lv_get(r, NULL, "script", instance);
    const lv_handler_t *handler = resolve_script(r, script, NULL, &owner);
    if (handler) for (unsigned p = 0; p < handler->property_count; p++)
      if (eq(handler->property_names[p], name)) return instance;
  }
  return (lv_t){0};
}
lv_t dg_reference(lv_runtime_t *r, const char *kind, lv_t value, lv_t library) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10) {
    target = window_native_begin(base, (lv_t){0});
    r->context = window_target(base);
  }
  lv_t result = reference_value(r, kind, value, library);
  if (d10) {
    r->context = base;
    window_native_end(base, target);
  }
  return result;
}
lv_t dg_get(lv_runtime_t *r, const char *name, lv_t owner) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10) {
    target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
  }
  lv_t result = dg_get_value(r, name, owner);
  if (d10) {
    r->context = base;
    window_native_end(base, target);
  }
  return result;
}
void dg_set(lv_runtime_t *r, const char *name, lv_t owner, lv_t value) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10) {
    target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
  }
  dg_set_value(r, name, owner, value);
  if (d10) {
    r->context = base;
    window_native_end(base, target);
  }
}
bool dg_call(lv_runtime_t *r, const char *name, unsigned argc,
             const lv_t *a, lv_t *out, bool *yield) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10)
    target = window_native_begin(base, argc ? a[0] : (lv_t){0});
  bool result = dg_call_value(r, name, argc, a, out, yield);
  if (d10)
    window_native_end(base, target);
  return result;
}
void dg_trace(lv_runtime_t *r, lv_t value) {
  dg_runtime_t *d = r->context;
  char text[512];
  if (d->platform.trace && lv_format(r, value, text, sizeof(text)))
    d->platform.trace(d->context, text);
}
static bool native_text_splice(lv_runtime_t *r,lv_t owner,const char *kind,
                               lv_t first,lv_t last,lv_t value,lv_t text) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10) {
    target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
  }
  bool result = dg_text_format_splice(r->context, (uint32_t)lv_id(owner), kind, first, last, value, text);
  if (d10) {
    r->context = base;
    window_native_end(base, target);
  }
  return result;
}
static bool native_property_get(lv_runtime_t *r,lv_t owner,const char *name,lv_t *out) {
  dg_runtime_t *base = r->context;
  if (dg_p_d10(&base->profile)) {
    dg_runtime_t *target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
    bool result = dg_text_format_property_get(r, owner, name, out) || d10_flash_property_get(r, owner, name, out);
    r->context = base;
    window_native_end(base, target);
    return result;
  }
  return dg_text_format_property_get(r, owner, name, out);
}
static bool native_property_set(lv_runtime_t *r,lv_t owner,const char *name,lv_t value) {
  dg_runtime_t *base = r->context;
  if (dg_p_d10(&base->profile)) {
    dg_runtime_t *target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
    bool result = dg_text_format_property_set(r, owner, name, value) || dg_d10_avm_property_set(r, owner, name, value);
    r->context = base;
    window_native_end(base, target);
    return result;
  }
  return dg_text_format_property_set(r, owner, name, value);
}
static lv_services_t director_services(const dg_profile_t *p) {
  bool modern = dg_p_modern(p);
  return (lv_services_t){
      .get = dg_get,
      .set = dg_set,
      .reference = dg_reference,
      .call = dg_call,
      .trace = dg_trace,
      .property_get = modern && !dg_p_d5(p) ? native_property_get : NULL,
      .property_set = modern && !dg_p_d5(p) ? native_property_set : NULL,
      .text_splice = modern && !dg_p_d5(p) ? native_text_splice : NULL,
      .property_changed = dg_p_d10(p) ? d10_flash_property_changed : NULL,
      .resolve = modern ? dg_resolve_script : NULL,
      .script = modern ? script_identity : NULL,
      .format = modern ? format_reference : NULL,
  };
}
void dg_init_profile(dg_runtime_t *d, lv_runtime_t *r, dg_profile_t profile,
                     dg_platform_t platform, void *context,
                     const char *const *names, unsigned count,
                     uint32_t seed) {
  memset(d, 0, sizeof(*d));
  d->values = r;
  d->profile = profile;
  d->platform = platform;
  d->context = context;
  d->mouse_x = 320;
  d->mouse_y = 240;
  d->sound_level = 7;
  d->idle_handler_period = dg_p_d7_up(&profile) ? 1 : 0;
  d->color_depth = dg_p_modern(&profile) ? 32 : 8;
  for (unsigned ch = 0; ch < DG_SOUND_CHANNELS; ch++)
    d->channel_volume[ch] = 255;
  if (profile.color_depth)
    d->color_depth = profile.color_depth;
  d->float_precision = 4;
  lv_init_profile(r, profile, director_services(&profile), d, names, count, seed);
  r->roots[0] = lv_list(r, 1, (lv_t[]){lv_text(r, "C:\\", false)}, false);
  if (dg_p_d5(&profile))
    r->roots[DG_BEHAVIOR_ROOT+DG_SPRITES] = lv_list(r, 0, NULL, false);
}
void dg_set_profile(dg_runtime_t *d, dg_profile_t profile) {
  d->profile = profile;
  if (d->values) {
    lv_set_profile(d->values, profile);
    d->values->services = director_services(&profile);
    if (dg_p_d5(&profile) && lv_type(d->values->roots[DG_BEHAVIOR_ROOT + DG_SPRITES]) == LV_VOID)
      d->values->roots[DG_BEHAVIOR_ROOT + DG_SPRITES] = lv_list(d->values, 0, NULL, false);
  }
  d->idle_handler_period = dg_p_d7_up(&profile) ? 1 : 0;
  d->color_depth = profile.color_depth ? profile.color_depth
                                       : (dg_p_modern(&profile) ? 32 : 8);
}
static void reset_score(dg_runtime_t *d) {
  memset(d->score, 0, sizeof(d->score));
  // Specs store normalized opacity, not D6's raw transparency byte. An
  // untouched score channel is raw zero, hence fully opaque when activated.
  // In Director 7+ an empty channel also defaults to black foreground (255)
  // and white background (0 / 0xffffff) rather than palette index 0 (white).
  // Rewinds must preserve these defaults even before a channel's first delta.
  bool d7_up = dg_p_d7_up(&d->profile);
  for (unsigned ch = 6; ch < sizeof(d->score) / sizeof(d->score[0]); ch++) {
    d->score[ch].blend = 100;
    if (d7_up) {
      d->score[ch].fore = 255;
      d->score[ch].back_rgb = 0xffffffu;
    }
  }
}
void dg_apply_spec(const dg_runtime_t *d, dg_sprite_t *s, const dg_spec_t *v,
                   unsigned mask) {
  bool empty_d7_up = dg_p_d7_up(&d->profile) && !v->type;
  if (mask & DG_MEMBER)
    set_member(s, v->member);
  if (mask & DG_POSITION) {
    s->value.x = v->x;
    s->value.y = v->y;
  }
  if (mask & (DG_WIDTH | DG_MEMBER))
    s->value.width = v->width;
  if (mask & (DG_HEIGHT | DG_MEMBER))
    s->value.height = v->height;
  if (mask & DG_INK) {
    s->value.ink = v->ink;
    s->stretch = v->stretch;
    s->trails = v->trails;
  }
  if (mask & DG_FORE) {
    s->value.fore_rgb = empty_d7_up ? 0u : v->fore_rgb;
    s->value.flags = (s->value.flags & ~16u) | (empty_d7_up ? 0u : (v->flags & 16u));
  }
  if (mask & DG_BACK) {
    s->value.back_rgb = empty_d7_up ? 0xffffffu : v->back_rgb;
    s->value.flags = (s->value.flags & ~32u) | (empty_d7_up ? 0u : (v->flags & 32u));
  }
  if (mask & DG_ROTATION)
    s->value.rotation = v->rotation;
  if (mask & DG_SKEW)
    s->value.skew = v->skew;
  if (mask & DG_FORE)
    s->value.fore = empty_d7_up ? 255u : v->fore;
  if (mask & DG_BACK)
    s->value.back = empty_d7_up ? 0u : v->back;
  if (mask & DG_THICKNESS) {
    s->value.thickness = v->thickness;
    if (dg_p_modern(&d->profile)) {
      if (!(s->auto_mask & DG_AUTO_FLIP_H))
        s->flip_h = !!(v->thickness & DG_FLIP_H);
      if (!(s->auto_mask & DG_AUTO_FLIP_V))
        s->flip_v = !!(v->thickness & DG_FLIP_V);
    }
  }
  if (mask & DG_BLEND)
    s->value.blend = v->blend;
  if (mask & DG_TYPE)
    s->value.type = v->type;
  if (mask & DG_MOVEABLE) {
    s->value.flags = empty_d7_up ? (v->flags & ~48u) : v->flags;
    s->moveable = !!(v->flags & 128);
  }
}
static void schedule_frame(dg_runtime_t *d, uint64_t base, bool reset) {
  unsigned tempo = d->puppet_tempo ? d->puppet_tempo : d->tempo;
  if (dg_p_d10(&d->profile) && d->linked_parent) {
    const dg_runtime_t *host = d->linked_parent;
    tempo = host->puppet_tempo ? host->puppet_tempo : host->tempo;
    d->tempo = tempo;
  }
  if (!tempo)
    tempo = 30;
  if (reset || tempo != d->clock_tempo)
    d->frame_remainder = 0;
  d->clock_tempo = tempo;
  uint64_t period = 60000000u / tempo;
  d->frame_remainder += 60000000u % tempo;
  if (d->frame_remainder >= tempo) {
    period++;
    d->frame_remainder -= tempo;
  }
  if (dg_p_modern(&d->profile) && d->score_delay && !d->puppet_tempo)
    period = (uint64_t)d->score_delay * 60000000;
  if (dg_p_d5(&d->profile)) {
    unsigned raw = d->score[1].type;
    d->score_wait = raw >= 128 && raw < 196 ? raw : 0;
  }
  if (dg_p_d5(&d->profile) || dg_p_d10(&d->profile))
    d->actor_cursor = 0;
  d->frame_deadline = base + period;
  d->frame_stalled = false;
  if (dg_p_d85(&d->profile))
    d->tempo_clicked = false;
}
static bool d6_queue_cleanup(dg_runtime_t *, unsigned, bool, bool, bool);
// Instantiate a channel's authored behaviors into its root slot, run each
// constructor and apply the score's parameter proplist. Channel zero is the
// script channel, whose behaviors carry the frame's authored properties —
// which narration cue to speak, how long to hold for it — so they need a real
// instance to hold them just as a sprite behavior does.
static void attach_behaviors(dg_runtime_t *d, unsigned channel,
                             const dg_behavior_t *behaviors, unsigned count) {
  if (dg_p_d10(&d->profile) && d->linked_parent && (!channel || !(d->linked_flags & 16))) return;
  lv_runtime_t *r = d->values;
  lv_t list = lv_list(r, 0, NULL, false);
  r->roots[DG_BEHAVIOR_ROOT + channel] = list;
  unsigned attached = 0;
  for (unsigned n = 0; n < count && !r->failed; n++) {
    const dg_behavior_t *behavior = &behaviors[n];
    // The authored score can reference a deleted script member; the
    // original attaches nothing there. A dangling instance must never
    // resolve by name into another movie's handlers.
    if (dg_p_d10_family(&d->profile) && !dg_member(d, behavior->script)) {
      if (d->platform.trace) {
        char text[64];
        snprintf(text, sizeof(text), "BEHAVIOR_MEMBER_ABSENT %lu",
                 (unsigned long)behavior->script);
        d->platform.trace(d->context, text);
      }
      continue;
    }
    lv_t instance = lv_instance(r, lv_make(LV_SCRIPT, (int32_t)behavior->script));
    lv_set_at(r, list, ++attached, instance);
    const lv_movie_t *owner = NULL;
    lv_t script = lv_make(LV_SCRIPT, (int32_t)behavior->script);
    // Dispatch keeps collection running: a thousand-channel score's
    // constructors would otherwise fill the heap inside one atomic span.
    if (resolve_script(r, script, "new", &owner))
      lv_dispatch_method(r, r->depth ? &r->frames[r->depth - 1] : NULL,
                         "new", instance, 0, NULL);
    lv_set(r, NULL, "spritenum", instance, lv_num(channel));
    if (behavior->parameters && *behavior->parameters) {
      lv_t parameters = lv_literal(r, behavior->parameters);
      r->roots[DG_SCRATCH_ROOT] = parameters;
      if (lv_type(parameters) != LV_PROPLIST) {
        error(d, "invalid behavior parameters", behavior->parameters);
        r->roots[DG_SCRATCH_ROOT] = (lv_t){0};
        return;
      }
      for (unsigned p = 1; p <= lv_count(r, parameters); p++) {
        const char *key = lv_cstr(r, lv_at(r, parameters, p * 2 - 1));
        lv_set(r, NULL, key, instance, lv_at(r, parameters, p * 2));
      }
      r->roots[DG_SCRATCH_ROOT] = (lv_t){0};
    }
  }
}
static bool seek_now(dg_runtime_t *d, unsigned frame) {
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const bool d5 = dg_p_d5(&d->profile);
  const unsigned sprite_limit = dg_p_sprite_limit(&d->profile);
  const unsigned score_limit = sprite_limit + 5u;
  // Director clamps a go() past either end of the score; it does not fail.
  // Willy's credits movie runs go(the frame + 1) on every click including the
  // one on its last frame, and an authored go(the frame - 1) reaches zero the
  // same way from frame one. Traced, because an internal seek out of range
  // would be a runtime bug rather than an authored edge.
  unsigned last = d->movie->frame_count ? d->movie->frame_count : 1;
  if (!frame || frame > last) {
    if (d->platform.trace) {
      char report[80];
      snprintf(report, sizeof(report), "FRAME_CLAMPED %u of %u %.20s", frame,
               last, d->movie->code->name);
      d->platform.trace(d->context, report);
    }
    frame = frame ? last : 1;
  }
  bool rewind = frame <= d->frame;
  if (frame == d->frame) {
    if (modern) {
      if (d->score[1].tempo || d->score[1].delay)
        d->puppet_tempo = 0;
    } else if (d->score[1].type) {
      d->puppet_tempo = 0;
    }
    schedule_frame(d, d->clock, true);
    return true;
  }
  unsigned first = rewind ? 1 : d->frame + 1;
  bool tempo_command = false;
  unsigned old_tempo = d->tempo;
  if (rewind) {
    reset_score(d);
    if (modern)
      d->score_delay = 0;
    d->tempo = d->movie->tempo ? d->movie->tempo : 30;
  }
  // Resident, not a 3 KB stack array: the frame advance calls into the
  // interpreter (attachments, instances, collection) and a wide frame here
  // moved all of that down the C stack every frame.
  // Zero on entry: the pass clears the entries it set before returning.
  uint16_t *changed = d->seek_changed;
  for (unsigned f = first; f <= frame && f <= d->movie->frame_count; f++) {
    const dg_frame_t *source = &d->movie->frames[f - 1];
    for (unsigned n = 0; n < source->count; n++) {
      const dg_delta_t *delta = &d->movie->deltas[source->first + n];
      unsigned ch = delta->channel;
      if (ch >= score_limit) {
        error(d, "score channel out of range", d->movie->code->name);
        return false;
      }
      // Linked movies contribute their sprites and sound channels. The
      // host supplies script-channel lifecycle, tempo, transitions and palette.
      if (d10 && d->linked_parent && ch < 6 && ch != 3 && ch != 4) continue;
      d->score[ch] = delta->value;
      if (ch == 2 && f == frame && delta->value.member && !d->transition_pending) {
        const dg_member_t *transition = dg_member(d, delta->value.member);
        if (!transition || transition->type != 14 || !transition->transition_present) {
          error(d, "missing converted score transition", d->movie->code->name);
          return false;
        }
        if (!queue_transition(d, transition->transition_type, transition->transition_ms,
                              transition->transition_chunk, transition->transition_area))
          return false;
      }
      if(ch==5 && !d->palette_puppet && !palette_command(d,delta->value.member,true))return false;
      if (ch == 5 && !d->palette_puppet && delta->value.member && delta->value.ink) {
        // Palette animation belongs to an indexed display. A full-screen
        // white/black overlay on a high-color stage invents an effect absent
        // from Director's high-color playback (Using Lingo4, p132).
        if (d->color_depth <= 8) {
          error(d,"indexed palette interpolation is unavailable",d->movie->code->name);
          return false;
        }
        if(d->platform.trace)d->platform.trace(d->context,"PALETTE_TRANSITION_HIGH_COLOR_SKIP");
      }
      unsigned command_tempo;
      if (modern) {
        command_tempo = delta->value.tempo;
        if (ch == 1) {
          // An explicit zero command ends a wait while retaining the cached FPS.
          // INTRO writes FPS12, delay1s, then zero in its first three frames.
          d->score_delay = delta->value.delay;
          if (command_tempo || delta->value.delay)
            tempo_command = true;
        }
      } else {
        command_tempo = delta->value.type;
      }
      if (ch == 1 && command_tempo) {
        if (command_tempo > dg_p_max_tempo(&d->profile)) {
          error(d, "invalid normalized score tempo", d->movie->code->name);
          return false;
        }
        d->tempo = command_tempo;
        tempo_command = true;
      }
      if (ch >= 6) {
        changed[ch - 5] |= delta->mask | DG_TOUCHED;
        if (d85 && (delta->mask & DG_SPAN)) d->seek_span[ch - 5] = (uint16_t)f;
      }
    }
  }
  if (d85 || d10) {
    // Entering a new frame-behavior span delivers beginSprite to the script
    // channel exactly as sprite spans do; the behavior's properties persist on
    // its instance across the span's frames.
    if (extended) {
      // Key the span on the parameter block, not the script member. The castle
      // introduction's twelve narration cues are all one FrameSpeech behavior
      // with a different p_nSpeech each; keying on the member would attach the
      // first cue and then sit silent through the other eleven.
      if (d->score[0].behaviors != d->frame_behaviors ||
          d->score[0].script != d->frame_script_member) {
        d->frame_behaviors = d->score[0].behaviors;
        d->frame_script_member = d->score[0].script;
        attach_behaviors(d, 0, d->score[0].behaviors, d->score[0].behavior_count);
        d->frame_script_begin_pending =
            d->frame_script_member != 0 || d->score[0].behavior_count != 0;
      }
    } else if (d->score[0].script != d->frame_script_member) {
      d->frame_script_member = d->score[0].script;
      d->frame_script_begin_pending = d->frame_script_member != 0;
    }
  }
  if (modern) {
    // What event_channel_changed did for every channel, done once: the quiet
    // bits of every channel clear at each frame, and the mouse hit is stale.
    memset(d->event_quiet, 0, sizeof(d->event_quiet));
    if (dg_p_d7_or_d10(&d->profile))
      d->mouse_hit_valid = false;
  }
  for (unsigned i = 1; i < sprite_limit; i++) {
    // A channel no delta wrote holds the sprite and the score record it held
    // after the last seek; only a rewind, which rewrote the score, or a delta
    // can make them differ. Reading the mask alone keeps the pass off the
    // hundreds of sprite and score lines the frame does not touch.
    if (!rewind && !changed[i]) continue;
    dg_sprite_t *s = &d->sprites[i];
    const dg_spec_t *v = &d->score[i + 5];
    bool span_kept = false;
    if (modern) {
      if (extended) {
        // A span that begins here gets its own instances and its own beginSprite,
        // even where it re-uses the behavior block the last one had: three
        // one-frame sprites carrying the same behavior are three sprites, and the
        // score says so by writing the whole channel record each time.
        bool new_span = changed[i] & DG_SPAN;
        // Director re-creates a channel's instances only when the target frame
        // lies outside the span they belong to. Birthday's login jumps back
        // inside the span of the sprite manager's spare channels, whose
        // beginSprite would empty the name popup the player is typing into.
        // The properties Lingo set on such a sprite stay set, as they do while
        // the span plays forward.
        if (d85 && new_span && d->seek_span[i] == d->span_start[i] && s->value.behaviors == v->behaviors)
          new_span = false, span_kept = rewind;
        if (d85 && (new_span || !v->type || s->value.behaviors != v->behaviors))
          d->span_start[i] = (new_span && v->type) ? d->seek_span[i] : 0;
        if (s->value.behaviors != v->behaviors || (new_span && v->behavior_count)) {
          attach_behaviors(d, i, v->behaviors, v->behavior_count);
          s->value.behaviors = v->behaviors;
          s->value.behavior_count = v->behavior_count;
          d->begin_pending[i] = v->behavior_count > 0;
          if (d->begin_pending[i] && d->begin_cursor > i) d->begin_cursor = i;
        }
      } else if (s->value.script != v->script) {
        lv_t list = lv_list(d->values, 0, NULL, false);
        d->values->roots[DG_BEHAVIOR_ROOT + i] = list;
        if (v->script) {
          lv_t instance = lv_instance(
              d->values, lv_make(LV_SCRIPT, (int32_t)v->script));
          d->values->roots[DG_BEHAVIOR_ROOT + i] = instance;
          lv_set(d->values, NULL, "spritenum", instance, lv_num(i));
          list = lv_list(d->values, 1, &instance, false);
          d->values->roots[DG_BEHAVIOR_ROOT + i] = list;
          d->begin_pending[i] = true;
          if (d->begin_cursor > i)
            d->begin_cursor = i;
        }
      }
    }
    s->value.script = v->script;
    unsigned mask = rewind ? DG_ALL : (changed[i] & DG_ALL);
    // A channel the frame leaves alone has nothing to release or apply;
    // deciding that from the mask alone keeps the pass off the sprite's
    // flag line for the hundreds of channels a frame does not touch.
    if (mask) {
      // D6 releases automatic control when the score writes that property,
      // including dimensions when it writes the cast. Whole-sprite puppets
      // stay.
      unsigned release = mask | ((mask & DG_MEMBER) ? DG_SIZE : 0) |
                         ((mask & DG_THICKNESS)
                              ? (DG_AUTO_FLIP_H | DG_AUTO_FLIP_V)
                              : 0);
      if (!s->puppet && !span_kept)
        s->auto_mask &= ~release;
      mask &= ~s->auto_mask;
      if (!s->puppet && mask) {
        apply(d, s, v, mask);
        if (d10 && (mask & DG_MEMBER))
          set_member(s, d10_swap_member(d, s->value.member));
        if (d5)
          d5_media_init(d,s);
        dg_sprite_changed(d, i);
      }
    }
    // A score can replace a behavior while puppet control suppresses visual
    // deltas, so the behavior-root change also refreshes event eligibility.
    if (modern)
      event_channel_changed(d, i);
  }
  // Clear the masks the deltas set (a walk over the same few records) rather
  // than the whole table every frame.
  for (unsigned f = first; f <= frame && f <= d->movie->frame_count; f++) {
    const dg_frame_t *source = &d->movie->frames[f - 1];
    for (unsigned n = 0; n < source->count; n++) {
      unsigned ch = d->movie->deltas[source->first + n].channel;
      if (ch >= 6) changed[ch - 5] = 0;
    }
  }
  d->frame = frame;
  d->frame_tick = d->ticks;
  d->frame_serial++;
  if (d10) {
    if (d->linked_parent) d->linked_frame_serial = d->linked_parent->frame_serial;
    dg_flash_sync(d);
  }
  if (tempo_command || old_tempo != d->tempo)
    d->puppet_tempo = 0;
  schedule_frame(d, d->clock, true);
  if (d5) {
    d5_score_sounds(d);
  } else if (d10) {
    d10_score_sounds(d);
  } else {
    for (unsigned ch = 0; ch < 2; ch++) {
      if (d->sound_puppet[ch])
        continue;
      uint32_t id = d->score[ch ? 3 : 4].member;
      if (id != d->sounds[ch]) {
        const dg_member_t *m = dg_member(d, id);
        if (m && m->type != 6) {
          error(d, "score sound missing", d->movie->code->name);
          return false;
        }
        if (id && !m && d->platform.trace)
          d->platform.trace(d->context, "SCORE_SOUND_EMPTY");
        d->sounds[ch] = id;
        d->sound_serial[ch]++;
        play_member(d, ch, m);
      }
    }
  }
  return !d->values->failed;
}
bool dg_seek(dg_runtime_t *d, unsigned frame) {
  if (dg_p_extended(&d->profile) && d6_queue_cleanup(d, frame, false, false, false))
    return !d->values->failed;
  return seek_now(d, frame);
}
static bool event_with_mask(dg_runtime_t *, const char *, unsigned, unsigned);
enum {
  EVENT_PREPARE = 1u << 0, EVENT_ENTER = 1u << 1, EVENT_EXIT = 1u << 2,
  EVENT_BEGIN = 1u << 3, EVENT_DOWN = 1u << 4, EVENT_UP = 1u << 5
};
static unsigned standard_event(const char *event) {
  static const char *const names[] = {"prepareframe", "enterframe", "exitframe",
                                     "beginsprite", "mousedown", "mouseup"};
  for (unsigned i = 0; i < sizeof(names) / sizeof(names[0]); i++)
    if (eq(event, names[i]))
      return 1u << i;
  return 0;
}
// `quiet`, when given, is a bitmap of channels to pass over as though they
// held no member at all.
static unsigned next_event_channel(const dg_runtime_t *d, unsigned cursor,
                                   const uint32_t *quiet) {
  unsigned limit = dg_p_sprite_limit(&d->profile);
  if (cursor >= limit)
    return limit;
  unsigned word = cursor >> 5;
  uint32_t bit = UINT32_C(1) << (cursor & 31);
  uint32_t active = d->event_channels[word] & ~(quiet ? quiet[word] : 0u);
  if (active & bit)
    return cursor;
  active &= ~(bit - 1);
  while (!active && ++word < (limit + 31) / 32)
    active = d->event_channels[word] & ~(quiet ? quiet[word] : 0u);
  unsigned next = limit;
  if (active) {
    next = word * 32 + (unsigned)__builtin_ctz(active);
    if (next > limit) next = limit;
  }
  return next;
}
static void skip_empty_events(dg_runtime_t *d, unsigned *guard,
                              const uint32_t *quiet) {
  // Inspect live values: a preceding handler can assign a later sprite's
  // member or behavior list during the same phase. Non-VOID empty lists still
  // take the established sprite_event path (including currentSpriteNum).
  // Charge every skipped channel against the original dispatch bound, so this
  // optimization cannot change how much source code runs in a service tick.
  // The outer loop also drains one pending beginSprite at a time. Let it keep
  // doing so until that queue is exhausted, even when a begin handler is absent.
  if (d->begin_cursor < dg_p_sprite_limit(&d->profile))
    return;
  unsigned skipped =
      next_event_channel(d, d->event_cursor, quiet) - d->event_cursor;
  if (skipped > 4096 - *guard)
    skipped = 4096 - *guard;
  d->event_cursor += skipped;
  *guard += skipped;
}
// Which event_quiet row a standard frame event's bit selects. Only the three
// frame events are indexed; every caller passes one of them, and the write
// side tests the mask before recording so a mouse event can never land here.
static unsigned quiet_row(unsigned mask) {
  return mask == EVENT_PREPARE ? 0u : mask == EVENT_ENTER ? 1u : 2u;
}
// The member whose cast script answers a sprite's events. A script member
// placed in a sprite channel has no cast script: its handlers run only as a
// behavior or a frame script (Löwenzahn 6's AUSSEN parks a "stopOnly" frame
// script in a sprite channel, and its exitFrame held the score on frame 1).
static unsigned sprite_member_script(dg_runtime_t *d, unsigned channel) {
  unsigned member = d->sprites[channel].value.member;
  if (dg_p_d85(&d->profile)) {
    const dg_member_t *m = member ? dg_member(d, member) : NULL;
    if (m && m->type == 11) return 0;
  }
  return member;
}
bool dg_sprite_event(dg_runtime_t *d, const char *event, unsigned channel,
                     unsigned mask) {
  if (dg_p_d10(&d->profile) && d->linked_parent && !(d->linked_flags & 16)) return false;
  if (!channel || channel >= dg_p_sprite_limit(&d->profile))
    return false;
  lv_t list = d->values->roots[DG_BEHAVIOR_ROOT + channel];
  if (lv_type(list) == LV_VOID) {
    unsigned member = sprite_member_script(d, channel);
    bool started = member && event_with_mask(d, event, member, mask);
    if (!started && (mask & (EVENT_PREPARE | EVENT_ENTER | EVENT_EXIT)))
      d->event_quiet[quiet_row(mask)][channel >> 5] |=
          UINT32_C(1) << (channel & 31);
    return started;
  }
  d->current_event_sprite = channel;
#ifdef DIRECTOR64_DEBUG_EVENTS
  if (!strcmp(event, "mouseup") || !strcmp(event, "mousedown"))
    fprintf(stderr, "DBG sprite_event %s ch=%u count=%u\n", event, channel,
            lv_count(d->values, list));
#endif
  // The recovered score binds at most one behavior per sprite. Runtime lists
  // may also be assigned by Lingo, so resolve each receiver without storing
  // an overlay address in persistent state.
  for (unsigned i = 1; i <= lv_count(d->values, list); i++) {
    lv_t instance = lv_at(d->values, list, i);
    if (lv_start_method(d->values, instance, event, 0, NULL)) {
#ifdef DIRECTOR64_DEBUG_EVENTS
      if (!strcmp(event, "mouseup") || !strcmp(event, "mousedown"))
        fprintf(stderr, "DBG started %s ch=%u i=%u\n", event, channel, i);
#endif
      if (dg_p_extended(&d->profile)) {
        d->behavior_channel = channel;
        d->behavior_cursor = i + 1;
        snprintf(d->behavior_event, sizeof(d->behavior_event), "%s", event);
      }
      return true;
    }
  }
  // A channel whose behaviors and member all decline the event is silent for
  // it until one of them changes, exactly as a channel with no behaviors at
  // all is. Willy's workshop carries a behavior on most of its sprites and
  // almost none of them handle a frame event, so this was a hundred method
  // resolutions a tick that could only fail. event_channel_changed clears the
  // bit on a member, behavior-list or scriptInstanceList change, and nothing
  // in the corpus mutates that list in place.
  unsigned member = sprite_member_script(d, channel);
  bool started = member && event_with_mask(d, event, member, mask);
  if (!started && (mask & (EVENT_PREPARE | EVENT_ENTER | EVENT_EXIT)))
    d->event_quiet[quiet_row(mask)][channel >> 5] |=
        UINT32_C(1) << (channel & 31);
  return started;
}
// Dispatch one phase's channels until one of them starts a handler. A
// sprite_event that starts nothing leaves the runtime exactly as it found
// it, so going back around the service loop between channels only re-runs
// its checks — and a station frame visits two hundred and forty channels
// across its three phases, almost none of which own a handler. The guard is
// still charged per channel, so a tick dispatches exactly as much source
// code as it did before. Returns true when the caller must return to the
// service loop: a handler is running, or a script error needs recovering.
static bool dispatch_phase(dg_runtime_t *d, const char *event, unsigned mask,
                           unsigned *guard) {
  unsigned limit = dg_p_sprite_limit(&d->profile);
  const uint32_t *quiet = d->event_quiet[quiet_row(mask)];
  for (;;) {
    skip_empty_events(d, guard, quiet);
    if (*guard >= 4096 || d->event_cursor >= limit)
      return false;
    unsigned channel = d->event_cursor++;
    if (sprite_event(d, event, channel, mask) || d->values->failed)
      return true;
    if (++*guard >= 4096)
      return false;
    // While beginSprites are still queued the outer loop drains one between
    // channels, and their slots precede the next pending begin and a later
    // prepare. Batching past that would reorder the two, so this only runs
    // ahead once the queue is empty — which is every frame of ordinary play.
    if (d->begin_cursor < limit)
      return false;
  }
}
// The script channel's frame events. Its behaviors receive them on their
// instances, where the score's authored properties live, and the frame script
// member is the fallback — the same order sprite_event uses for a sprite and
// its member.
static bool frame_event(dg_runtime_t *d, const char *event, unsigned member,
                        unsigned mask) {
  if (dg_p_d10(&d->profile) && d->linked_parent) return false;
  if (dg_p_extended(&d->profile)) {
    lv_runtime_t *r = d->values;
    lv_t list = r->roots[DG_BEHAVIOR_ROOT];
    if (lv_type(list) != LV_VOID) {
      d->current_event_sprite = 0;
      for (unsigned i = 1; i <= lv_count(r, list); i++) {
        if (!lv_start_method(r, lv_at(r, list, i), event, 0, NULL))
          continue;
        // Resume at the next behavior once this one finishes. The frame channel
        // is channel zero, so the cursor rather than the channel says whether a
        // list is mid-dispatch.
        d->behavior_channel = 0;
        d->behavior_cursor = (uint16_t)(i + 1);
        snprintf(d->behavior_event, sizeof(d->behavior_event), "%s", event);
        return true;
      }
    }
  }
  return event_with_mask(d, event, member, mask);
}
// Deliver at most one due cue point, at the scope chain cuePassed uses: the
// frame's behaviors, then the frame script, then the loaded movie scripts.
// Returns true when a handler started and the service loop must run it.
static bool cue_dispatch(dg_runtime_t *d) {
  if (!d->platform.sound_position)
    return false;
  lv_runtime_t *r = d->values;
  unsigned sound_max = dg_p_sound_channels(&d->profile);
  for (unsigned ch = 0; ch < sound_max; ch++) {
    if (d->cue_state[ch].serial != d->sound_serial[ch]) {
      d->cue_state[ch].serial = d->sound_serial[ch];
      d->cue_state[ch].member = dg_member(d, d->sounds[ch]);
      d->cue_state[ch].next = 0;
    }
    const dg_member_t *m = d->cue_state[ch].member;
    if (!m || d->cue_state[ch].next >= m->cue_count)
      continue;
    const dg_cue_t *cue = &m->cues[d->cue_state[ch].next];
    if (d->cue_state[ch].polled != d->ticks) {
      d->cue_state[ch].polled = d->ticks;
      d->cue_state[ch].position = d->platform.sound_position(d->context, ch);
    }
    if (d->cue_state[ch].position < cue->milliseconds)
      continue;
    // Charge the cue as delivered before dispatching: a handler that stops
    // the channel or plays another sound reruns this from the new serial,
    // and one that does neither must not see the same cue again.
    d->cue_state[ch].next++;
    // Director names the channel so a generic handler can recover it from
    // the symbol's text; Willy's read the last character of exactly that.
    char channel_name[16];
    snprintf(channel_name, sizeof(channel_name), "sound%u", ch + 1);
    lv_t args[3] = {lv_text(r, channel_name, true), lv_num(d->cue_state[ch].next),
                    lv_text(r, cue->name, false)};
    // The name outlives several dispatch attempts, each of which may collect.
    r->roots[DG_SCRATCH_ROOT] = args[2];
    bool started = false;
    lv_t list = r->roots[DG_BEHAVIOR_ROOT];
    if (lv_type(list) != LV_VOID)
      for (unsigned i = 1; i <= lv_count(r, list) && !started; i++)
        started = lv_start_method(r, lv_at(r, list, i), "cuepassed", 3, args);
    unsigned member = d->score[0].script;
    const dg_movie_t *frame_movie = started ? NULL : dg_loaded(d, DG_ID_FILE(member));
    unsigned cast = DG_ID_CAST(member);
    if (frame_movie && cast && cast <= frame_movie->cast_count)
      started = lv_start_cast_args(r, frame_movie->code, "cuepassed",
                                   member & 65535,
                                   frame_movie->casts[cast - 1].name, 3, args);
    for (unsigned i = 0; i < d->loaded_count && !started; i++)
      started = lv_start(r, d->loaded[i]->code, "cuepassed", 0, 3, args);
    r->roots[DG_SCRATCH_ROOT] = (lv_t){0};
    if (started || r->failed)
      return true;
  }
  return false;
}
static bool event_with_mask(dg_runtime_t *d, const char *event, unsigned member,
                             unsigned bit) {
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  if (d10 && d->linked_parent && (!member || !(d->linked_flags & 16))) return false;
  if (!member) {
    if (lv_start(d->values, d->movie->code, event, 0, 0, NULL))
      return true;
    if (modern) {
      for (unsigned i = 1; i < d->loaded_count; i++) {
        // Controller-window code and its cast archives stay resident for
        // explicit calls, never for another movie's event broadcast.
        if (d10 && d10_window_only(d, d->loaded[i]))
          continue;
        if (lv_start(d->values, d->loaded[i]->code, event, 0, 0, NULL))
          return true;
      }
    }
    return false;
  }
  unsigned slot = (member * UINT32_C(0x9e3779b1)) >> 23;
  if (modern && bit && d->event_misses[slot].member == member &&
      (d->event_misses[slot].missing & bit))
    return false;
  const dg_movie_t *movie = dg_loaded(d, DG_ID_FILE(member));
  if (!movie)
    return false;
  unsigned cast = DG_ID_CAST(member);
  if (!cast || cast > movie->cast_count)
    return false;
  bool started = lv_start_cast(d->values, movie->code, event, member & 65535,
                               movie->casts[cast - 1].name);
  if (modern && bit && !started) {
    if (d->event_misses[slot].member != member) {
      d->event_misses[slot].member = member;
      d->event_misses[slot].missing = 0;
    }
    d->event_misses[slot].missing |= bit;
  }
  return started;
}
bool dg_event(dg_runtime_t *d, const char *event, unsigned member) {
  return event_with_mask(d, event, member,
                         dg_p_modern(&d->profile) ? standard_event(event) : 0);
}
// Continue input events after native handlers yield, preserving their source
// ordering. Hover runs with the current button state before mouseUp activation.
static bool d6_input(dg_runtime_t *d) {
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  if (d10) {
    if(d->input_stage==19) {
      d->input_stage=20;
      if(d->key_dispatch_down && *d->key_down_script && dg_event(d,d->key_down_script,0))return true;
    }
    // Preserve the keyboard hierarchy across yielding handlers, just as for
    // text input. Linked movies can receive keys in editable sprite scripts
    // even though their frame and movie scripts are disabled.
    const char *key_event = d->key_dispatch_down ? "keydown" : "keyup";
    if (d->input_stage == 20) {
      d->input_stage = 21;
      d->pass_event = false;
      if (dg_text_editable(d, d->input_channel) &&
          sprite_event(d, key_event, d->input_channel, 0)) return true;
      d->pass_event = true;
    }
    if (d->input_stage == 21) {
      d->input_stage = 22;
      if (d->pass_event) {
        d->pass_event = false;
        if (frame_event(d, key_event, d->score[0].script, 0)) return true;
        d->pass_event = true;
      }
    }
    if (d->input_stage == 22) {
      d->input_stage = 0;
      if (d->pass_event && dg_event(d, key_event, 0)) return true;
    }
  }
  if (d->input_stage == 10) {
    d->input_stage = 11;
    d->pass_event = false;
    if (sprite_event(d, "keydown", d->text_sprite, 0)) return true;
    d->pass_event = true;
  }
  if (d->input_stage == 11) {
    d->input_stage = 12;
    if (d85)
      d->text_passed = d->pass_event;
    if (d->pass_event && dg_event(d, "keydown", 0)) return true;
  }
  // The field takes the key only when its sprite's keyDown handlers passed
  // it on: Birthday's name popup types the letter itself and does not pass,
  // and the name came out doubled ("LLeeaa"); Ghosts' passes the letters
  // its name allows.
  if (d85 && d->input_stage == 12 && d->text_passed) {
    const dg_member_t *m = dg_member(d, d->sprites[d->text_sprite].value.member);
    char text[21];
    snprintf(text, sizeof(text), "%s", d6_text(d, m));
    unsigned length = (unsigned)strlen(text);
    // The closing backspace (code 51) only tells the game typing ended.
    if (d->text_key != 8 && length < 20) {
      text[length++] = (char)d->text_key;
      text[length] = 0;
      if(!text_box_accepts_key(d,m->id,text)){text[--length]=0;d->text_passed=false;return !d->values->failed;}
    }
    set(d->values, "text", lv_make(LV_MEMBER, (int32_t)m->id), lv_text(d->values, text, false));
    d->sel_start = d->sel_end = length;
    d->text_passed = false;
  }
  if (d->input_stage == 12) {
    d->input_stage = 13;
    if (event_with_mask(d, "idle", d->score[0].script, 0)) return true;
  }
  if (d->input_stage == 13) {
    d->input_stage = 0;
    if (!d->text_replacement[d->text_index]) d->text_pending = false;
  }
  if (!d->input_stage && d->text_pending) {
    const dg_member_t *m=dg_member(d,d->sprites[d->text_sprite].value.member);
    if (!m || !dg_text_editable(d, d->text_sprite)) {
      d->text_pending = d->text_reset = false;
      if (d->platform.trace) d->platform.trace(d->context, "TEXT_TARGET_DISAPPEARED");
      return true;
    }
    if (d->text_reset) {
      set(d->values,"text",lv_make(LV_MEMBER, (int32_t)m->id),lv_text(d->values,"",false));
      d->sel_start = d->sel_end = 0;
      d->text_reset = false;
    }
    char text[21];snprintf(text,sizeof(text),"%s",d6_text(d,m));
    unsigned length=(unsigned)strlen(text);
    d->text_key=(unsigned char)d->text_replacement[d->text_index];
    bool apply_text = !d85;
    if (d->text_key) {
      if (!d85 && length<20) {
        text[length++]=(char)d->text_key;text[length]=0;
        if(!text_box_accepts_key(d,m->id,text)){text[--length]=0;apply_text=false;}
      }
      d->text_index++;
      d->text_key_code=0;
    } else {d->text_key=8;d->text_key_code=51;}
    if (apply_text)
      set(d->values,"text",lv_make(LV_MEMBER, (int32_t)m->id),lv_text(d->values,text,false));
    d->sel_start=d->sel_end=length;
    d->input_stage = 10;
    if (*d->key_down_script && dg_event(d, d->key_down_script, 0)) return true;
    return true;
  }
  if (d->input_stage == 1) {
    d->input_stage = 0;
    if (sprite_event(d, "mouseenter", d->input_channel, 0)) return true;
  }
  // Hover transitions sample once per tick, like Director's per-frame
  // rollover. Every dispatched handler invalidates the cached hit, and
  // re-scanning the score between each queued event starves the 60 Hz
  // service budget.
  if (d->hover_tick == d->ticks) return false;
  d->hover_tick = d->ticks;
  unsigned hit = dg_mouse_hit(d, d->mouse_x, d->mouse_y);
  if (!d->input_stage && hit != d->hover_sprite) {
    unsigned old = d->hover_sprite;
    d->hover_sprite = d->input_channel = hit;
    d->input_stage = 1;
    if (sprite_event(d, "mouseleave", old, 0)) return true;
    return true;
  }
  return false;
}
static bool d6_idle(dg_runtime_t *d) {
  if (d->input_stage == 2) {
    d->input_stage = 3;
    d->pass_event = false;
    if (event_with_mask(d, "idle", d->score[0].script, 0)) d->idle_handled = true;
    else d->pass_event = true;
    return true;
  }
  if (d->input_stage == 3) {
    d->input_stage = 0;
    bool handled=d->pass_event && dg_event(d, "idle", 0);
    d->idle_handled |= handled;
    return handled;
  }
  // Director sends idle while the playhead waits. A score more than a tick
  // overdue skips it: the Findus 8.5 IdleObjekt sweep outlasts a service
  // tick, and dispatching it every tick starved the hub on frame 56.
  if (dg_p_d10(&d->profile) && !d->input_stage && d->clock >= d->frame_deadline + 1000000u)
    return false;
  bool due = d->idle_tick != d->ticks;
  if (dg_p_d10(&d->profile)) {
    due = !d->idle_started || (d->idle_handler_period > 0 ?
        (uint32_t)(d->ticks - d->idle_tick) >= (uint32_t)d->idle_handler_period :
        d->idle_tick != d->ticks);
  }
  if (!d->input_stage && due) {
    d->idle_tick = d->ticks;
    d->idle_started = true;
    d->idle_handled = false;
    d->input_stage = 2;
    if (sprite_event(d, "mousewithin", d->hover_sprite, 0)) {
      d->idle_handled=true;
      return true;
    }
    return true;
  }
  return false;
}
void dg_stop_sounds(dg_runtime_t *d) {
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  unsigned sound_max = dg_p_sound_channels(&d->profile);
  for (unsigned ch = 0; ch < sound_max; ch++) {
    if (modern)
      cancel_fade(d, ch);
    if (d->sounds[ch] || d->sound_puppet[ch]) {
      if (d10) {
        dg_runtime_t *owner = sound_host(d)->linked_sound_owner[ch];
        if (!owner || owner == d) play_member(d, ch, NULL);
      } else {
        play_member(d, ch, NULL);
      }
      d->sound_serial[ch]++;
    }
    d->sounds[ch] = 0;
    d->sound_puppet[ch] = false;
    if (d85) {
      d->sound_chain[ch] = false;
      d->sound_queue_count[ch] = 0;
    }
  }
}
bool dg_enter(dg_runtime_t *d, const dg_movie_t *movie, unsigned frame,
              const dg_movie_t *const *shared, unsigned count) {
  if (d->values->depth || count + 1 > DG_FILES || count > LV_SHARED || !movie) {
    error(d, "invalid scene transition", "state");
    return false;
  }
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const bool d5 = dg_p_d5(&d->profile);
  if (d10) {
    d->tell_depth=0;d->tell_window=false;
  }
  if (d5 && d->window_open) {
    dg_runtime_t *stage=malloc(sizeof(*stage));
    if(!stage){error(d,"movie window memory","allocation");return false;}
    *stage=*d;stage->window_open=false;stage->next_movie[0]=0;
    stage->native_dialog=false;
    d->values->roots[LV_ROOTS-1]=lv_list(d->values,LV_ROOTS,d->values->roots,false);
    if(d->values->failed){free(stage);return false;}
    d->suspended_stage=stage;d->window_open=false;d->native_dialog=true;
    d->source_paused=false;
    d->values->roots[DG_BEHAVIOR_ROOT+DG_SPRITES]=lv_list(d->values,0,NULL,false);
  }
  if (d10) {
    linked_reset(d);
    dg_flash_dispose(d);
  }
  dg_stop_sounds(d);
  d->movie = movie;
  d->transition_active = false;
  d->palette_active = d->palette_puppet = false;
  d->cursor = (dg_cursor_t){0}; // A new Score starts with its default arrow.
  if (modern && *d->next_movie_label) {
    frame=frame_number(d,lv_text(d->values,d->next_movie_label,false));
    d->next_movie_label[0]=0;
    // An unknown label is a recovered script alert; play the movie from 1.
    if(d->values->failed)recover_script_error(d);
    if(!frame)frame=1;
  }
  d->values->current = movie->code;
  if (extended) {
    d->behavior_channel = d->behavior_cursor = 0;
    d->cleanup_active = d->ending_sprites = d->beginning_sprites = d->movie_ready = d->quit_requested = false;
    // Cue state holds a member out of the score being left behind.
    memset(d->cue_state, 0, sizeof(d->cue_state));
  }
  d->loaded[0] = movie;
  d->loaded_count = 1;
  memset(d->member_cache_id, 0, sizeof(d->member_cache_id));
  d->values->shared_count = 0;
  // Cached handler addresses belong to the just-unloaded native overlays.
  memset(d->values->call_cache, 0, sizeof(d->values->call_cache));
  d->values->call_generation++;
  d->values->name_id_for = NULL; // pooled names may now belong to another overlay
  d->values->symbol_for = NULL;
  memset(d->mouse_memo, 0, sizeof(d->mouse_memo));
  if (modern) {
    memset(d->event_misses, 0, sizeof(d->event_misses));
    memset(d->event_channels, 0, sizeof(d->event_channels));
    memset(d->event_quiet, 0, sizeof(d->event_quiet));
    memset(d->film_member, 0, sizeof(d->film_member));
    if (d10) {
      memset(d->linked_channels, 0, sizeof(d->linked_channels));
      memset(d->flash_direct_channels, 0, sizeof(d->flash_direct_channels));
      dg_films_dispose(d);
      d->film_child_count = 0;
    }
    memset(d->film_loop_channel, 0, sizeof(d->film_loop_channel));
    memset(d->film_channels, 0, sizeof(d->film_channels));
    memset(d->film_loop_member, 0, sizeof(d->film_loop_member));
  }
  memset(d->seek_changed, 0, sizeof(d->seek_changed));
  if (d85)
    memset(d->span_start, 0, sizeof(d->span_start));
  for (unsigned i = 0; i < count; i++) {
    d->loaded[d->loaded_count++] = shared[i];
    d->values->shared[d->values->shared_count++] = shared[i]->code;
  }
  if (d10) {
    // The controller window's code survives every stage movie change.
    d10_window_share(d);
    // Flash object bags belong to the departing movie's sprites.
    for (unsigned i = 0; i < d->flash_object_count; i++)
      d->values->roots[DG_FLASH_ROOT + i] = (lv_t){0};
    d->flash_object_count = 0;
  }
  if (extended)
    d6_restore_casts(d);
  reset_score(d);
  memset(d->sprites, 0, sizeof(d->sprites));
  memset(d->staged, 0, sizeof(d->staged));
  memset(d->stage_dirty, 0, sizeof(d->stage_dirty));
  d->stage_count = 0;
  d->trail_count = 0;
  d->order_serial++;
  unsigned sprite_limit = dg_p_sprite_limit(&d->profile);
  bool d7_up = dg_p_d7_up(&d->profile);
  for (unsigned i = 1; i < sprite_limit; i++) {
    d->sprites[i].visible = true;
    if (modern) {
      d->sprites[i].value.loc_z = i;
      d->begin_pending[i] = false;
      d->values->roots[DG_BEHAVIOR_ROOT + i] = (lv_t){0};
    }
    if (d7_up) {
      d->sprites[i].value.fore = 255;
      d->sprites[i].value.back_rgb = 0xffffffu;
    }
    d->sprites[i].value.blend = 100;
    dg_sprite_changed(d, i);
  }
  if (modern) {
    d->stage_color = movie->stage_color;
    d->score_delay = 0;
    d->begin_cursor = 1;
    d->hover_sprite = 0;
  }
  if (d85 || d10) {
    // The script channel starts each movie unattached, so its first span
    // reattaches even where the new movie reuses the old one's frame script.
    d->frame_script_member = 0;
    d->frame_script_begin_pending = false;
    if (extended) {
      d->frame_behaviors = NULL;
      d->values->roots[DG_BEHAVIOR_ROOT] = (lv_t){0};
    }
  }
  if (d10) {
    d->linked_focus = 0;
    memset(d->film_sound_sprite, 0, sizeof(d->film_sound_sprite));
    memset(d->film_sound_pose, 0, sizeof(d->film_sound_pose));
    memset(d->film_sound_instance, 0, sizeof(d->film_sound_instance));
  }
  d->frame = 0;
  d->next_frame = 0;
  d->phase = 0;
  d->event_cursor = 0;
  d->puppet_tempo = 0;
  d->tempo = movie->tempo ? movie->tempo : 30;
  d->next_movie[0] = 0;
  d->mouse_up_script[0] = 0;
  if (extended) {
    d->mouse_down_script[0] = d->key_down_script[0] = d->key_up_script[0] = 0;
    d->mouse_down_dispatch = false;
    d->text_pending = false;
    d->input_stage = d->text_sprite = 0;
    if (d10) {
      d->keyboard_focus = 0;
      d->key_dispatch_down = false;
    }
    d->sel_start = d->sel_end = 0;
    d->idle_tick = UINT32_MAX;
    d->idle_started = d->idle_handled = false;
    memset(d->sprite_editable, 0, sizeof(d->sprite_editable));
  }
  if (d5) {
    d->mouse_down_script[0] = 0;
    d->input_event = d->rollover_sprite = 0;
    d->stopped_movie = false;
  }
  d->resume_tick = d->ticks;
  if (!extended) {
    d->field_count = 0;
    if (modern) {
      memset(d->field_fonts, 0, sizeof(d->field_fonts));
      memset(d->field_text_changed, 0, sizeof(d->field_text_changed));
      d->text_format_count=0;
      memset(d->field_font_changed, 0, sizeof(d->field_font_changed));
      memset(d->field_face_changed, 0, sizeof(d->field_face_changed));
      memset(d->field_size_changed, 0, sizeof(d->field_size_changed));
    }
  }
  d->click_on = 0;
  d->drag_sprite = 0;
  // A controller press activating a route must not also activate the
  // destination under the same pointer while its button is still held.
  d->await_release = d->mouse_down;
  d->mouse_down = false;
  d->mouse_pressed = d->mouse_released = d->mouse_up_dispatch = false;
  if (!extended) {
    for (unsigned i = DG_FIELD_TEXT_ROOT; i < DG_FIELD_COLOR_ROOT + DG_FIELDS;
         i++)
      d->values->roots[i] = (lv_t){0};
  }
  if (!dg_seek(d, frame ? frame : 1))
    return false;
  if (modern) {
    d->start_movie_pending = true;
    dg_event(d, "preparemovie", 0);
  } else {
    dg_event(d, "startmovie", 0);
  }
  return true;
}
bool dg_edit_text(dg_runtime_t *d, unsigned channel, const char *text) {
  if (dg_p_d10(&d->profile) && (channel&DG_WINDOW_SPRITE)) {
    if(!d->window_visible || !d->window_runtime)return false;
    dg_runtime_t *child=dg_window_begin(d);if(!child)return false;
    bool ok=dg_edit_text(child,channel&~DG_WINDOW_SPRITE,text);
    dg_window_end(d);if(ok)d->window_focus=true;
    return ok;
  }
  if (!channel || channel >= dg_p_sprite_limit(&d->profile) || strlen(text) > 20) return false;
  const dg_member_t *m = dg_member(d, d->sprites[channel].value.member);
  if (!dg_text_editable(d, channel) || d->text_pending) return false;
  for (const unsigned char *p = (const unsigned char *)text; *p; p++) {
    // The on-screen keyboard types windows-1252 German letters into names
    // and spelling answers.
    if (dg_p_d10(&d->profile) &&
        (*p == 0xC4 || *p == 0xD6 || *p == 0xDC || *p == 0xDF ||
         *p == 0xE4 || *p == 0xF6 || *p == 0xFC))
      continue;
    if (*p < 32 || *p > 126 || *p == '"') return false;
  }
  const char *before = lv_cstr(d->values, get(d->values, "text", lv_make(LV_MEMBER, (int32_t)m->id)));
  if (strcmp(before, text)) {
    // Replace the selection one character at a time through keyDown and idle,
    // so original length checks see exactly the same edits as desktop typing.
    snprintf(d->text_replacement,sizeof(d->text_replacement),"%s",text);
    d->text_index=0;
    d->text_sprite=channel;
    d->text_pending=true;
    // Commit at the next input service boundary. A suspended animation
    // handler must not make an otherwise editable popup impossible to type in.
    d->text_reset=true;
  }
  return !d->values->failed;
}
void dg_dispatch_begin_sprite(dg_runtime_t *d, unsigned channel) {
  lv_runtime_t *r = d->values;
  if (!channel || channel >= dg_p_sprite_limit(&d->profile) ||
      !d->begin_pending[channel] || r->failed)
    return;
  d->begin_pending[channel] = false;
  lv_t list = r->roots[DG_BEHAVIOR_ROOT + channel];
  unsigned previous = d->current_event_sprite;
  bool prev_begin = d->beginning_sprites;
  d->current_event_sprite = channel;
  d->beginning_sprites = true;
  for (unsigned n = 1; n <= lv_count(r, list) && !r->failed; n++) {
    lv_t instance = lv_at(r, list, n);
    lv_t script = lv_get(r, NULL, "script", instance);
    const lv_movie_t *owner = NULL;
    // Dispatch keeps collection running across the begin fan-out.
    if (resolve_script(r, script, "beginsprite", &owner))
      lv_dispatch_method(r, r->depth ? &r->frames[r->depth - 1] : NULL,
                         "beginsprite", instance, 0, NULL);
  }
  d->beginning_sprites = prev_begin;
  d->current_event_sprite = previous;
}
static void dispatch_frame_begin_sprite(dg_runtime_t *d) {
  lv_runtime_t *r = d->values;
  if (!d->frame_script_begin_pending || r->failed)
    return;
  lv_t list = r->roots[DG_BEHAVIOR_ROOT];
  if (lv_type(list) != LV_LIST || !lv_count(r, list))
    return;
  d->frame_script_begin_pending = false;
  unsigned previous = d->current_event_sprite;
  bool prev_begin = d->beginning_sprites;
  d->current_event_sprite = 0;
  d->beginning_sprites = true;
  for (unsigned n = 1; n <= lv_count(r, list) && !r->failed; n++) {
    lv_t instance = lv_at(r, list, n);
    lv_t script = lv_get(r, NULL, "script", instance);
    const lv_movie_t *owner = NULL;
    // Dispatch keeps collection running across the begin fan-out.
    if (resolve_script(r, script, "beginsprite", &owner))
      lv_dispatch_method(r, r->depth ? &r->frames[r->depth - 1] : NULL,
                         "beginsprite", instance, 0, NULL);
  }
  d->beginning_sprites = prev_begin;
  d->current_event_sprite = previous;
}

bool dg_tick(dg_runtime_t *d, int x, int y, bool down, unsigned budget) {
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const bool d5 = dg_p_d5(&d->profile);
  // Modal host I/O owns the interpreter continuation. A bulk replay may ask
  // for more ticks before the host polls it; these must not age game timers.
  if (dg_user_request()) return !d->values->failed;
  // Any change to a sprite between ticks reports through dg_sprite_changed;
  // a tick boundary refreshes the draw order regardless.
  d->order_serial++;
  if (dg_p_d7_or_d10(&d->profile))
    d->mouse_hit_valid = false;
  if (d5 && d->native_dialog) { x -= 112; y -= 100; }
  d->ticks++;
  if (d10)
    window_pointer(d, &x, &y, &down);
  if (d5)
    d5_media_tick(d);
  if (d10)
    d10_video_tick(d);
  if (modern) {
    unsigned sound_max = dg_p_sound_channels(&d->profile);
    for (unsigned ch = 0; ch < sound_max; ch++)
      if (d->fade_duration[ch]) {
        uint32_t elapsed = d->ticks - d->fade_start[ch],
                 duration = d->fade_duration[ch];
        d->channel_volume[ch] =
            elapsed >= duration
                ? d->fade_target[ch]
                : ((uint64_t)d->fade_volume[ch] * (duration - elapsed) +
                   (uint64_t)d->fade_target[ch] * elapsed) / duration;
        if (elapsed >= duration && !d->fade_restore[ch]) d->fade_duration[ch] = 0;
      }
  }
  d->clock += 1000000;
  d->mouse_x = x;
  d->mouse_y = y;
  if (d->await_release) {
    if (!down)
      d->await_release = false;
    down = false;
  }
  if (d5 && d->native_dialog && down && (x<0 || y<0 || x>=416 || y>=240)) {
    int global=lv_global_id(d->values,"gcontrol");
    if(!d->values->depth && global>=0)
      lv_start_method(d->values,d->values->globals[global],"miawzu",0,NULL);
    down=false;
  }
  if(d->transition_active) {
    // Presentation consumes its skip click without dragging or dispatching it
    // to the destination sprites. Audio/video clocks above continue normally.
    d->mouse_pressed=down && !d->mouse_down;
    d->mouse_down=down;
    d->mouse_released=d->mouse_up_dispatch=false;
    if(d->mouse_pressed)d->await_release=true;
    return dg_service(d,budget);
  }
  bool pressed = down && !d->mouse_down;
  if (pressed) {
    d->click_x = x;
    d->click_y = y;
  }
  if (d10) {
    dg_flash_pointer(d,x,y,down);
    if (pressed) {
      unsigned hit = dg_hit(d, x, y);
      const dg_member_t *m = hit ? dg_member(d, d->sprites[hit].value.member) : NULL;
      d->linked_focus = m && m->type == 9 ? hit : 0;
    }
  }
  // Queue the release target before a yielding drag handler changes the stage.
  // Re-hitting after HAM's drag completes would send this release to the new
  // reward video and immediately stop it instead of completing the picture drag.
  if (d5 && !down && d->mouse_down)
    d->mouse_up_sprite = dg_mouse_hit(d, x, y);
  if (modern && !down && d->mouse_down)
    button_release(d,d->click_on,d->click_on && dg_click_hit(d,x,y)==d->click_on);
  d->mouse_pressed |= pressed;
  d->mouse_released |= !down && d->mouse_down;
  d->mouse_down = down;
  if (d85 && pressed)
    d->tempo_clicked = true;
  if (d10 && (pressed || (!down && d->mouse_released)))
    d->last_input_tick = d->ticks;
  if (pressed) {
    if (d5 && d->score_wait==128) d->score_wait=0;
    d->click_on = dg_click_hit(d, x, y);
    if (modern)
      button_press(d,d->click_on);
    dg_sprite_t *s = &d->sprites[d->click_on];
    if (d->click_on && s->moveable) {
      d->drag_sprite = d->click_on;
      d->drag_offset_x = s->value.x - x;
      d->drag_offset_y = s->value.y - y;
    }
  }
  if (d->drag_sprite) {
    dg_sprite_t *s = &d->sprites[d->drag_sprite];
    set_position(d, s, x + d->drag_offset_x, y + d->drag_offset_y);
    dg_sprite_changed(d, d->drag_sprite);
    s->auto_mask |= DG_POSITION;
    if (!down)
      d->drag_sprite = 0;
  }
  return dg_service(d, budget);
}

bool dg_clock_advance(uint64_t *phase, uint64_t elapsed_us, unsigned *steps) {
  *steps = 0;
  if (elapsed_us > (UINT64_MAX - *phase) / 60)
    return false;
  *phase += elapsed_us * 60;
  uint64_t available = *phase / 1000000;
  *steps = available > 4 ? 4 : (unsigned)available;
  *phase -= (uint64_t)*steps * 1000000;
  return true;
}

static bool advance_frame(dg_runtime_t *d, unsigned next, bool timed) {
  const bool modern = dg_p_modern(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  if (dg_p_extended(&d->profile) && d6_queue_cleanup(d, next, true, timed, false))
    return !d->values->failed;
  // Retain sub-tick lateness, but do not burst through frames after a long
  // script wait. Director displays each score frame even when work runs late.
  uint64_t base = timed && !d->frame_stalled ? d->frame_deadline : d->clock;
  if (d->clock > base && d->clock - base > 1000000)
    base = d->clock;
  unsigned remainder = d->frame_remainder, tempo = d->clock_tempo;
  unsigned sprite_limit = dg_p_sprite_limit(&d->profile);
  if (modern) {
    // Only the film-loop channels advance, and film_channel_changed keeps
    // that set and each channel's member current, so this reads nothing of
    // the other sprites on each authored go-to-the-current-frame loop.
    for (unsigned word = 0; word < (sprite_limit + 31) / 32; word++) {
      uint32_t bits = d->film_channels[word];
      for (unsigned n = 0; bits; n++, bits >>= 1) {
        if (!(bits & 1)) continue;
        unsigned i = word * 32 + n;
        dg_sprite_t *s = &d->sprites[i];
        if (!s->value.type)
          continue;
        const dg_member_t *m = d->film_loop_member[i];
        if (d10) {
          if (m->source_xtra == 1) {
            if (m->flash_direct_to_stage && dg_flash_rate(d,m,s,NULL)) continue;
            if (dg_flash_step_sprite(d,s,m)) dg_sprite_changed(d,i);
            continue;
          }
          if (m->flash_variant_count > 1) {
            s->flash_clock=(uint8_t)((s->flash_clock + 1u) % m->flash_variant_count);
            dg_sprite_changed(d,i);
          }
        }
        if (s->film_paused) continue;
        unsigned old = dg_film_pose(m, s);
        s->film_frame = m->film_loop ? (old + 1) % m->film_count
                                     : old + (old + 1 < m->film_count);
        if (d10 && s->film_frame != old) film_stop_action(m, s);
        if (s->film_frame != old)
          dg_sprite_changed(d, i);
      }
    }
  } else {
    for (unsigned i = 1; i < sprite_limit; i++) {
      dg_sprite_t *s = &d->sprites[i];
      if (!s->value.type || s->film_paused)
        continue;
      const dg_member_t *m = dg_member(d, s->value.member);
      if (!m || m->type != 2 || !m->film_count)
        continue;
      unsigned old = dg_film_pose(m, s);
      s->film_frame = m->film_loop ? (old + 1) % m->film_count
                                   : old + (old + 1 < m->film_count);
      if (s->film_frame != old)
        dg_sprite_changed(d, i);
    }
  }
  if (d10)
    dg_films_present(d, false);
  // Advance existing loops first, so a score-assigned member starts at pose 0.
  if (!seek_now(d, next))
    return false;
  d->clock_tempo = tempo;
  d->frame_remainder = remainder;
  schedule_frame(d, base, !timed);
  d->phase = 0;
  d->event_cursor = 0;
  return true;
}

// Outgoing behavior lists live on a native continuation frame until endSprite
// and stopMovie finish. Nothing unloads their code or applies a new score early.
static lv_flow_t d6_cleanup_step(lv_runtime_t *r, lv_frame_t *f) {
  dg_runtime_t *d = r->context;
  lv_t pairs = f->locals[0];
  unsigned count = lv_count(r, pairs);
  while (f->pc < count) {
    unsigned channel = (unsigned)lv_integer(r, lv_at(r, pairs, f->pc + 1));
    lv_t list = lv_at(r, pairs, f->pc + 2);
    unsigned index = (unsigned)lv_integer(r, f->locals[5]);
    if (index < lv_count(r, list)) {
      f->locals[5] = lv_num(index + 1);
      d->current_event_sprite = channel;
      if (lv_start_method(r, lv_at(r, list, index + 1), "endsprite", 0, NULL)) return LV_CALL;
    } else {
      f->pc += 2;
      f->locals[5] = lv_num(0);
    }
  }
  d->ending_sprites = false;
  bool movie = lv_truth(r, f->locals[4]);
  if (f->pc == count) {
    f->pc++;
    d->current_event_sprite = 0;
    if (movie && dg_event(d, "stopmovie", 0)) return LV_CALL;
  }
  d->current_event_sprite = (unsigned)lv_integer(r, f->locals[6]);
  if (movie) {
    d->movie_ready = true;
    if (d->quit_requested) d->quit = true;
  } else if (lv_truth(r, f->locals[2])) {
    advance_frame(d, (unsigned)lv_integer(r, f->locals[1]), lv_truth(r, f->locals[3]));
  } else {
    seek_now(d, (unsigned)lv_integer(r, f->locals[1]));
  }
  d->cleanup_active = false;
  r->result = f->locals[7];
  return LV_RETURN;
}
static const lv_handler_t d6_cleanup_handler = {
  .name="cleanup", .kind="MovieScript", .arguments=8, .locals=8, .step=d6_cleanup_step
};
static const lv_movie_t d6_cleanup_movie = {"<D6 cleanup>", 1, &d6_cleanup_handler, NULL, NULL, NULL, NULL, 0};
static bool behavior_list_has_handler(lv_runtime_t *r, lv_t list,
                                      const char *name) {
  if (lv_type(list) != LV_LIST)
    return false;
  for (unsigned n = 1; n <= lv_count(r, list); n++) {
    lv_t receiver = lv_at(r, list, n);
    for (unsigned depth = 0; lv_type(receiver) == LV_INSTANCE && depth < 64;
         depth++) {
      lv_t script = lv_get(r, NULL, "script", receiver);
      const lv_movie_t *owner = NULL;
      if (resolve_script(r, script, name, &owner) != NULL)
        return true;
      receiver = lv_get(r, NULL, "ancestor", receiver);
    }
  }
  return false;
}
static bool d6_queue_cleanup(dg_runtime_t *d, unsigned frame, bool advance,
                              bool timed, bool movie) {
  if (d->cleanup_active || !d->frame) return false;
  unsigned last = d->movie->frame_count ? d->movie->frame_count : 1;
  unsigned target_frame = frame;
  if (!movie) {
    if (!target_frame || target_frame > last)
      target_frame = target_frame ? last : 1;
    if (target_frame == d->frame) return false;
  }
  const bool d85 = dg_p_d85(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const unsigned sprite_limit = dg_p_sprite_limit(&d->profile);
  const unsigned score_limit = sprite_limit + 5u;
  const dg_behavior_t *target[DG_SPRITES] = {0};
  uint8_t target_count[DG_SPRITES] = {0};
  uint16_t target_span[DG_SPRITES] = {0};
  const dg_behavior_t *target_frame_behaviors = NULL;
  uint32_t target_frame_script = 0;
  if (!movie) {
    if (target_frame > d->frame) {
      target_frame_behaviors = d->score[0].behaviors;
      target_frame_script = d->score[0].script;
      for (unsigned i = 1; i < sprite_limit; i++) {
        target[i] = d->score[i + 5].behaviors;
        target_count[i] = d->score[i + 5].behavior_count;
      }
    }
    for (unsigned f = target_frame > d->frame ? d->frame + 1 : 1;
         f <= target_frame; f++) {
      const dg_frame_t *source = &d->movie->frames[f - 1];
      for (unsigned n = 0; n < source->count; n++) {
        const dg_delta_t *delta = &d->movie->deltas[source->first + n];
        if (delta->channel == 0) {
          target_frame_behaviors = delta->value.behaviors;
          target_frame_script = delta->value.script;
        } else if (delta->channel >= 6 && delta->channel < score_limit) {
          unsigned i = delta->channel - 5;
          target[i] = delta->value.behaviors;
          target_count[i] = delta->value.behavior_count;
          if (delta->mask & DG_SPAN)
            target_span[i] = (uint16_t)f;
        }
      }
    }
  }
  lv_runtime_t *r = d->values;
  lv_t pairs = {0};
  unsigned entries = 0;
  for (unsigned i = 1; i < sprite_limit; i++) {
    lv_t list = r->roots[DG_BEHAVIOR_ROOT + i];
    if (lv_type(list) != LV_LIST) continue;
    if (!movie) {
      // Mirror seek_now's span-replacement rule so a new sprite span reusing
      // the same deduplicated behavior block ends the departing instances
      // before seek_now replaces them and runs beginSprite.
      bool new_span = target_span[i] != 0;
      if (d85 && new_span && target_span[i] == d->span_start[i] &&
          d->sprites[i].value.behaviors == target[i])
        new_span = false;
      if (d->sprites[i].value.behaviors == target[i] &&
          !(new_span && target_count[i]))
        continue;
    }
    if (!behavior_list_has_handler(r, list, "endsprite")) continue;
    if (lv_type(pairs) == LV_VOID) pairs = lv_list(r, 0, NULL, false);
    lv_set_at(r, pairs, ++entries, lv_num(i));
    // Copy the attachment list so a callback cannot discard later receivers.
    unsigned size = lv_count(r, list);
    lv_t snapshot = lv_list(r, 0, NULL, false);
    for (unsigned n = 1; n <= size; n++) lv_set_at(r, snapshot, n, lv_at(r, list, n));
    lv_set_at(r, pairs, ++entries, snapshot);
  }
  if (d85 || d10) {
    lv_t list = r->roots[DG_BEHAVIOR_ROOT];
    bool frame_replacing = movie ||
                           target_frame_behaviors != d->frame_behaviors ||
                           target_frame_script != d->frame_script_member;
    if (frame_replacing && behavior_list_has_handler(r, list, "endsprite")) {
      if (lv_type(pairs) == LV_VOID) pairs = lv_list(r, 0, NULL, false);
      lv_set_at(r, pairs, ++entries, lv_num(0));
      unsigned size = lv_count(r, list);
      lv_t snapshot = lv_list(r, 0, NULL, false);
      for (unsigned n = 1; n <= size; n++) lv_set_at(r, snapshot, n, lv_at(r, list, n));
      lv_set_at(r, pairs, ++entries, snapshot);
    }
  }
  if (!entries && !movie) return false;
  if (lv_type(pairs) == LV_VOID) pairs = lv_list(r, 0, NULL, false);
  lv_t args[] = {pairs, lv_num(frame), lv_num(advance), lv_num(timed), lv_num(movie),
                 lv_num(0), lv_num(d->current_event_sprite), r->result};
  d->cleanup_active = d->ending_sprites = true;
  lv_start(r, &d6_cleanup_movie, "cleanup", 0, 8, args);
  return true;
}

bool dg_transition_ready(const dg_runtime_t *d) {
  return d->next_movie[0] && !d->values->depth &&
         (!dg_p_extended(&d->profile) || d->movie_ready);
}

bool dg_service(dg_runtime_t *d, unsigned budget) {
  lv_runtime_t *r = d->values;
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const bool d5 = dg_p_d5(&d->profile);
  const unsigned sprite_limit = dg_p_sprite_limit(&d->profile);
  if (d10 && !r->failed && !dg_flash_service(d,budget?budget:DG_SERVICE_BUDGET)) return false;
  // Dispatch itself is bounded as well as the total native handler work.
  for (unsigned guard = 0; guard < 4096 && !d->quit; guard++) {
    if (transition_waiting(d)) break;
    // A script-class failure matches an original alert: discard the call
    // contexts and continue with the next queued event. Hard failures stop.
    if (r->failed && !recover_script_error(d))
      break;
    if ((int32_t)(d->ticks - d->resume_tick) < 0) {
      d->frame_stalled = true;
      break;
    }
    if (d->next_frame && (!extended || !d->cleanup_active)) {
      unsigned next = d->next_frame;
      d->next_frame = 0;
      bool timed = d->phase >= 2 && d->clock >= d->frame_deadline;
      if (!advance_frame(d, next, timed)) {
        if (r->failed && r->script_error)
          continue;
        break;
      }
    }
    // D6 updateSprites runs beginSprite before startMovie and before a go
    // continuation observes the newly entered span (ScummVM startPlay).
    // Channel-0 frame behaviors run ahead of sprite channels 1..N so level
    // initializers populate globals before sprite behaviors read them.
    // seek_now rewinds begin_cursor whenever it queues a new attachment.
    // Once drained, avoid scanning every score slot between each event.
    bool frame_begin_ready =
        (d85 || d10) && d->frame_script_begin_pending &&
        lv_type(r->roots[DG_BEHAVIOR_ROOT]) == LV_LIST &&
        lv_count(r, r->roots[DG_BEHAVIOR_ROOT]) > 0;
    if (extended && (d->begin_cursor < sprite_limit || frame_begin_ready) &&
        !d->cleanup_active && (!d->start_movie_pending || !r->depth)) {
      // A handler that ran out of budget just as a call returned resumes
      // reading that call's result; every handler the fan-out runs resets
      // it. Birthday's scoreWrite saved its animation object as 0 and the
      // next room's load failed on it.
      if (d85)
        r->roots[DG_HELD_RESULT_ROOT] = r->result;
      if (frame_begin_ready)
        dispatch_frame_begin_sprite(d);
      for (unsigned i = 1; i < sprite_limit && !r->failed; i++) {
        if (!d->begin_pending[i]) continue;
        dg_dispatch_begin_sprite(d, i);
      }
      if (d85) {
        r->result = r->roots[DG_HELD_RESULT_ROOT];
        r->roots[DG_HELD_RESULT_ROOT] = (lv_t){0};
      }
    }
    // The outgoing movie's endSprite and stopMovie run before a `go to
    // movie` continuation resumes (ScummVM keeps frozen scripts frozen while
    // a jump is pending). Birthday's jumpTo records the room it left only
    // after its go, and the old room's stopMovie stops by that record.
    if (d85 && d->next_movie[0] && r->depth && r->yielded && !d->movie_ready &&
        !d->cleanup_active && d6_queue_cleanup(d, 0, false, false, true))
      continue;
    if (r->depth) {
      if (!budget) {
        d->frame_stalled = true;
        break;
      }
      uint32_t before = r->steps;
      // A handler may change an ancestor or instance list without moving a
      // sprite, so cached mouse eligibility ends at every script execution.
      if (dg_p_d7_or_d10(&d->profile))
        d->mouse_hit_valid = false;
      lv_run(r, budget);
      unsigned used = r->steps - before;
      budget = used >= budget ? 0 : budget - used;
      if (r->failed)
        continue; // recovered or stopped at the top of the loop
      // A go command changes the stage before its continuation runs. Other
      // yields still wait for their timer or the next platform service tick.
      if (d->next_frame || (d->next_movie[0] && r->depth && r->yielded &&
                            (!extended || !d->cleanup_active)))
        continue;
      if (r->depth || r->yielded) {
        d->frame_stalled = true;
        break;
      }
    }
    if (extended && (d->next_movie[0] || d->quit_requested) && !d->movie_ready) {
      if (d6_queue_cleanup(d, 0, false, false, true)) continue;
    }
    if (d->next_movie[0]) {
      if (d5 && !d->window_open && !d->stopped_movie) {
        d->stopped_movie=true;
        if(dg_event(d,"stopmovie",0))continue;
      }
      break;
    }
    if (extended) {
      // The cursor, not the channel, marks a list as mid-dispatch: the script
      // channel's behaviors live on channel zero.
      if (d->behavior_cursor) {
        lv_t list = r->roots[DG_BEHAVIOR_ROOT + d->behavior_channel];
        if (d->behavior_cursor <= lv_count(r, list)) {
          lv_t instance = lv_at(r, list, d->behavior_cursor++);
          d->current_event_sprite = d->behavior_channel;
          lv_start_method(r, instance, d->behavior_event, 0, NULL);
          continue;
        }
        d->behavior_channel = d->behavior_cursor = 0;
      }
      // A cue point belongs to the moment the sound reaches it, ahead of the
      // frame that would otherwise hold waiting for one.
      if (cue_dispatch(d)) continue;
    }
    if (d85 || d10)
      d85_sound_service(d);
    if (d5 && d->source_paused) break;
    if (modern) {
      if ((d85 || d10) && d->frame_script_begin_pending) {
        d->frame_script_begin_pending = false;
        d->current_event_sprite = 0;
        if (frame_event(d, "beginsprite", d->frame_script_member, EVENT_BEGIN))
          continue;
      }
      if (d->start_movie_pending) {
        d->start_movie_pending = false;
        if (dg_event(d, "startmovie", 0))
          continue;
      }
      while (d->begin_cursor < sprite_limit && !d->begin_pending[d->begin_cursor])
        d->begin_cursor++;
      if (d->begin_cursor < sprite_limit) {
        unsigned i = d->begin_cursor++;
        d->begin_pending[i] = false;
        if (sprite_event(d, "beginsprite", i, EVENT_BEGIN))
          continue;
      }
    }
    // Input remains responsive while a slow score waits for exitFrame.
    if (extended && d6_input(d)) continue;
    // The selected D8 media handles keyboard events at movie scope. Dispatch
    // at most one transition per service tick, leaving a frame opportunity
    // between a queued press and release (LO polls after its keyDown handler).
    if (dg_p_cap_keyboard(&d->profile) && d->key_count && d->key_event_tick != d->ticks) {
      unsigned index = d->key_first;
      bool down = d->key_events[index].down;
      if (down) {
        d->key_code = d->key_events[index].code;
        d->key_character = d->key_events[index].character;
      }
      d->key_first = (index + 1) % 32;
      d->key_count--;
      d->key_event_tick = d->ticks;
      if (d10) {
        d->key_dispatch_down = down;
        d->text_key=0;
        d->input_channel = d->keyboard_focus;
        d->input_stage = 19;
        continue;
      }
      if (dg_event(d, down ? "keydown" : "keyup", 0)) continue;
    }
    if (d5 && d5_input(d)) continue;
    if (extended) {
      if (d->mouse_pressed) {
        d->mouse_pressed = false;
        d->mouse_down_dispatch = true;
        if (*d->mouse_down_script && dg_event(d, d->mouse_down_script, 0)) continue;
      }
    }
    if (extended ? d->mouse_down_dispatch : d->mouse_pressed) {
      if (extended) d->mouse_down_dispatch = false;
      else d->mouse_pressed = false;
      if (d5) {
        d->input_event=1;d->input_stage=0;d->input_channel=d->click_on;d->pass_event=true;
        continue;
      } else if (modern) {
        // Through frame_event, so the script channel's behaviors receive it on
        // their instances. Dispatching the frame script as a bare cast script
        // leaves `me` unbound, and a behavior reading its own properties then
        // sees VOID -- which is how Deutsch's intro came to call goToFrame on
        // nothing after its beginSprite had found the sprite perfectly well.
        if (sprite_event(d, "mousedown", d->click_on, EVENT_DOWN) ||
            (d->score[0].script &&
             frame_event(d, "mousedown", d->score[0].script, EVENT_DOWN)) ||
            dg_event(d, "mousedown", 0))
          continue;
      } else {
        unsigned id = d->sprites[d->click_on].value.script;
        if ((id && dg_event(d, "mousedown", id)) ||
            (d->click_on &&
             dg_event(d, "mousedown", d->sprites[d->click_on].value.member)))
          continue;
      }
    }
    if (d->mouse_released) {
      d->mouse_released = false;
      if (d5) {
        unsigned hit=d->mouse_up_sprite;
        if(hit)d->click_on=hit;
        d->input_event=2;d->input_stage=0;d->input_channel=hit;d->pass_event=true;
        continue;
      }
      d->mouse_up_dispatch = true;
      if (*d->mouse_up_script && dg_event(d, d->mouse_up_script, 0))
        continue;
    }
    if (d->mouse_up_dispatch) {
      d->mouse_up_dispatch = false;
      unsigned hit = dg_click_hit(d, d->mouse_x, d->mouse_y);
      if (d85) {
        // A release away from the sprite pressed is that sprite's
        // mouseUpOutside, and no other sprite's mouseUp (Löwenzahn 8's
        // mountain pieces drop only what their own mouseDown picked up).
        unsigned pressed_sprite = d->click_on;
        if (pressed_sprite && hit != pressed_sprite) {
          if (hit)
            d->click_on = hit;
          if (sprite_event(d, "mouseupoutside", pressed_sprite, EVENT_UP) ||
              (d->score[0].script && frame_event(d, "mouseup", d->score[0].script, EVENT_UP)) ||
              dg_event(d, "mouseup", 0))
            continue;
          goto mouse_up_done;
        }
        // A release on a text sprite's hyperlink is that sprite's
        // hyperlinkClicked(data, [first, last]) (Optik's Walk of Fame).
        const dg_member_t *linked = hit ? dg_member(d, d->sprites[hit].value.member) : NULL;
        const dg_text_extra_t *extra = linked ? dg_text_extra(d, linked->id) : NULL;
        if (extra && extra->link_count && d->platform.text_char_at) {
          const dg_sprite_t *sprite = &d->sprites[hit];
          int l, t, rr, b, at = 0;
          sprite_rect(d, sprite, &l, &t, &rr, &b);
          float quad[8], u, v;
          dg_sprite_quad(d, sprite, quad);
          if (rr > l && b > t && dg_quad_uv(quad, d->mouse_x + 0.5f,
                                           d->mouse_y + 0.5f, &u, &v)) {
            if (sprite->custom_quad) {
              if (sprite->flip_h) u = 1 - u;
              if (sprite->flip_v) v = 1 - v;
            }
            int x = (int)(u * (rr - l)), y = (int)(v * (b - t));
            if (x >= rr - l) x = rr - l - 1;
            if (y >= b - t) y = b - t - 1;
            at = d->platform.text_char_at(d->context, linked->id, hit, x, y) + 1;
          }
          lv_t list = r->roots[DG_BEHAVIOR_ROOT + hit];
          bool started = false;
          for (unsigned k = 0; at > 0 && !started && k < extra->link_count; k++) {
            const dg_link_t *link = &extra->links[k];
            if ((uint32_t)at < link->first || (uint32_t)at > link->last) continue;
            lv_t range[2] = {lv_num((int32_t)link->first), lv_num((int32_t)link->last)};
            lv_t args[2] = {lv_text(r, link->data, false), lv_list(r, 2, range, false)};
            d->click_on = hit;
            d->current_event_sprite = hit;
            for (unsigned n = 1; !started && lv_type(list) == LV_LIST && n <= lv_count(r, list); n++)
              started = lv_start_method(r, lv_at(r, list, n), "hyperlinkclicked", 2, args);
            break;
          }
          if (started)
            continue;
        }
      }
      if (hit)
        d->click_on = hit;
      if (modern) {
        if (sprite_event(d, "mouseup", hit, EVENT_UP) ||
            (d->score[0].script &&
             frame_event(d, "mouseup", d->score[0].script, EVENT_UP)) ||
            dg_event(d, "mouseup", 0))
          continue;
      } else {
        if (hit && ((d->sprites[hit].value.script &&
                     dg_event(d, "mouseup", d->sprites[hit].value.script)) ||
                    dg_event(d, "mouseup", d->sprites[hit].value.member)))
          continue;
      }
    }
  mouse_up_done:
    if (extended && d6_idle(d)) continue;
    if (d->phase == 0) {
      if (d5 || d10) {
        lv_t actors=r->roots[DG_BEHAVIOR_ROOT+DG_SPRITES];
        // The actorList root stays VOID until authored code assigns it.
        if(lv_type(actors)!=LV_VOID && d->actor_cursor<lv_count(r,actors)) {
          lv_t actor=lv_at(r,actors,++d->actor_cursor);
          lv_start_method(r,actor,"stepframe",0,NULL);
          continue;
        }
      }
      if (d10) {
        if (d10_timeouts(d))
          continue;
        if (d85_idle_timeout(d))
          continue;
      }
      if (modern) {
        if (!d->event_cursor) {
          d->event_cursor++;
          if (frame_event(d, "prepareframe", d->score[0].script, EVENT_PREPARE))
            continue;
          continue;
        } else if (d->event_cursor < sprite_limit) {
          if (dispatch_phase(d, "prepareframe", EVENT_PREPARE, &guard))
            continue;
          if (guard >= 4096)
            break;
          if (d->event_cursor < sprite_limit)
            continue;
        }
      }
      d->phase = 1;
      d->event_cursor = 0;
      if (begin_transition(d)) break;
    } else if (d->phase == 1 || d->phase == 2) {
      if (d5 && d->phase==2 && !d->event_cursor && d5_waiting(d)) break;
      if (d->phase == 2 && !d->event_cursor &&
          ((d10 && d->linked_parent)
               ? d->linked_frame_serial == d->linked_parent->frame_serial
               : d->clock < d->frame_deadline)) {
        // Period zero uses available idle time, including between service
        // ticks. Re-enter only after ordinary score/input work has drained;
        // the existing handler budget bounds the burst and preserves yielding.
        if (d10 && extended && d->idle_handler_period<=0 && d->idle_handled) {
          d->idle_started=false;
          continue;
        }
        break;
      }
      // The tempo channel's waits: for sound channel 1 or 2 to finish (a
      // cue point waits as long), or for a click.
      if (d85 && d->phase == 2 && !d->event_cursor) {
        unsigned wait = d->score[1].type;
        if ((wait == 255 || wait == 254) && d->platform.sound_busy &&
            d->platform.sound_busy(d->context, wait == 255 ? 0 : 1))
          break;
        if (wait == 248 && !d->tempo_clicked)
          break;
      }
      const char *event = d->phase == 1 ? "enterframe" : "exitframe";
      unsigned mask = d->phase == 1 ? EVENT_ENTER : EVENT_EXIT;
      if (extended) {
        // Deliver the event to sprite behaviors before the frame script. An
        // authored go(the frame) must not reset the dispatcher before they run.
        // Keep the cursor across yields and service-budget boundaries.
        if (!d->event_cursor) d->event_cursor = 1;
        if (d->event_cursor < sprite_limit) {
          if (dispatch_phase(d, event, mask, &guard)) continue;
          if (guard >= 4096) break;
          if (d->event_cursor < sprite_limit) continue;
        }
        if (d->event_cursor == sprite_limit) {
          d->event_cursor++;
          d->current_event_sprite = 0;
          if (frame_event(d, event, d->score[0].script, mask)) continue;
        }
        d->phase++;
        d->event_cursor = 0;
      } else {
        if (!d->event_cursor) {
          d->event_cursor++;
          if (modern ? event_with_mask(d, event, d->score[0].script, mask)
                     : dg_event(d, event, d->score[0].script))
            continue;
        } else if (d->event_cursor < sprite_limit) {
          if (modern) {
            if (dispatch_phase(d, event, mask, &guard))
              continue;
            if (guard >= 4096)
              break;
            if (d->event_cursor >= sprite_limit) {
              d->phase++;
              d->event_cursor = 0;
            }
          } else {
            unsigned i = d->event_cursor++;
            if (d->sprites[i].value.script &&
                dg_event(d, event, d->sprites[i].value.script))
              continue;
          }
        } else {
          d->phase++;
          d->event_cursor = 0;
        }
      }
    } else {
      if (d10 && d->linked_parent && (d->linked_flags & 32) && d->frame >= d->movie->frame_count) {
        d->linked_paused = true;
        break;
      }
      unsigned next = d->frame < d->movie->frame_count ? d->frame + 1 : 1;
      if (!advance_frame(d, next, true)) {
        if (r->failed && r->script_error)
          continue;
        break;
      }
    }
  }
  if (r->failed)
    recover_script_error(d);
  if (d10 && !r->failed) {
    dg_flash_service(d,budget?budget:DG_SERVICE_BUDGET);
    if(!r->failed)linked_update(d, budget ? budget : DG_SERVICE_BUDGET);
    if(!r->failed)window_update(d, budget ? budget : DG_SERVICE_BUDGET);
  }
  return !r->failed;
}
