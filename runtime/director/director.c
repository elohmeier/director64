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

static void apply(dg_sprite_t *, const dg_spec_t *, unsigned);
static inline int field(dg_runtime_t *d, uint32_t member) { return dg_field(d, member); }
static inline const char *basename_(const char *path) { return dg_basename(path); }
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
static inline lv_t behavior_property(dg_runtime_t *d, unsigned channel, const char *name) {
  return dg_behavior_property(d, channel, name);
}

_Static_assert(DG_FIELD_COLOR_ROOT + DG_FIELDS <= LV_ROOTS,
               "field text and style must fit in the GC roots");

static unsigned native_xtra_count(const dg_profile_t *p) {
  if (dg_p_d85(p)) return 6;
  if (dg_p_d10(p)) return 3;
  return 2;
}
static unsigned native_xtra_index(const dg_profile_t *p, unsigned number) {
  if (dg_p_d10(p) && !dg_p_d85(p) && number == 3) return 6;
  return number <= native_xtra_count(p) ? number : 0;
}
static const char *native_xtra_name(unsigned id) {
  static const char *const names[]={"", "FileIO", "Glu32", "XMLParser", "vList", "Amplitude", "PrintOMatic"};
  return id < sizeof(names)/sizeof(*names) ? names[id] : "";
}
static void cancel_fade(dg_runtime_t *d, unsigned channel) {
  if (d->fade_duration[channel] && d->fade_restore[channel])
    d->channel_volume[channel] = d->fade_volume[channel];
  d->fade_duration[channel] = 0;
}
static void start_fade(dg_runtime_t *d, unsigned channel, unsigned from,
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
static inline void script_error(dg_runtime_t *d, const char *operation,
                                const char *name) {
  dg_script_error(d, operation, name);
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
static void set_position(dg_runtime_t *d, dg_sprite_t *s, int x, int y) {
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
  if (dg_p_extended(&d->profile)) {
    for (unsigned i = 0; i < d->dynamic_count; i++)
      if (d->dynamic_members[i].member.id == id) return &d->dynamic_members[i].member;
  }
  const dg_movie_t *movie = dg_loaded(d, DG_ID_FILE(id));
  if (movie) {
    unsigned first = 0, end = movie->member_count;
    while (first < end) {
      unsigned middle = first + (end - first) / 2;
      uint32_t key = movie->members[middle].id;
      if (key == id)
        return &movie->members[middle];
      if (key < id)
        first = middle + 1;
      else
        end = middle;
    }
  }
  return NULL;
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
static bool palette_command(dg_runtime_t *d, uint32_t id, bool score_command) {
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
static const lv_handler_t *resolve_script(lv_runtime_t *r, lv_t script,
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
  // Hand-written movies (tests, fixtures) carry no index; walk the table the
  // way this always did rather than making the index a construction rule.
  if (!file->member_index) {
    for (unsigned i = 0; i < file->member_count; i++)
      if (file->members[i].cast == cast && eq(file->members[i].name, name))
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
    if (dg_p_extended(&d->profile)) {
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
    if ((dg_p_d5(&d->profile) || dg_p_d7_up(&d->profile)) &&
        lv_type(library)==LV_VOID && member>=131072) {
      cast=1+(member>>17); member&=131071;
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
  if (dg_p_d10(&d->profile)) {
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
    if (!s->stretch && ((m->width && m->height) ||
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
      (s->value.rotation || s->value.skew || s->custom_quad)) {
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
static void event_channel_changed(dg_runtime_t *d, unsigned i) {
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
// Two questions about one member/script ID, both answered by walking the whole
// handler table of the owning movie: does its cast script take mouseDown or
// mouseUp, and does anything it declares take a mouse event at all.
enum { MOUSE_CAST = 1u, MOUSE_SCRIPT = 2u };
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
    } else if (eq(h->name, "mousedown") || eq(h->name, "mouseup") ||
               eq(h->name, "mouseenter") || eq(h->name, "mouseleave") ||
               eq(h->name, "mousewithin"))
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
static bool mouse_behavior(dg_runtime_t *d, unsigned channel) {
  lv_runtime_t *r = d->values;
  lv_t list = r->roots[DG_BEHAVIOR_ROOT + channel];
  if (lv_type(list) != LV_LIST) return false;
  for (unsigned i = 1; i <= lv_count(r, list); i++) {
    lv_t receiver = lv_at(r, list, i);
    // The list and the ancestor chain are live state, so they are still walked
    // every time; only the per-script answer comes from the memo.
    for (unsigned depth = 0; lv_type(receiver) == LV_INSTANCE && depth < 64; depth++) {
      lv_t script = lv_get(r, NULL, "script", receiver);
      if (memo_mouse(d, (uint32_t)lv_id(script), MOUSE_SCRIPT))
        return true;
      receiver = lv_get(r, NULL, "ancestor", receiver);
    }
  }
  return false;
}
static unsigned hit_sprite(dg_runtime_t *d, int x, int y, bool active,
                            bool cursor_only) {
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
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
      // In particular, the source's moving cursor must not steal the button's
      // mouseLeave/mouseUp as its image changes in response to mouseEnter.
      if (extended && active && !s->moveable &&
          !dg_button_kind(dg_member(d,s->value.member)) &&
          !dg_text_editable(d, i) && !mouse_behavior(d, i) &&
          !cast_mouse(d, s->value.member)) continue;
      const dg_member_t *m = dg_member(d, s->value.member);
      int tx = x - l, ty = y - t, tw = r - l, th = b - t;
      if (modern) {
        float q[8];
        dg_sprite_quad(d, s, q);
        float u, v;
        if (!dg_quad_uv(q, x, y, &u, &v))
          continue;
        if (s->flip_h)
          u = 1 - u;
        if (s->flip_v)
          v = 1 - v;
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
  return hit_sprite(d, x, y, false, false);
}
unsigned dg_mouse_hit(dg_runtime_t *d, int x, int y) {
  if (dg_p_d7_or_d10(&d->profile)) {
    // Frame dispatch repeatedly polls hover between script calls. Geometry and
    // behavior state are unchanged there; avoid rescanning the full sprite score.
    if (d->mouse_hit_valid && d->mouse_hit_x == x && d->mouse_hit_y == y)
      return d->mouse_hit_result;
    d->mouse_hit_x = x; d->mouse_hit_y = y;
    d->mouse_hit_result = hit_sprite(d, x, y, true, false);
    d->mouse_hit_valid = true;
    return d->mouse_hit_result;
  }
  if (dg_p_modern(&d->profile) && !dg_p_extended(&d->profile))
    return hit_sprite(d, x, y, false, false);
  return hit_sprite(d, x, y, true, false);
}
dg_cursor_t dg_cursor_at(dg_runtime_t *d, int x, int y) {
  // Score::renderCursor searches for a cursor-bearing channel independently
  // of click handlers, then uses the movie default (including hidden 200).
  unsigned channel = hit_sprite(d, x, y, false, true);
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
static void cursor_set(dg_runtime_t *d, dg_cursor_t *target, lv_t value) {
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
static lv_t cursor_get(dg_runtime_t *d, dg_cursor_t value) {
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
static inline dg_sprite_t *sprite(dg_runtime_t *d, lv_t owner) {
  return dg_sprite(d, owner);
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
// In a frame of its own: the getter runs for every property read, and a
// 2 KB zeroed label array in its frame cost a memset per read and pushed
// every callee that far down the C stack.
static __attribute__((noinline)) lv_t marker_list(lv_runtime_t *r, dg_runtime_t *d) {
  lv_t labels[256] = {0};
  if (d->movie->label_count > 256) {
    error(d, "marker list capacity", "exceeded");
    return (lv_t){0};
  }
  if (dg_p_d85(&d->profile)) {
    // A property list from frame to name, as Director 7 and later answer it:
    // Löwenzahn 8's sailing reads getProp(the markerList, marker(0)).
    // Twice the slots (Optik's laptop has 149 markers), static as the
    // label array is kept off the stack for the same reason.
    static lv_t pairs[512];
    memset(pairs, 0, d->movie->label_count * 2 * sizeof(pairs[0]));
    lv_t result = lv_list(r, d->movie->label_count * 2, pairs, true);
    r->roots[DG_SCRATCH_ROOT] = result;
    for (unsigned i = 0; i < d->movie->label_count; i++) {
      lv_set_at(r, result, 2 * i + 1, lv_num((int32_t)d->movie->labels[i].frame));
      lv_set_at(r, result, 2 * i + 2, lv_text(r, d->movie->labels[i].name, false));
    }
    return result;
  }
  lv_t result = lv_list(r, d->movie->label_count, labels, false);
  r->roots[DG_SCRATCH_ROOT] = result;
  for (unsigned i = 0; i < d->movie->label_count; i++)
    lv_set_at(r, result, i + 1, lv_text(r, d->movie->labels[i].name, false));
  return result;
}
static lv_t get(lv_runtime_t *, const char *, lv_t);
static void set(lv_runtime_t *, const char *, lv_t, lv_t);
static bool call(lv_runtime_t *, const char *, unsigned, const lv_t *, lv_t *, bool *);
static lv_t get_value(lv_runtime_t *r, const char *name, lv_t owner) {
  dg_runtime_t *d = r->context;
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  if (d10) {
    lv_t value = {0};
    if (swa_get(d, name, owner, &value)) return value;
  }
  unsigned ln = lv_name_id(r, name);
  if (modern && (lv_type(owner)==LV_MEMBER||lv_type(owner)==LV_FIELD))
    ln=format_name_id(r,name);
  if (modern && (lv_type(owner)==LV_MEMBER||lv_type(owner)==LV_FIELD)) {
    lv_t formatted={0};if(format_member_get(d,(uint32_t)lv_id(owner),ln,&formatted))return formatted;
  }
  if (d10 && lv_type(owner) == LV_SPRITE && lv_id(owner) >= 0 &&
      ((uint32_t)lv_id(owner) & DG_CHILD_SPRITE))
    return film_child_get(d, ln, owner);
  if (extended) {
    lv_t d6_result = {0};
    if (d6_get(d, name, owner, &d6_result)) return d6_result;
  }
  if (dg_p_d5(&d->profile)) {
    lv_t result={0};if(d5_get(d,name,owner,&result))return result;
  }
  if (ln == LN_DURATION && lv_type(owner) == LV_MEMBER) {
    const dg_member_t *transition = dg_member(d, (uint32_t)lv_id(owner));
    if (transition && transition->type == 14) {
      if (!transition->transition_present)
        error(d, "missing converted transition cast metadata", "duration");
      return lv_num(transition->transition_ms);
    }
  }
  if (d10) {
    lv_t d10_result={0};if(d10_get(d,name,owner,&d10_result))return d10_result;
  }
  if (lv_type(owner) == LV_VOID) {
    if (dg_p_cap_text_box(&d->profile) && ln==LN_MOUSELINE)
      return lv_num(text_mouse_line(d));
    if ((ln == LN_LONGDATE) && d->platform.long_date)
      return lv_text(r, d->platform.long_date(d->context), false);
    if (modern) {
      if (ln == LN_EXITLOCK)
        return lv_num(d->exit_lock);
      if (ln == LN_SEARCHCURRENTFOLDER)
        return lv_num(d->search_current_folder);
      if (ln == LN_SEARCHPATHS)
        return r->roots[0];
      if (ln == LN_APPLICATIONPATH)
        return lv_text(r, "C:\\", false);
      if (ln == LN_PLATFORM)
        return lv_text(r, "Windows,32", false);
      if (ln == LN_STAGECOLOR)
        return lv_make(LV_COLOR, (int32_t)d->stage_color);
      if (ln == LN_STAGE) {
        lv_t rect = lv_rect(r, 0, 0, 640, 480);
        return lv_list(r, 4,
                       (lv_t[]){lv_text(r, "rect", true), rect,
                                lv_text(r, "sourcerect", true), rect}, true);
      }
      if ((ln == LN_MOUSEMEMBER) || (ln == LN_MOUSECAST)) {
        unsigned hit = dg_hit(d, d->mouse_x, d->mouse_y);
        if (ln == LN_MOUSECAST) {
          uint32_t id = hit ? d->sprites[hit].value.member : 0;
          unsigned cast = id ? member_cast(d, id) : 0;
          return lv_num(cast ? (int)((id & 65535) + ((cast - 1) << 17)) : 0);
        }
        return hit && d->sprites[hit].value.member
                   ? lv_make(LV_MEMBER, (int32_t)d->sprites[hit].value.member)
                   : (lv_t){0};
      }
      if ((ln == LN_KEYCODE) || (ln == LN_SHIFTDOWN)) {
        if (dg_p_cap_keyboard(&d->profile))
          return lv_num((ln == LN_KEYCODE) ? d->key_code :
                        !!(d->keys_down[56 >> 5] & (UINT32_C(1) << (56 & 31))));
        return lv_num(0);
      }
      if (ln == LN_NUMBEROFXTRAS)
        return lv_num(native_xtra_count(&d->profile));
      if (ln == LN_MILLISECONDS)
        return lv_num(d->clock / 60000);
      if (ln == LN_MOUSELOC)
        return lv_point(r, d->mouse_x, d->mouse_y);
      if (ln == LN_CURRENTSPRITENUM)
        return lv_num(d->current_event_sprite);
      // the pathName is the older name of the moviePath (Optik's back list).
      if (ln == LN_MOVIEPATH || (d10 && ln == LN_PATHNAME)) {
        if (d10) {
          const char *folder = d->platform.movie_path ? d->platform.movie_path(d->context) : NULL;
          if (folder)
            return lv_text(r, folder, false);
        }
        if (d85 && d->profile.media_root && *d->profile.media_root) {
          // A movie converted from a disc subfolder (FOLDER__NAME) answers that
          // folder, so a back entry built as the moviePath & the movieName finds
          // it again from another folder (Optik's light labyrinth back to VORN).
          const char *split = strstr(d->movie->code->name, "__");
          if (split) {
            char path[96];
            snprintf(path, sizeof(path), "C:\\%s\\%.*s\\", d->profile.media_root,
                     (int)(split - d->movie->code->name), d->movie->code->name);
            return lv_text(r, path, false);
          }
        }
        return lv_text(r, "C:\\", false);
      }
      if ((ln == LN_MOVIENAME) || (ln == LN_MOVIE)) {
        if (d10 && d->movie_alias[0])
          return lv_text(r, d->movie_alias, false);
        return lv_text(r, d->movie->code->name, false);
      }
      if ((ln == LN_STAGELEFT) || (ln == LN_STAGETOP))
        return lv_num(0);
      if (ln == LN_STAGERIGHT)
        return lv_num(640);
      if (ln == LN_STAGEBOTTOM)
        return lv_num(480);
      if (ln == LN_DESKTOPRECTLIST)
        return lv_list(r, 1, (lv_t[]){lv_rect(r, 0, 0, 640, 480)}, false);
      if (ln == LN_MARKERLIST)
        return marker_list(r, d);
      if (ln == LN_FRAMELABEL) {
        // The label *of this frame*, empty where it has none -- not the last
        // label at or before it, which is what marker(0) answers. Willy's login
        // screen reads it in the beginSprite of a one-frame sprite dropped on
        // each of Still, Talk and Wait to name the section just entered.
        const char *label = "";
        for (unsigned i = 0; i < d->movie->label_count; i++)
          if (d->movie->labels[i].frame == d->frame)
            label = d->movie->labels[i].name;
        return lv_text(r, label, false);
      }
      if (ln == LN_LASTEVENT)
        return lv_num(0);
      if ((ln == LN_KEY) || (ln == LN_KEYPRESSED)) {
        if (dg_p_cap_keyboard(&d->profile)) {
          char text[2] = {(char)d->key_character, 0};
          // KB polls the property to distinguish a held direction from release.
          if ((ln == LN_KEYPRESSED) && !(d->keys_down[0] | d->keys_down[1] |
                                      d->keys_down[2] | d->keys_down[3])) text[0] = 0;
          return lv_text(r, text, false);
        }
        return lv_text(r, "", false);
      }
      if (ln == LN_DOUBLECLICK)
        return lv_num(0);
    }
    if (ln == LN_MOUSEH)
      return lv_num(d->mouse_x);
    if (ln == LN_MOUSEV)
      return lv_num(d->mouse_y);
    if ((ln == LN_MOUSEDOWN) || (ln == LN_STILLDOWN))
      return lv_num(d->mouse_down);
    if (ln == LN_MOUSEUP)
      return lv_num(!d->mouse_down);
    if (ln == LN_CLICKON)
      return lv_num(d->click_on);
    if (ln == LN_CLICKLOC)
      return lv_point(r, d->click_x, d->click_y);
    if (ln == LN_TIMER)
      return lv_num(d->ticks - d->timer);
    if (ln == LN_TICKS)
      return lv_num(d->ticks);
    if (ln == LN_FRAME)
      return lv_num(d->frame);
    if (ln == LN_SEARCHPATH)
      return r->roots[0];
    if (ln == LN_PATHNAME)
      return lv_text(r, "C:\\", false);
    if (ln == LN_MACHINETYPE)
      return lv_num(256);
    if (d10 && ln == LN_QUICKTIMEPRESENT) return lv_num(1);
    if (extended) {
      if (ln == LN_MOUSEDOWNSCRIPT) return lv_text(r, d->mouse_down_script, false);
      if (ln == LN_KEYDOWNSCRIPT) return lv_text(r, d->key_down_script, false);
    }
    if (ln == LN_MOUSEUPSCRIPT)
      return lv_text(r, d->mouse_up_script, false);
    if (ln == LN_SOUNDLEVEL)
      return lv_num(d->sound_level);
    if (ln == LN_COLORDEPTH)
      return lv_num(d->color_depth);
    if (ln == LN_FLOATPRECISION)
      return lv_num(d->float_precision);
    if (ln == LN_CURSOR)
      return cursor_get(d, d->cursor);
    if (ln == LN_MOVIERATE)
      return lv_num(1);
  } else if (lv_type(owner) == LV_SPRITE) {
    dg_sprite_t *s = sprite(d, owner);
    if (!s)
      // An absent sprite's member is the #empty member reference.
      return (d10 && ln == LN_MEMBER) ? lv_make(LV_MEMBER, 0) : (lv_t){0};
    if (dg_p_d7_or_d10(&d->profile) && ln == LN_CASTNUM)
      return lv_num(s->value.member ? ((member_cast(d, s->value.member)-1)<<17) | (s->value.member&65535) : 0);
    // D6 also exposes a sprite's castLibNum; only castNum's packed
    // multi-library representation changes in D7.
    if (modern && ln == LN_CASTLIBNUM)
      return lv_num(s->value.member ? member_cast(d, s->value.member) : 0);
    if ((ln == LN_CASTNUM) || (ln == LN_MEMBERNUM))
      return lv_num(s->value.member & 65535);
    if (modern) {
      if (ln == LN_TYPE)
        return lv_num(s->value.type);
      if (ln == LN_MEMBER)
        return lv_make(LV_MEMBER, (int32_t)s->value.member);
      if (ln == LN_SPRITENUM)
        return lv_num(lv_id(owner));
      if (dg_p_cap_constraints(&d->profile) && ln == LN_CONSTRAINT)
        return lv_num(s->constraint);
      if (ln == LN_LOCZ)
        return lv_num(s->value.loc_z);
      if (ln == LN_ROTATION)
        return lv_num(s->value.rotation / 100.0);
      if (ln == LN_SKEW)
        return lv_num(s->value.skew / 100.0);
      if (ln == LN_INK)
        return lv_num(s->value.ink);
      if (ln == LN_FLIPH)
        return lv_num(s->flip_h);
      if (ln == LN_FLIPV)
        return lv_num(s->flip_v);
      if (ln == LN_QUAD) {
        float q[8];
        dg_sprite_quad(d, s, q);
        lv_t result = lv_list(r, 4, (lv_t[4]){0}, false);
        r->roots[DG_SCRATCH_ROOT] = result;
        for (unsigned i = 0; i < 4; i++) {
          lv_t point = lv_point(r, q[i * 2], q[i * 2 + 1]);
          lv_set_at(r, result, i + 1, point);
        }
        return result;
      }
      if (ln == LN_SCRIPTINSTANCELIST)
        return r->roots[DG_BEHAVIOR_ROOT + lv_id(owner)];
    }
    if (ln == LN_ROLLOVER) {
      // sprite(n).rollOver is rollOver(n) written the other way round, and
      // answers the same rectangle test. Christmas drags its baking
      // ingredients with it.
      int l, t, right, bottom;
      dg_bounds(d, (unsigned)lv_id(owner), &l, &t, &right, &bottom);
      return lv_num(d->mouse_x >= l && d->mouse_x < right &&
                    d->mouse_y >= t && d->mouse_y < bottom);
    }
    if (ln == LN_PUPPET)
      return lv_num(s->puppet);
    if (ln == LN_LOCH)
      return lv_num(s->value.x);
    if (ln == LN_LOCV)
      return lv_num(s->value.y);
    if (ln == LN_LOC)
      return lv_point(r, s->value.x, s->value.y);
    if (ln == LN_VISIBLE)
      return lv_num(s->visible);
    if (ln == LN_BLEND)
      return lv_num(s->value.blend);
    if (d10 && ln == LN_BLENDLEVEL)
      return lv_num((int32_t)((s->value.blend * 255 + 50) / 100));
    if (ln == LN_STRETCH)
      return lv_num(s->stretch);
    if (ln == LN_TRAILS)
      return lv_num(s->trails);
    if (ln == LN_MOVEABLESPRITE)
      return lv_num(s->moveable);
    if (ln == LN_CURSOR)
      return cursor_get(d, s->cursor);
    int l, t, rr, b;
    if ((ln == LN_WIDTH) || (ln == LN_HEIGHT)) {
      // Dimensions precede rotation/skew/quad deformation. TS.DXR's piston
      // feeds height back into its next quad; using the transformed bounds
      // here makes that animation grow exponentially on every update.
      sprite_rect(d, s, &l, &t, &rr, &b);
      return lv_num((ln == LN_WIDTH) ? rr - l : b - t);
    }
    dg_bounds(d, (unsigned)lv_id(owner), &l, &t, &rr, &b);
    if (ln == LN_LEFT)
      return lv_num(l);
    if (ln == LN_TOP)
      return lv_num(t);
    if (ln == LN_RIGHT)
      return lv_num(rr);
    if (ln == LN_BOTTOM)
      return lv_num(b);
    if (modern) {
      if (ln == LN_RECT)
        return lv_rect(r, l, t, rr, b);
      if ((ln == LN_FORECOLOR) || (ln == LN_COLOR))
        return (s->value.flags & 16)
                   ? lv_make(LV_COLOR, (int32_t)s->value.fore_rgb)
                   : lv_num(s->value.fore);
      // bgColor is the RGB-era name of backColor (Löwenzahn 8 and Optik).
      if ((ln == LN_BACKCOLOR) || (ln == LN_BGCOLOR))
        return (s->value.flags & 32)
                   ? lv_make(LV_COLOR, (int32_t)s->value.back_rgb)
                   : lv_num(s->value.back);
    } else if (ln == LN_FORECOLOR) {
      return lv_num(s->value.fore);
    }
    if (extended) {
      lv_t instance = behavior_property(d, (unsigned)lv_id(owner), name);
      if (lv_type(instance) == LV_INSTANCE) return lv_get(r, NULL, name, instance);
    }
  } else if (modern && lv_type(owner) == LV_CASTLIB) {
    if (d10) {
      const dg_cast_t *castlib = d10_castlib(d, lv_id(owner));
      if (!castlib) {
        error(d, "cast library range", name);
        return (lv_t){0};
      }
      if (ln == LN_NAME)
        return lv_text(r, castlib->name, false);
    } else {
      if (lv_id(owner) < 1 || (unsigned)lv_id(owner) > d->movie->cast_count) {
        error(d, "cast library range", name);
        return (lv_t){0};
      }
      if (ln == LN_NAME)
        return lv_text(r, d->movie->casts[lv_id(owner) - 1].name, false);
    }
    if (ln == LN_NUMBER)
      return lv_num(lv_id(owner));
  } else if (modern && lv_type(owner) == LV_SOUND) {
    if (lv_id(owner) < 1 || (unsigned)lv_id(owner) > dg_p_sound_channels(&d->profile)) {
      error(d, "audio channel", name);
      return (lv_t){0};
    }
    if (ln == LN_VOLUME)
      return lv_num(d->channel_volume[lv_id(owner) - 1]);
    if (d85 && ln == LN_PAN)
      return lv_num(d->channel_pan[lv_id(owner) - 1]);
    if (ln == LN_STATUS)
      return lv_num(d->platform.sound_busy &&
                    d->platform.sound_busy(d->context, lv_id(owner) - 1));
    // How far the channel's sound has played, in milliseconds: lip sync
    // reads its amplitude list at this position.
    if (extended && d10 && ((ln == LN_ELAPSEDTIME) || (ln == LN_CURRENTTIME)))
      return lv_num(d->platform.sound_position &&
                            d->platform.sound_busy && d->platform.sound_busy(d->context, lv_id(owner) - 1)
                        ? d->platform.sound_position(d->context, lv_id(owner) - 1) : 0);
    if (ln == LN_ENDTIME) {
      // The playback range end in milliseconds; converted members always
      // play their full sample count (rooms size waits from it).
      const dg_member_t *m = dg_member(d, d->sounds[lv_id(owner) - 1]);
      return lv_num(m && m->rate ? (double)m->samples * 1000.0 / m->rate : 0);
    }
  } else if (modern && lv_type(owner) == LV_XTRA) {
    if (ln == LN_NAME)
      return lv_text(r, native_xtra_name((unsigned)lv_id(owner)), false);
  } else if (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD) {
    const dg_member_t *m = dg_member(d, (uint32_t)lv_id(owner));
    if (modern && ln==LN_HILITE && m && m->type==7)
      return lv_num(dg_button_hilite(d,m->id));
    if (ln == LN_PATTERN) return lv_num(dg_member_pattern(d,m));
    if (dg_p_cap_text_box(&d->profile)) {
      lv_t box_value;if(text_box_property(d,ln,(uint32_t)lv_id(owner),&box_value))return box_value;
      if (m && (m->type==3 || m->type==7) && !dg_button_kind(m) &&
          (ln==LN_RECT || ln==LN_WIDTH || ln==LN_HEIGHT || ln==LN_BOXTYPE || eq(name,"pageheight"))) {
        if(ln==LN_BOXTYPE) {
          unsigned kind=m->text_box_present?m->text_box_type:1;
          for(unsigned i=0;i<d->field_count;i++)if(d->field_members[i]==m->id)kind=d->field_box_types[i];
          return lv_symbol(r,kind==2?"fixed":kind==3?"scroll":kind==4?"limit":"adjust");
        }
        unsigned width,height;dg_text_dimensions(d,m->id,!eq(name,"pageheight"),&width,&height);
        if(ln==LN_RECT)return lv_rect(r,0,0,(int)width,(int)height);
        if(ln==LN_WIDTH)return lv_num((int)width);
        if(ln==LN_HEIGHT || eq(name,"pageheight"))return lv_num((int)height);
        return (lv_t){0};
      }
    }
    if (modern) {
      if (ln == LN_FONT) {
        int i = field(d, (uint32_t)lv_id(owner));
        return i >= 0 ? lv_text(r, d->field_fonts[i], false) : (lv_t){0};
      }
      if (ln == LN_FONTSTYLE) {
        int i=field(d,(uint32_t)lv_id(owner));
        unsigned face=m && m->text_format_count?m->text_formats[0].face:0;
        if(i>=0 && d->field_face_changed[i])face=d->field_faces[i];
        else if(i>=0 && d->field_text_changed[i] && m && m->text_format_count)face=m->text_formats[m->text_format_count-1].face;
        lv_t styles[4];unsigned count=0;
        static const char *const names[]={"bold","italic","underline","strikeout"};
        for(unsigned bit=0;bit<4;bit++)if(face&(1u<<bit))styles[count++]=lv_symbol(r,names[bit]);
        if(!count)styles[count++]=lv_symbol(r,"plain");
        return lv_list(r,count,styles,false);
      }
      if (ln == LN_FONTSIZE || ln == LN_ALIGNMENT) {
        int i = field(d, (uint32_t)lv_id(owner));
        unsigned size = i >= 0 && d->field_size_changed[i] ? d->field_sizes[i] : m && m->text_style ? m->text_style->size : 12;
        unsigned align = i >= 0 && d->field_align[i] ? d->field_align[i] - 1 : m && m->text_style ? m->text_style->align : 0;
        return ln == LN_FONTSIZE ? lv_num(size) : lv_text(r, align == 1 ? "center" : align == 2 ? "right" : align == 3 ? "full" : "left", true);
      }
      if (ln == LN_SCROLLTOP) {
        int i = field(d, (uint32_t)lv_id(owner));
        return lv_num(i >= 0 ? d->field_scroll[i] : 0);
      }
      if (ln == LN_LINEHEIGHT) {
        unsigned count=0;const dg_text_format_t *formats=dg_text_formats(d,(uint32_t)lv_id(owner),&count);
        int i=field(d,(uint32_t)lv_id(owner));
        int height=i>=0&&d->field_line_space[i]>0?d->field_line_space[i]:
            count&&formats[0].line_height>0?formats[0].line_height:m&&m->text_style?m->text_style->line_height:12;
        if(dg_p_cap_text_box(&d->profile)&&height<=0&&d->platform.text_height)
          height=d->platform.text_height(d->context,(uint32_t)lv_id(owner),0);
        if(height<=0){error(d,"text line measurement unavailable",m?m->name:NULL);height=0;}
        return lv_num(height);
      }
      if (ln == LN_TEXTHEIGHT)
        return lv_num(m && m->text_style ? m->text_style->line_height : 12);
    }
    if (ln == LN_TEXT) {
      if (extended) {
        // Hundreds of immutable database rows are read during Willy's startup.
        // Reserve mutable field slots only when source code writes a member.
        for (unsigned i = 0; i < d->field_count; i++)
          if (d->field_members[i] == (uint32_t)lv_id(owner))
            return r->roots[DG_FIELD_TEXT_ROOT + i];
        return m && m->text_bytes ? lv_bytes(r, m->text, m->text_bytes)
               : lv_text(r, m && m->text ? m->text : "", false);
      }
      int i = field(d, (uint32_t)lv_id(owner));
      return i >= 0 ? r->roots[DG_FIELD_TEXT_ROOT + i] : (lv_t){0};
    }
    if (!m) {
      if (modern) {
        if (ln == LN_NUMBER)
          return lv_num((lv_id(owner) & 65535) ? (lv_id(owner) & 65535) : -1);
        // Circus's sound manager probes a name with memberNum < 1.
        if (d10 && ln == LN_MEMBERNUM)
          return lv_num(-1);
        if (ln == LN_TYPE)
          return lv_text(r, "empty", true);
        if (ln == LN_NAME)
          return lv_text(r, "", false);
        if ((ln == LN_WIDTH) || (ln == LN_HEIGHT))
          return lv_num(0);
        if (ln == LN_CASTLIBNUM)
          return lv_num(member_cast(d, (uint32_t)lv_id(owner)));
        // An emptied slot has no rect; ScummVM answers VOID rather than alert,
        // and Mucklas's baby game restarts by copying an emptied member's rect.
        if (ln == LN_RECT)
          return (lv_t){0};
      }
      script_error(d, "missing member", "property");
      return (lv_t){0};
    }
    if (modern) {
      if (extended && ln == LN_SIZE) return lv_num(m->source_bytes);
      if (ln == LN_NAME)
        return lv_text(r, m->name, false);
      if (ln == LN_CASTLIBNUM) {
        return lv_num(member_cast(d, (uint32_t)lv_id(owner)));
      }
      if (ln == LN_TYPE) {
        if(dg_button_kind(m))return lv_text(r,"button",true);
        if(m->type==3 && m->text_box_present)return lv_text(r,"field",true);
        static const char *const types[] = {
            "empty", "bitmap", "filmloop",   "text",  "palette", "picture",
            "sound", "field",  "shape",      "movie", "video",   "script",
            "rtf",   "ole",    "transition", "xtra"};
        if (d10) {
          // Converted Xtra members answer their authored type; scripts branch on
          // #flash and #vectorShape, never on the converted native representation.
          if (m->source_xtra == 1) return lv_text(r, "flash", true);
          if (m->source_xtra == 2) return lv_text(r, "vectorShape", true);
          if (m->source_xtra == 4) return lv_text(r, "quickTimeMedia", true);
          if (m->source_xtra == 5) return lv_text(r, "cursor", true);
        }
        return lv_text(r,
                       m->type < sizeof(types) / sizeof(types[0]) ? types[m->type]
                                                                  : "unknown",
                       true);
      }
      if (ln == LN_RECT)
        return lv_rect(r, 0, 0, dg_button_kind(m)?(int16_t)m->width:m->width, m->height);
      if (ln == LN_LOOP)
        return lv_num(member_looping(d, m));
    }
    if (ln == LN_WIDTH)
      return lv_num(modern && dg_button_kind(m)?(int16_t)m->width:m->width);
    if (ln == LN_HEIGHT)
      return lv_num(m->height);
    if (ln == LN_REGPOINT)
      return lv_point(r, m->reg_x, m->reg_y);
    if ((ln == LN_NUMBER) || (ln == LN_MEMBERNUM))
      return lv_num(m->number);
  }
  if (d10) {
    // Unknown names on a Flash sprite address its internal timeline objects,
    // never a missing runtime property.
    lv_t flash = {0};
    if (d10_flash_get(d, name, owner, &flash))
      return flash;
  }
  // A behavior reached before its beginSprite reads properties of its still
  // VOID sprite reference (Findus 8.5's sendAllSprites from an earlier
  // channel's beginSprite); the read answers VOID and the sender goes on.
  if (d85 && lv_type(owner) == LV_VOID) {
    if (d->platform.trace)
      d->platform.trace(d->context, "VOID_PROPERTY_READ");
    return (lv_t){0};
  }
#ifdef DIRECTOR64_DEV_LENIENT
  // Development builds report every gap a run reaches instead of the first.
  script_error(d, "unimplemented property getter", name);
#else
  error(d, "unimplemented property getter", name);
#endif
  return (lv_t){0};
}
static void set_value(lv_runtime_t *r, const char *name, lv_t owner, lv_t value) {
  dg_runtime_t *d = r->context;
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  unsigned ln = lv_name_id(r, name);
  if (modern) {
    if(lv_type(owner)==LV_MEMBER||lv_type(owner)==LV_FIELD)ln=format_name_id(r,name);
    if((lv_type(owner)==LV_MEMBER||lv_type(owner)==LV_FIELD)&&ln==LN_LINEHEIGHT)ln=LN_FIXEDLINESPACE;
    if((lv_type(owner)==LV_MEMBER||lv_type(owner)==LV_FIELD) && ln==LN_HILITE) {
      const dg_member_t *m=dg_member(d,(uint32_t)lv_id(owner));
      if(m && m->type==7){dg_button_set_hilite(d,m->id,lv_truth(r,value));return;}
    }
    if((lv_type(owner)==LV_MEMBER||lv_type(owner)==LV_FIELD)&&format_member_set(d,(uint32_t)lv_id(owner),ln,value))return;
  }
  if (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD) {
    const dg_member_t *m = dg_member(d, (uint32_t)lv_id(owner));
    if (m && m->type == 12 &&
        (ln == LN_TEXT || ln == LN_FONT || ln == LN_FONTSIZE ||
         ln == LN_FONTSTYLE || ln == LN_FORECOLOR || ln == LN_COLOR ||
         ln == LN_BGCOLOR || ln == LN_BACKCOLOR)) {
      error(d, "rich text editing requires recovered layout styles", name);
      return;
    }
  }
  // A chunk put already rewrote the member's text and hands the member back
  // (op_chunk_set); storing it into its own text changes nothing.
  if (modern && (ln == LN_TEXT) && (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD) &&
      lv_type(value) == lv_type(owner) && lv_id(value) == lv_id(owner))
    return;
  if (d10 && lv_type(owner) == LV_SPRITE && lv_id(owner) >= 0 &&
      ((uint32_t)lv_id(owner) & DG_CHILD_SPRITE)) {
    film_child_set(d, ln, owner, value);
    return;
  }
  if (extended && d6_set(d, name, owner, value)) return;
  if (dg_p_d5(&d->profile) && d5_set(d,name,owner,value)) return;
  if (d10 && (swa_set(d,name,owner,value) || d10_set(d,name,owner,value))) return;
  if (lv_type(owner) == LV_VOID) {
    if (modern) {
      if (ln == LN_EXITLOCK) {
        d->exit_lock = lv_truth(r, value);
        return;
      }
      if (ln == LN_SEARCHCURRENTFOLDER) {
        d->search_current_folder = lv_truth(r, value);
        return;
      }
      if (ln == LN_SEARCHPATHS) {
        r->roots[0] = value;
        return;
      }
      if (ln == LN_STAGECOLOR) {
        unsigned color = (unsigned)lv_integer(r, value);
        d->stage_color = lv_type(value) == LV_COLOR || color > 255 || !dg_stage_palette(d)
                             ? color & 0xffffff
                             : dg_stage_palette(d)[color];
        return;
      }
    }
    if (ln == LN_TIMER) {
      d->timer = d->ticks - (uint32_t)lv_integer(r, value);
      return;
    }
    if (ln == LN_SEARCHPATH) {
      r->roots[0] = value;
      return;
    }
    if (extended && ((ln == LN_MOUSEDOWNSCRIPT) || (ln == LN_KEYDOWNSCRIPT))) {
      char *target = (ln == LN_MOUSEDOWNSCRIPT) ? d->mouse_down_script : d->key_down_script;
      if (strlen(lv_cstr(r, value)) >= 64) error(d, "input handler name", "capacity");
      else strcpy(target, lv_cstr(r, value));
      return;
    }
    if (ln == LN_MOUSEUPSCRIPT) {
      snprintf(d->mouse_up_script, sizeof(d->mouse_up_script), "%s",
               lv_cstr(r, value));
      return;
    }
    if (ln == LN_SOUNDLEVEL) {
      d->sound_level = lv_integer(r, value);
      return;
    }
    if (ln == LN_COLORDEPTH) {
      d->color_depth = lv_integer(r, value);
      return;
    }
    if (ln == LN_FLOATPRECISION) {
      d->float_precision = lv_integer(r, value);
      return;
    }
    if (ln == LN_CURSOR) {
      cursor_set(d, &d->cursor, value);
      return;
    }
    if (ln == LN_MOVIERATE) {
      if (lv_number(r, value) != 1)
        error(d, "unsupported movie rate", "value");
      return;
    }
  } else if (lv_type(owner) == LV_SPRITE) {
    // Original7.0.2: RGB color requires a color value; legacy foreColor
    // remains the numeric palette-index interface.
    if (dg_p_d7(&d->profile) && ln==LN_COLOR && lv_type(value)!=LV_COLOR) {
      script_error(d,"Color expected",name);
      return;
    }
    dg_sprite_t *s = sprite(d, owner);
    if (!s)
      return;
    dg_sprite_changed(d, (unsigned)lv_id(owner));
    if (ln == LN_PUPPET) {
      s->puppet = lv_truth(r, value);
      if (!s->puppet) { s->auto_mask = 0; s->moveable = false; }
      return;
    }
    if (ln == LN_CURSOR) {
      cursor_set(d, &s->cursor, value);
      return;
    }
    if (dg_p_cap_constraints(&d->profile) && ln == LN_CONSTRAINT) {
      if (lv_type(value) == LV_MEMBER) {
        for (unsigned i = 1; i < dg_p_sprite_limit(&d->profile); i++)
          if (d->sprites[i].value.member == (uint32_t)lv_id(value)) {
            s->constraint = (int32_t)i;
            break;
          }
      } else {
        s->constraint = lv_integer(r, value);
      }
      return;
    }
    if ((ln == LN_CASTNUM) || (ln == LN_MEMBERNUM) || (ln == LN_MEMBER)) {
      lv_t library = {0};
      // memberNum arithmetic keeps the sprite's current cast library. Explicit
      // multiplexed numbers and member references still select their own cast.
      if (dg_p_d7_or_d10(&d->profile) && (ln == LN_MEMBERNUM) &&
          lv_type(value) == LV_NUMBER && lv_integer(r,value) < 131072)
        library = lv_num(s->value.member ? member_cast(d, s->value.member) : 1);
      lv_t ref = reference(r, "member", value, library);
      set_member(s, (uint32_t)lv_id(ref));
      if (dg_p_d5(&d->profile))
        d5_media_init(d,s);
      if (modern)
        event_channel_changed(d, (unsigned)lv_id(owner));
      s->auto_mask |= DG_MEMBER;
      s->value.type = 16;
      const dg_member_t *m = dg_member(d, s->value.member);
      // Empty cast slots are legal and used by the source to hide sprites.
      if (!m || m->type == 4 || m->type == 6 || m->type == 11 || m->type == 14)
        s->value.type = 0;
      if (extended && m && m->type == 1 && (!m->width || !m->height))
        s->value.type = 0;
      if (m && !s->stretch && m->width && (!modern || !dg_button_kind(m))) {
        s->value.width = m->width;
        s->value.height = m->height;
      }
      return;
    }
    if (modern) {
      if (ln == LN_TYPE) {
        s->value.type = lv_integer(r, value);
        s->auto_mask |= DG_TYPE;
        return;
      }
      if (ln == LN_LOCZ) {
        s->value.loc_z = lv_integer(r, value);
        return;
      }
      if (ln == LN_ROTATION) {
        s->value.rotation = (int32_t)(lv_number(r, value) * 100);
        s->auto_mask |= DG_ROTATION;
        return;
      }
      if (ln == LN_SKEW) {
        s->value.skew = (int32_t)(lv_number(r, value) * 100);
        s->auto_mask |= DG_SKEW;
        return;
      }
      if (ln == LN_INK) {
        s->value.ink = lv_integer(r, value);
        s->auto_mask |= DG_INK;
        return;
      }
      if (ln == LN_FLIPH) {
        s->flip_h = lv_truth(r, value);
        return;
      }
      if (ln == LN_FLIPV) {
        s->flip_v = lv_truth(r, value);
        return;
      }
      if (ln == LN_SCRIPTINSTANCELIST) {
        r->roots[DG_BEHAVIOR_ROOT + lv_id(owner)] = value;
        event_channel_changed(d, (unsigned)lv_id(owner));
        return;
      }
      if (ln == LN_QUAD) {
        if (lv_type(value) != LV_LIST || lv_count(r, value) != 4) {
          error(d, "sprite quad", "requires four points");
          return;
        }
        for (unsigned i = 0; i < 4; i++) {
          lv_t point = lv_at(r, value, i + 1);
          if (lv_type(point) != LV_LIST || lv_count(r, point) != 2) {
            error(d, "sprite quad", "requires point coordinates");
            return;
          }
          s->quad[2 * i] = lv_number(r, lv_at(r, point, 1)) - s->value.x;
          s->quad[2 * i + 1] = lv_number(r, lv_at(r, point, 2)) - s->value.y;
        }
        s->custom_quad = true;
        s->stretch = true;
        s->auto_mask |= DG_SIZE | DG_POSITION | DG_ROTATION | DG_SKEW;
        return;
      }
      if (ln == LN_RECT) {
        // Anything but a rect leaves the sprite as it was (ScummVM ignores it).
        if ((lv_type(value) != LV_LIST && lv_type(value) != LV_PROPLIST) || lv_count(r, value) < 4)
          return;
        s->custom_quad = false;
        int l = lv_integer(r, lv_at(r, value, 1)),
            t = lv_integer(r, lv_at(r, value, 2));
        s->value.width = lv_integer(r, lv_at(r, value, 3)) - l;
        s->value.height = lv_integer(r, lv_at(r, value, 4)) - t;
        s->stretch = true;
        const dg_member_t *m = dg_member(d, s->value.member);
        s->value.x = l + (m && m->width ? m->reg_x * s->value.width / m->width
                                        : s->value.width / 2);
        s->value.y = t + (m && m->height ? m->reg_y * s->value.height / m->height
                                         : s->value.height / 2);
        s->auto_mask |= DG_SIZE | DG_POSITION;
        return;
      }
    }
    if (ln == LN_VISIBLE) {
      s->visible = lv_truth(r, value);
      return;
    }
    if (ln == LN_STRETCH) {
      s->stretch = lv_truth(r, value);
      return;
    }
    if (ln == LN_TRAILS) {
      s->trails = lv_truth(r, value);
      return;
    }
    if (ln == LN_MOVEABLESPRITE) {
      s->moveable = lv_truth(r, value);
      s->auto_mask |= DG_MOVEABLE;
      return;
    }
    if (ln == LN_LOC) {
      if (lv_type(value) == LV_NUMBER)
        set_position(d, s, lv_integer(r, value), lv_integer(r, value));
      else {
        int x = lv_integer(r, lv_at(r, value, 1));
        int y = lv_integer(r, lv_at(r, value, 2));
        set_position(d, s, x, y);
      }
      s->auto_mask |= DG_POSITION;
      return;
    }
    if (extended) {
      lv_t instance = behavior_property(d, (unsigned)lv_id(owner), name);
      if (lv_type(instance) == LV_INSTANCE) {lv_set(r, NULL, name, instance, value);return;}
    }
    int v = lv_integer(r, value);
    if (ln == LN_LOCH) {
      set_position(d, s, v, s->value.y);
      s->auto_mask |= DG_POSITION;
      return;
    }
    if (ln == LN_LOCV) {
      set_position(d, s, s->value.x, v);
      s->auto_mask |= DG_POSITION;
      return;
    }
    // blendLevel is blend on Director's 0..255 scale.
    if (d10 && ln == LN_BLENDLEVEL) {
      ln = LN_BLEND;
      v = v < 0 ? 0 : v > 255 ? 255 : v;
      v = (v * 100 + 127) / 255;
    }
    if (ln == LN_BLEND) {
      if (v < 0)
        v = 0;
      if (v > 100)
        v = 100;
      s->value.blend = v;
      s->auto_mask |= DG_BLEND;
      // Recovered scripts use blend 0 to hide, including copy-ink sprites.
      // Score amount/flags subsequently copy back independently.
      s->value.thickness |= DG_HAS_BLEND;
      return;
    }
    if (ln == LN_WIDTH) {
      s->value.width = v;
      s->stretch = true;
      s->auto_mask |= DG_WIDTH;
      return;
    }
    if (ln == LN_HEIGHT) {
      s->value.height = v;
      s->stretch = true;
      s->auto_mask |= DG_HEIGHT;
      return;
    }
    if (ln == LN_FORECOLOR || (modern && ln == LN_COLOR)) {
      s->value.fore = v;
      if (modern) {
        s->value.fore_rgb = (uint32_t)v & 0xffffff;
        if (lv_type(value) == LV_COLOR || v > 255)
          s->value.flags |= 16;
        else
          s->value.flags &= ~16;
      }
      s->auto_mask |= DG_FORE;
      return;
    }
    if (modern && ((ln == LN_BACKCOLOR) || (ln == LN_BGCOLOR))) {
      s->value.back = v;
      s->value.back_rgb = (uint32_t)v & 0xffffff;
      if (lv_type(value) == LV_COLOR || v > 255)
        s->value.flags |= 32;
      else
        s->value.flags &= ~32;
      s->auto_mask |= DG_BACK;
      return;
    }
    int l, t, rr, b;
    dg_bounds(d, (unsigned)lv_id(owner), &l, &t, &rr, &b);
    if (ln == LN_LEFT) {
      set_position(d, s, s->value.x + v - l, s->value.y);
      s->auto_mask |= DG_POSITION;
      return;
    }
    if (ln == LN_RIGHT) {
      set_position(d, s, s->value.x + v - rr, s->value.y);
      s->auto_mask |= DG_POSITION;
      return;
    }
    if (ln == LN_TOP) {
      set_position(d, s, s->value.x, s->value.y + v - t);
      s->auto_mask |= DG_POSITION;
      return;
    }
    if (ln == LN_BOTTOM) {
      set_position(d, s, s->value.x, s->value.y + v - b);
      s->auto_mask |= DG_POSITION;
      return;
    }
  } else if (modern && lv_type(owner) == LV_SOUND) {
    unsigned sound_max = dg_p_sound_channels(&d->profile);
    if ((ln == LN_VOLUME) && lv_id(owner) >= 1 && (unsigned)lv_id(owner) <= sound_max) {
      int volume = lv_integer(r, value);
      cancel_fade(d, lv_id(owner) - 1);
      d->channel_volume[lv_id(owner) - 1] = volume < 0     ? 0
                                        : volume > 255 ? 255
                                                       : volume;
      return;
    }
    // Löwenzahn 8's hidden-object picture pans its sounds after the sprite.
    if (d85 && (ln == LN_PAN) && lv_id(owner) >= 1 && (unsigned)lv_id(owner) <= sound_max) {
      int pan = lv_integer(r, value);
      d->channel_pan[lv_id(owner) - 1] = (int8_t)(pan < -100 ? -100 : pan > 100 ? 100 : pan);
      return;
    }
  } else if (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD) {
    // Text/font/color mutations do not change the sprite record itself.
    d->visual_revision++;
    if (dg_p_cap_text_box(&d->profile) &&
        text_box_set(d,ln,(uint32_t)lv_id(owner),value)) return;
    if (ln == LN_PATTERN) {
      const dg_member_t *m=dg_member(d,(uint32_t)lv_id(owner));
      int pattern=lv_integer(r,value);
      if(!m || m->type!=8 || pattern<1 || pattern>64) {error(d,"invalid shape pattern",name);return;}
      if(pattern>56 && !dg_shape_texture(d,m,(unsigned)pattern)) {error(d,"missing shape texture pattern asset",name);return;}
      int i=field(d,m->id);
      if(i>=0)d->field_patterns[i]=(uint8_t)pattern;
      return;
    }
    if (modern) {
      if (ln == LN_SCROLLTOP) {
        int i = field(d, (uint32_t)lv_id(owner)), scroll = lv_integer(r, value);
        if (i >= 0) d->field_scroll[i] = scroll < 0 ? 0 : scroll;
        return;
      }
      if (ln == LN_FONT) {
        int i = field(d, (uint32_t)lv_id(owner));
        const char *font = lv_cstr(r, value);
        if (strlen(font) >= 64) {
          error(d, "font name capacity", "exceeded");
          return;
        }
        if (i >= 0) {
          snprintf(d->field_fonts[i], sizeof(d->field_fonts[i]), "%s", font);
          d->field_font_changed[i] = true;
        }
        return;
      }
      if (ln == LN_FONTSIZE || ln == LN_ALIGNMENT || ln == LN_FONTSTYLE || ln == LN_BOXTYPE) {
        int i = field(d, (uint32_t)lv_id(owner));
        if (i < 0) return;
        if (ln == LN_FONTSIZE) {
          int size = lv_integer(r, value);
          if (size < 1 || size > 255) { error(d, "font size range", name); return; }
          d->field_sizes[i] = (uint8_t)size;d->field_size_changed[i]=true;
        } else if (ln == LN_ALIGNMENT) {
          const char *align = lv_cstr(r, value);
          d->field_align[i] = eq(align, "center") ? 2 : eq(align, "right") ? 3 : eq(align, "full") ? 4 : 1;
        } else if (ln == LN_FONTSTYLE) {
          if(lv_type(value)!=LV_LIST) {error(d,"fontStyle requires a style list",name);return;}
          unsigned face=0;
          for(unsigned n=1;n<=lv_count(r,value);n++) {
            const char *style=lv_cstr(r,lv_at(r,value,n));
            if(eq(style,"plain"))continue;
            if(eq(style,"bold"))face|=1;
            else if(eq(style,"italic"))face|=2;
            else if(eq(style,"underline"))face|=4;
            else if(eq(style,"strikeout"))face|=8;
            else {error(d,"unsupported text fontStyle",style);return;}
          }
          d->field_faces[i]=(uint8_t)face;d->field_face_changed[i]=true;
        } else if (d->platform.trace) {
          d->platform.trace(d->context,"TEXT_BOX_NATIVE_LAYOUT");
        }
        return;
      }
      if (ln == LN_LOOP) {
        const dg_member_t *m = dg_member(d, (uint32_t)lv_id(owner));
        if (!m || (m->type != 6 && (!d10 || (!dg_is_video(m) && m->source_xtra != 1)))) {
          error(d, "loop property requires sound or video member", name);
          return;
        }
        unsigned i = 0;
        while (i < d->loop_count && d->loop_members[i] != m->id)
          i++;
        if (i == d->loop_count) {
          if (i >= 64) {
            error(d, "sound member override capacity", "exceeded");
            return;
          }
          d->loop_members[d->loop_count++] = m->id;
        }
        d->loop_values[i] = lv_truth(r, value);
        return;
      }
    }
    if (ln == LN_PURGEPRIORITY)
      return; // Explicit preload hint: native cache has its own bounded policy.
    if (d10) {
      // Flash playback settings on a converted member. The conversion flattens
      // every Flash asset to a film timeline the score drives, so the exercise
      // stamps' authored settings describe what the port already does.
      if ((ln == LN_STATIC) || (ln == LN_PLAYBACKMODE) || (ln == LN_PAUSEDATSTART) ||
          (ln == LN_CLICKMODE) || (ln == LN_EVENTPASSMODE) || (ln == LN_OBEYSCOREROTATION) ||
          (ln == LN_FIXEDRATE) || (ln == LN_QUALITY) || (ln == LN_SCALEMODE))
        return;
      // Typographic refinements the native text renderer does not apply: it
      // lays out a converted bitmap font at the member's own metrics.
      if ((ln == LN_CHARSPACING) || (ln == LN_FIXEDLINESPACE) || (ln == LN_KERNING) ||
          (ln == LN_ANTIALIAS) || (ln == LN_ANTIALIASTHRESHOLD) || (ln == LN_MARGIN) ||
          (ln == LN_BOXDROPSHADOW) || (ln == LN_DROPSHADOW) || (ln == LN_BOTTOMSPACING))
        return;
      // Vector vertexList edits are handled by the owned imaging surface.
      if ((ln == LN_CLOSED) || (ln == LN_CURVATURE) ||
          (ln == LN_FLASHRECT) || (ln == LN_ORIGINPOINT))
        return;
      // A text member's colour is its foreground; on a converted bitmap or
      // vector member the authored fill and stroke describe artwork the
      // conversion already baked.
      if ((ln == LN_COLOR) || (ln == LN_STROKECOLOR) || (ln == LN_FILLCOLOR) ||
          (ln == LN_BGCOLOR) || (ln == LN_BACKCOLOR) || (ln == LN_STROKEWIDTH)) {
        const dg_member_t *text_member = dg_member(d, (uint32_t)lv_id(owner));
        if (!(ln == LN_COLOR) || !text_member ||
            (text_member->type != 3 && text_member->type != 7))
          return;
      }
    }
    if ((ln == LN_FORECOLOR) || (ln == LN_COLOR)) {
      int i = field(d, (uint32_t)lv_id(owner));
      if (i >= 0)
        r->roots[DG_FIELD_COLOR_ROOT + i] = value;
      return;
    }
    if (ln == LN_TEXT) {
      int i = field(d, (uint32_t)lv_id(owner));
      if (modern) {
        // Whole-text replacement retains the first character's tracking,
        // including source-only RSPC runs and live range edits (original 8.5).
        lv_t tracking;
        if(i>=0 && format_member_get(d,(uint32_t)lv_id(owner),LN_CHARSPACING,&tracking)) {
          int spacing=lv_integer(r,tracking);
          if(spacing || d->field_spacing_changed[i]) {
            d->field_char_spacing[i]=(int16_t)spacing;
            d->field_spacing_changed[i]=true;
          }
        }
        format_clear(d,(uint32_t)lv_id(owner));
      }
      if (i >= 0) {
        // TextCastMember::setField converts with Datum::asString. FILMSPIEL
        // assigns its numeric speed directly; the renderer needs stored text.
        if (lv_type(value) == LV_VOID)
          value = lv_text(r, "", false);
        else if (lv_type(value) != LV_STRING) {
          if (!lv_format(r, value, r->text_scratch, sizeof(r->text_scratch))) {
            error(d, "field text conversion exceeds capacity", name);
            return;
          }
          value = lv_text(r, r->text_scratch, false);
        }
        value=lv_text_utf8(r,value);
        r->roots[DG_FIELD_TEXT_ROOT + i] = value;
        if (modern) {
          d->field_text_changed[i] = true;
          if(d->field_spacing_changed[i]||d->field_line_space[i]>0) {
            const dg_member_t *m=dg_member(d,(uint32_t)lv_id(owner));
            const char *text=lv_cstr(r,value);
            if(m)(void)format_apply(d,m,0,format_units(text,strlen(text)),LN_CHARSPACING,lv_num(d->field_char_spacing[i]));
          }
        }
      }
      return;
    }
  }
  // Formatting member chunks uses private range references. Plain strings
  // have no retained member style.
  if (d10 && (lv_type(owner) == LV_STRING || lv_type(owner) == LV_SYMBOL) &&
      ((ln == LN_COLOR) || (ln == LN_FORECOLOR) || (ln == LN_CHARSPACING) || (ln == LN_FONT) ||
       (ln == LN_FONTSIZE) || (ln == LN_FONTSTYLE) || (ln == LN_BGCOLOR)))
    return;
  // The write twin of VOID_PROPERTY_READ: Löwenzahn 8's mountain game
  // hides sprites from a newGame that reaches them before their beginSprite
  // set the reference; that beginSprite hides them again.
  if (d85 && lv_type(owner) == LV_VOID) {
    if (d->platform.trace) d->platform.trace(d->context, "VOID_PROPERTY_WRITE");
    return;
  }
#ifdef DIRECTOR64_DEV_LENIENT
  script_error(d, "unimplemented property setter", name);
#else
  error(d, "unimplemented property setter", name);
#endif
}
const char *dg_basename(const char *path) {
  const char *base = path;
  for (; *path; path++)
    if (*path == '/' || *path == '\\' || *path == ':')
      base = path + 1;
  return base;
}
unsigned dg_frame_number(dg_runtime_t *d, lv_t value) {
  if (lv_type(value) == LV_NUMBER)
    return (unsigned)lv_integer(d->values, value);
  const char *name = lv_cstr(d->values, value);
  if (lv_type(value) == LV_SYMBOL &&
      (eq(name, "next") || eq(name, "previous") || eq(name, "loop"))) {
    unsigned current = 1, last = 1, next = 0, previous = 1;
    for (unsigned i = 0; i < d->movie->label_count; i++) {
      unsigned f = d->movie->labels[i].frame;
      if (f > last)
        last = f;
      if (f <= d->frame && f > current)
        current = f;
      if (f > d->frame && (!next || f < next))
        next = f;
    }
    for (unsigned i = 0; i < d->movie->label_count; i++) {
      unsigned f = d->movie->labels[i].frame;
      if (f < current && f > previous)
        previous = f;
    }
    return eq(name, "next")   ? (next ? next : last)
           : eq(name, "loop") ? current
                              : previous;
  }
  if (eq(name, "loop")) {
    // A real label named Loop wins over the built-in marker-relative name.
    for (unsigned i = 0; i < d->movie->label_count; i++)
      if (eq(d->movie->labels[i].name, name))
        return d->movie->labels[i].frame;
  }
  for (unsigned i = 0; i < d->movie->label_count; i++)
    if (eq(d->movie->labels[i].name, name))
      return d->movie->labels[i].frame;
  if (dg_p_d85(&d->profile)) {
    // Director warns and stays: Löwenzahn 8's login keeps sprites whose
    // leftover scripts go to labels no movie has.
    if (d->platform.trace) {
      char report[64];
      snprintf(report, sizeof(report), "LABEL_UNKNOWN %.40s", name);
      d->platform.trace(d->context, report);
    }
    return 0;
  }
  script_error(d, "unknown frame label", name);
  return 0;
}
static bool file_call(dg_runtime_t *d, const char *name, unsigned argc,
                      const lv_t *a, lv_t *out) {
  lv_runtime_t *r = d->values;
  // FileXtra's older global API uses zero for success/existence. Directory
  // entries include a trailing separator, as the retail profile scanners expect.
  if (argc == 1 && (eq(name, "directoryexists") || eq(name, "createdirectory"))) {
    *out = lv_num(d->platform.directory && d->platform.directory(
        d->context, lv_cstr(r, a[0]), eq(name, "createdirectory")) ? 0 : -1);
    return true;
  }
  if (argc == 1 && eq(name, "directorytolist")) {
    *out = (lv_t){0};
    if (d->platform.directory && !d->platform.directory(d->context, lv_cstr(r, a[0]), false))
      return true;
    *out = lv_list(r, 0, NULL, false);
    r->roots[DG_SCRATCH_ROOT] = *out;
    for (int i = 1; d->platform.nth_file; i++) {
      const char *entry = d->platform.nth_file(d->context, lv_cstr(r, a[0]), i);
      if (!entry || !*entry) break;
      lv_set_at(r, *out, (unsigned)i, lv_text(r, entry, false));
    }
    return true;
  }
  if (argc == 1 && eq(name, "fileexists")) {
    if(d->platform.file_exists){*out=lv_num(d->platform.file_exists(d->context,lv_cstr(r,a[0]))?0:-1);return true;}
    unsigned length = 0;
    char data[32768];
    *out = lv_num(d->platform.read_file && d->platform.read_file(
        d->context, lv_cstr(r, a[0]), data, sizeof(data), &length) ? 0 : -1);
    return true;
  }
  if (!strcmp(name, "fileio")) {
    if (argc != 3 || !eq(lv_cstr(r, a[0]), "mnew")) {
      error(d, "invalid FileIO", "constructor");
      return true;
    }
    const char *mode = lv_cstr(r, a[1]), *file = lv_cstr(r, a[2]);
    if (!d->platform.file_paths) file = basename_(file);
    if (strlen(file) >= sizeof(d->file_names[0])) {
      error(d, "invalid save filename", file);
      return true;
    }
    for (unsigned i = 0; i < 4; i++)
      if (!d->files[i].used) {
        dg_file_t *f = &d->files[i];
        memset(f, 0, sizeof(*f));
        snprintf(d->file_names[i], sizeof(d->file_names[i]), "%s", file);
        f->write = eq(mode, "write") || eq(mode, "append");
        f->append = eq(mode, "append");
        if (!f->write &&
            (!d->platform.read_file ||
             !d->platform.read_file(d->context, file, f->data, sizeof(f->data),
                                    &f->length)))
          return true;
        // Append creates an empty file when none exists, as the FileIO XObject
        // does. Existing content is read before the append position is chosen.
        if (f->append && d->platform.read_file)
          d->platform.read_file(d->context, file, f->data, sizeof(f->data), &f->length);
        f->used = true;
        f->position = f->append ? f->length : 0;
        *out = lv_make(LV_FILE, (int32_t)i);
        return true;
      }
    error(d, "save handle capacity", "exceeded");
    return true;
  }
  if (strcmp(name, "file_method"))
    return false;
  if (argc < 2 || lv_id(a[0]) < 0 || lv_id(a[0]) >= 4 || !d->files[lv_id(a[0])].used) {
    error(d, "invalid FileIO", "handle");
    return true;
  }
  dg_file_t *f = &d->files[lv_id(a[0])];
  const char *method = lv_cstr(r, a[1]);
  if (eq(method, "mdispose")) {
    if (f->write && (!d->platform.write_file ||
                     !d->platform.write_file(d->context, d->file_names[lv_id(a[0])],
                                             f->data, f->length))) {
      *out = lv_text(r, "FAIL", true);
      error(d, "save write failed", d->file_names[lv_id(a[0])]);
    }
    f->used = false;
    return true;
  }
  if (eq(method, "mreadline") || eq(method, "mreadfile")) {
    unsigned start = f->position;
    if (eq(method, "mreadfile"))
      f->position = f->length;
    else
      while (f->position < f->length && f->data[f->position] != '\r' &&
             f->data[f->position] != '\n')
        f->position++;
    unsigned end = f->position;
    char saved = f->data[end];
    f->data[end] = 0;
    *out = lv_bytes(r, f->data + start, end - start);
    f->data[end] = saved;
    if (f->position < f->length && f->data[f->position] == '\r')
      f->position++;
    if (f->position < f->length && f->data[f->position] == '\n')
      f->position++;
    return true;
  }
  if (eq(method, "mwritestring") && argc == 3 && f->write) {
    const char *text = lv_cstr(r, a[2]);
    size_t n = lv_byte_count(r, a[2]);
    if (n >= sizeof(f->data) - f->position) {
      error(d, "save file capacity", "exceeded");
      return true;
    }
    memcpy(f->data + f->position, text, n + 1);
    f->position += (unsigned)n;
    f->length = f->position;
    return true;
  }
  error(d, "unsupported FileIO method", method);
  return true;
}
// Native replacements for the selected game's documented FileIO and display
// helper calls. All file names are resolved by the game save adapter.
static bool d8_file_call(dg_runtime_t *d, const char *name, unsigned argc,
                         const lv_t *a, lv_t *out) {
  lv_runtime_t *r = d->values;
  if (!argc || lv_type(a[0]) != LV_FILE)
    return false;
  if (lv_id(a[0]) < 0 || lv_id(a[0]) >= 4 || !d->files[lv_id(a[0])].used) {
    error(d, "invalid FileIO", "handle");
    return true;
  }
  dg_file_t *f = &d->files[lv_id(a[0])];
  char *filename = d->file_names[lv_id(a[0])];
#define METHOD(s) eq(name, s)
  if (METHOD("status")) {
    *out = lv_num(f->status);
    return true;
  }
  if (METHOD("error")) {
    *out = lv_text(r, f->status ? "File unavailable" : "", false);
    return true;
  }
  if (METHOD("openfile") || METHOD("createfile")) {
    if (argc < 2) {
      error(d, "FileIO filename", name);
      return true;
    }
    const char *base = lv_cstr(r, a[1]);
    if (!d->platform.file_paths) base = basename_(base);
    if (!*base || strlen(base) >= sizeof(d->file_names[0])) {
      f->status = -37;
      return true;
    }
    snprintf(filename, sizeof(d->file_names[0]), "%s", base);
    f->position = f->length = 0;
    f->dirty = false;
    if (METHOD("createfile")) {
      f->status = d->platform.write_file &&
                          d->platform.write_file(d->context, filename, "", 0)
                      ? 0
                      : -37;
      f->opened = false;
    } else {
      f->opened = d->platform.read_file &&
                  d->platform.read_file(d->context, filename, f->data,
                                        sizeof(f->data) - 1, &f->length);
      if (dg_p_d10(&d->profile)) {
        // A file the port ships read-only (Birthday's XML), by its disc name.
        const char *folder = d->platform.data_folder ? d->platform.data_folder(d->context) : NULL;
        if (!f->opened && folder && d->platform.read_data) {
          char shipped[96];
          int n = snprintf(shipped, sizeof(shipped), "%s/%s", folder, basename_(filename));
          for (int i = (int)strlen(folder) + 1; i < n && i < (int)sizeof(shipped); i++)
            shipped[i] = (char)toupper((unsigned char)shipped[i]);
          f->opened = d->platform.read_data(d->context, shipped, f->data,
                                            sizeof(f->data) - 1, &f->length);
          // A long name the disc's primary volume truncates to 8.3.
          char *dot = strrchr(shipped, '.');
          char *stem = shipped + strlen(folder) + 1;
          if (!f->opened && dot && dot - stem > 8) {
            memmove(stem + 8, dot, strlen(dot) + 1);
            f->opened = d->platform.read_data(d->context, shipped, f->data,
                                              sizeof(f->data) - 1, &f->length);
          }
        }
      }
      f->status = f->opened ? 0 : -37;
      f->write = argc < 3 || lv_integer(r, a[2]) != 1;
      f->data[f->length] = 0;
    }
    *out = lv_num(f->status);
    return true;
  }
  if (METHOD("closefile") || METHOD("dispose")) {
    if (f->dirty &&
        (!d->platform.write_file ||
         !d->platform.write_file(d->context, filename, f->data, f->length)))
      f->status = -37;
    f->dirty = false;
    f->opened = false;
    if (METHOD("dispose"))
      f->used = false;
    *out = lv_num(f->status);
    return true;
  }
  if (METHOD("delete")) {
    f->status = d->platform.write_file &&
                        d->platform.write_file(d->context, filename, "", 0)
                    ? 0
                    : -37;
    f->opened = f->dirty = false;
    f->length = f->position = 0;
    *out = lv_num(f->status);
    return true;
  }
  if (METHOD("getlength")) {
    *out = lv_num(f->opened ? f->length : 0);
    return true;
  }
  if (METHOD("getposition")) {
    *out = lv_num(f->position);
    return true;
  }
  if (METHOD("setposition")) {
    int position = argc > 1 ? lv_integer(r, a[1]) : -1;
    if (position < 0 || (unsigned)position > f->length)
      f->status = -37;
    else
      f->position = position;
    *out = lv_num(f->status);
    return true;
  }
  if (METHOD("readfile") || METHOD("readline") || METHOD("readword") || METHOD("readchar")) {
    if (!f->opened) {
      *out = lv_text(r, "", false);
      return true;
    }
    unsigned begin = f->position;
    while (f->position < f->length) {
      char ch = f->data[f->position];
      if (METHOD("readchar")) { f->position++; break; }
      if (!METHOD("readfile") &&
          (ch == '\r' || ch == '\n' || (METHOD("readword") && ch == ' ')))
        break;
      f->position++;
    }
    unsigned end = f->position;
    char saved = f->data[end];
    f->data[end] = 0;
    *out = lv_bytes(r, f->data + begin, end - begin);
    f->data[end] = saved;
    if (!METHOD("readchar") && f->position < f->length && f->data[f->position] == '\r')
      f->position++;
    if (!METHOD("readchar") && f->position < f->length &&
        (f->data[f->position] == '\n' ||
         (METHOD("readword") && f->data[f->position] == ' ')))
      f->position++;
    return true;
  }
  if (METHOD("writestring")) {
    if (argc < 2 || !f->write) {
      f->status = -37;
      return true;
    }
    const char *text = lv_cstr(r, a[1]);
    size_t length = lv_byte_count(r, a[1]);
    if (length >= sizeof(f->data) - f->position) {
      error(d, "save file capacity", "exceeded");
      return true;
    }
    memcpy(f->data + f->position, text, length);
    f->position += length;
    if (f->length < f->position)
      f->length = f->position;
    f->data[f->length] = 0;
    f->dirty = true;
    f->opened = true;
    f->status = 0;
    *out = lv_num(0);
    return true;
  }
#undef METHOD
  return false;
}
// Keep sendSprite on the native continuation stack: a behavior may execute go
// and must resume before the sending handler continues. Locals root the original
// attachment list even if the target frame replaces its sprites.
static lv_flow_t send_sprite_step(lv_runtime_t *r, lv_frame_t *f) {
  dg_runtime_t *d = r->context;
  unsigned count = lv_type(f->locals[0]) == LV_LIST ? lv_count(r, f->locals[0]) : 0;
  const char *event = lv_cstr(r, f->locals[1]);
  while (f->pc < count) {
    lv_t instance = lv_at(r, f->locals[0], ++f->pc);
    d->current_event_sprite = (unsigned)lv_integer(r, f->locals[2]);
    if (lv_start_method(r, instance, event,
                        (unsigned)lv_integer(r, f->locals[4]), f->locals + 6)) {
      f->locals[5] = lv_num(2);
      return LV_CALL;
    }
  }
  d->current_event_sprite = (unsigned)lv_integer(r, f->locals[3]);
  if (!lv_truth(r, f->locals[5])) {
    f->locals[5] = lv_num(1);
    for (unsigned i = 0; i < d->loaded_count; i++)
      if (lv_start(r, d->loaded[i]->code, event, 0,
                   (unsigned)lv_integer(r, f->locals[4]), f->locals + 6)) {
        f->locals[5] = lv_num(2);
        return LV_CALL;
      }
  }
  // Nothing answered: VOID, not what an earlier call left behind.
  if (lv_integer(r, f->locals[5]) != 2) r->result = (lv_t){0};
  return LV_RETURN;
}
// sendAllSprites answers what the last behavior that answered returned
// (Löwenzahn 7's moor quiz collects its sprites' members that way).
static lv_flow_t send_all_step(lv_runtime_t *r, lv_frame_t *f) {
  dg_runtime_t *d = r->context;
  if (f->pc && lv_type(r->result) != LV_VOID) f->locals[LV_LOCALS - 1] = r->result;
  if (++f->pc >= dg_p_sprite_limit(&d->profile)) {
    r->result = f->locals[LV_LOCALS - 1];
    return LV_RETURN;
  }
  lv_t args[LV_LOCALS] = {lv_num(f->pc), f->locals[0]};
  unsigned count = (unsigned)lv_integer(r, f->locals[1]);
  memcpy(args + 2, f->locals + 2, count * sizeof(lv_t));
  return lv_invoke(r, f, "sendsprite", count + 2, args);
}
static const lv_handler_t send_all_handler = {
  .name = "dispatch", .kind = "MovieScript", .arguments = LV_LOCALS,
  .locals = LV_LOCALS, .step = send_all_step
};
static const lv_movie_t send_all_movie = {"<sendAllSprites>", 1, &send_all_handler,NULL, NULL, NULL, NULL, 0};
static const lv_handler_t send_sprite_handler = {
  .name = "dispatch", .kind = "MovieScript", .arguments = LV_LOCALS,
  .locals = LV_LOCALS, .step = send_sprite_step
};
static const lv_movie_t send_sprite_movie = {"<sendSprite>", 1, &send_sprite_handler,NULL, NULL, NULL, NULL, 0};
static bool call_value(lv_runtime_t *r, const char *name, unsigned argc,
                 const lv_t *a, lv_t *out, bool *yield) {
  unsigned ln = lv_name_id(r, name);
  dg_runtime_t *d = r->context;
  const bool modern = dg_p_modern(&d->profile);
  const bool extended = dg_p_extended(&d->profile);
  const bool d10 = dg_p_d10(&d->profile);
  const bool d85 = dg_p_d85(&d->profile);
  const unsigned sound_max = dg_p_sound_channels(&d->profile);
  if (d10) {
    if (window_tell(d, ln, argc, a)) return true;
    d = window_access_target(d, argc ? a[0] : (lv_t){0});
    if(d->window_parent && (ln==LN_SOUND_PLAYFILE || ln==LN_SOUNDBUSY ||
        ln==LN_PUPPETSOUND || ln==LN_SOUND_STOP || ln==LN_SOUND_FADEIN || ln==LN_SOUND_FADEOUT))
      d=sound_host(d);
  }
  if (modern && (ln==LN_HILITE_CHUNK||ln==LN_HILITE)) {
    if(argc!=1){error(d,"hilite argument count","expected one member or text range");return true;}
    return format_hilite(d,a[0]);
  }
  if (dg_user_files_call(d, name, argc, a, out, yield)) return true;
  // Window services take precedence over the D6 file-chooser guard.
  if (d10 && (swa_call(d,name,argc,a,out) || d10_call(d,name,argc,a,out))) return true;
  if (extended && d6_call(d, name, argc, a, out)) return true;
  if (dg_p_d5(&d->profile) && d5_call(d,name,argc,a,out)) return true;
#define N(i) lv_integer(r, a[i])
#define ARITY(n)                                                               \
  do {                                                                         \
    if (argc != (n)) {                                                         \
      error(d, "argument count", name);                                        \
      return true;                                                             \
    }                                                                          \
  } while (0)
  if (modern) {
    if (d8_file_call(d, name, argc, a, out))
      return true;
    if (ln == LN_SCROLLBYLINE) {
      ARITY(2);
      d->visual_revision++;
      const dg_member_t *m = dg_member(d, (uint32_t)lv_id(a[0]));
      int i = field(d, (uint32_t)lv_id(a[0]));
      int line = m && m->text_style ? m->text_style->line_height : 12;
      if (i >= 0) {
        int64_t scroll = d->field_scroll[i] + (int64_t)N(1) * line;
        d->field_scroll[i] = scroll < 0 ? 0 : scroll > 65535 ? 65535 : (int)scroll;
      }
      return true;
    }
    if (dg_p_cap_keyboard(&d->profile) && ln == LN_KEYPRESSED) {
      ARITY(1);
      bool down = false;
      if (lv_type(a[0]) == LV_NUMBER) {
        int code = N(0);
        down = code >= 0 && code < 128 &&
               (d->keys_down[code >> 5] & (UINT32_C(1) << (code & 31)));
      } else if (lv_type(a[0]) == LV_STRING) {
        const unsigned char *key = (const unsigned char *)lv_cstr(r, a[0]);
        if (key[0] && !key[1])
          for (unsigned code = 0; code < 128; code++)
            if ((d->keys_down[code >> 5] & (UINT32_C(1) << (code & 31))) &&
                tolower(d->key_chars[code]) == tolower(key[0]))
              down = true;
      } else {
        error(d, "keyPressed argument", "requires a character or key code");
      }
      *out = lv_num(down);
      return true;
    }
    if (ln == LN_CASTLIB) {
      ARITY(1);
      *out = reference(r, "castlib", a[0], (lv_t){0});
      return true;
    }
    if (extended && ln == LN_SENDALLSPRITES) {
      if (!argc || argc > LV_LOCALS - 5) {error(d, "sendAllSprites arguments", "capacity");return true;}
      lv_t args[LV_LOCALS] = {a[0], lv_num(argc - 1)};
      memcpy(args + 2, a + 1, (argc - 1) * sizeof(lv_t));
      lv_start(r, &send_all_movie, "dispatch", 0, argc + 1, args);
      return true;
    }
    if (ln == LN_SENDSPRITE) {
      if (argc < 2 || argc > LV_LOCALS) {
        error(d, "sendSprite arguments", name);
        return true;
      }
      // Channel zero is legal (no attached behavior, with movie fallback).
      // A nonexistent channel has no receiver and returns VOID, as b_sendSprite.
      // Dynamic sprite tells forward their sprite value as the receiver.
      const long send_channel = (d10 && lv_type(a[0]) == LV_SPRITE) ? lv_id(a[0]) : N(0);
      if (send_channel < 0 || (unsigned long)send_channel >= dg_p_sprite_limit(&d->profile)) {
        *out = (lv_t){0}; return true;
      }
      char event[80];
      const char *source = lv_cstr(r, a[1]);
      if (strlen(source) >= sizeof(event)) {
        error(d, "sendSprite event capacity", name);
        return true;
      }
      unsigned length = (unsigned)strlen(source);
      for (unsigned i = 0; i <= length; i++)
        event[i] = (char)tolower((unsigned char)source[i]);
      unsigned channel = (unsigned)send_channel, previous = d->current_event_sprite;
      lv_t list = r->roots[DG_BEHAVIOR_ROOT + channel];
      // sendSprite(0, …) addresses the frame behavior. Where the span attached
      // instances the ordinary path below reaches them; a frame script with no
      // behavior attached still answers on its cast script, before any movie
      // fallback.
      if (d10 && !channel && (lv_type(list) != LV_LIST || !lv_count(r, list)) &&
          d->score[0].script) {
        uint32_t frame_member = d->score[0].script;
        const dg_movie_t *frame_movie = dg_loaded(d, DG_ID_FILE(frame_member));
        unsigned frame_cast = DG_ID_CAST(frame_member);
        if (frame_movie && frame_cast && frame_cast <= frame_movie->cast_count) {
          d->current_event_sprite = 0;
          if (lv_start_cast_args(r, frame_movie->code, event,
                                 frame_member & 65535,
                                 frame_movie->casts[frame_cast - 1].name,
                                 argc - 2, a + 2)) {
            *out = (lv_t){0};
            return true;
          }
          d->current_event_sprite = previous;
        }
      }
      if (extended) {
        if (argc > LV_LOCALS - 4) {
          error(d, "sendSprite arguments", "continuation capacity");
          return true;
        }
        lv_t args[LV_LOCALS] = {list, a[1], lv_num(channel), lv_num(previous),
                               lv_num(argc - 2), lv_num(r->depth && r->frames[r->depth - 1].movie == &send_all_movie)};
        memcpy(args + 6, a + 2, (argc - 2) * sizeof(lv_t));
        lv_start(r, &send_sprite_movie, "dispatch", 0, argc + 4, args);
        return true;
      }
      bool handled = false;
      // sendSprite calls every attached behavior synchronously, as in D8. The
      // recovered LO/RS handlers do not yield; lv_call_method enforces its bound.
      unsigned count = lv_type(list) == LV_LIST ? lv_count(r, list) : 0;
      for (unsigned i = 1; i <= count && !r->failed; i++) {
        lv_t instance = lv_at(r, list, i);
        lv_t script = lv_type(instance) == LV_INSTANCE
                          ? lv_get(r, NULL, "script", instance) : instance;
        const lv_movie_t *owner = NULL;
        if (!resolve_script(r, script, event, &owner))
          continue;
        d->current_event_sprite = channel;
        *out = lv_call_method(r, r->depth ? &r->frames[r->depth - 1] : NULL,
                               event, instance, argc - 2, a + 2);
        handled = true;
      }
      d->current_event_sprite = previous;
      if (!handled) {
        const lv_movie_t *owner = d->movie->code;
        const lv_handler_t *h = lv_find(r, owner, event, 0);
        for (unsigned i = 1; !h && i < d->loaded_count; i++) {
          owner = d->loaded[i]->code;
          h = lv_find(r, owner, event, 0);
        }
        if (h) {
          lv_frame_t caller = {.movie = owner};
          *out = lv_call(r, &caller, event, argc - 2, a + 2);
        }
      }
      return true;
    }
    if ((ln == LN_PRELOAD) && argc && lv_type(a[0]) == LV_MEMBER) {
      *out = lv_num(0);
      return true;
    }
    // Object methods use milliseconds; the legacy sound commands use ticks.
    if (ln == LN_BREAKLOOP && argc == 1 && lv_type(a[0]) == LV_SOUND) {
      int channel = lv_id(a[0]);
      if (channel < 1 || (unsigned)channel > sound_max)
        error(d, "audio channel", name);
      else if (!d->platform.sound_break_loop)
        error(d, "sound loop release service unavailable", name);
      else d->platform.sound_break_loop(d->context, (unsigned)channel - 1);
      return true;
    }
    if ((ln == LN_FADEIN || ln == LN_FADEOUT || ln == LN_FADETO) &&
        argc && lv_type(a[0]) == LV_SOUND) {
      unsigned minimum = ln == LN_FADETO ? 2 : 1;
      int channel = lv_id(a[0]);
      if (argc < minimum || argc > minimum + 1 ||
          channel < 1 || (unsigned)channel > sound_max) {
        error(d, "audio fade arguments", name);
        return true;
      }
      int ms = argc > minimum ? N(minimum) : 1000;
      if (ms < 0) {
        error(d, "audio fade range", name);
        return true;
      }
      unsigned ch = (unsigned)channel - 1, current = d->channel_volume[ch];
      int target = ln == LN_FADETO ? N(1) : ln == LN_FADEIN ? (int)current : 0;
      target = target < 0 ? 0 : target > 255 ? 255 : target;
      start_fade(d, ch, ln == LN_FADEIN ? 0 : current, (unsigned)target,
                 (uint32_t)(((uint64_t)ms * 60 + 999) / 1000), false);
      return true;
    }
    if (ln == LN_SOUND_FADEOUT || ln == LN_SOUND_FADEIN) {
      if (argc < 1 || argc > 2) {
        error(d, "audio fade arguments", name);
        return true;
      }
      int channel = N(0),
          duration = argc > 1 ? N(1) : (int)(900 / (d->tempo ? d->tempo : 30));
      if (channel < 1 || (unsigned)channel > sound_max || duration < 0) {
        error(d, "audio fade range", name);
        return true;
      }
      unsigned ch = channel - 1;
      cancel_fade(d, ch);
      unsigned volume = d->channel_volume[ch];
      start_fade(d, ch, ln == LN_SOUND_FADEIN ? 0 : volume,
                 ln == LN_SOUND_FADEIN ? volume : 0, (uint32_t)duration,
                 ln == LN_SOUND_FADEOUT);
      return true;
    }
    if (ln == LN_SOUND) {
      ARITY(1);
      int channel = N(0);
      if (channel < 1 || (unsigned)channel > sound_max)
        error(d, "audio channel", name);
      *out = lv_make(LV_SOUND, channel);
      return true;
    }
    if ((ln == LN_STOP) && argc == 1 && lv_type(a[0]) == LV_SOUND) {
      unsigned ch = (unsigned)lv_id(a[0]) - 1;
      if (ch >= sound_max) {
        error(d, "audio channel", name);
        return true;
      }
      cancel_fade(d, ch);
      d->sounds[ch] = 0;
      d->sound_puppet[ch] = false;
      d->sound_serial[ch]++;
      // stop() keeps what is still queued for the next play().
      if (d85)
        d->sound_chain[ch] = false;
      play_member(d, ch, NULL);
      return true;
    }
    if (ln == LN_XTRA) {
      ARITY(1);
      const char *xtra = lv_type(a[0]) == LV_NUMBER ? "" : lv_cstr(r, a[0]);
      int id = lv_type(a[0]) == LV_NUMBER
                   ? (int)native_xtra_index(&d->profile, (unsigned)lv_integer(r, a[0]))
               : eq(xtra, "fileio")                    ? 1
               : eq(xtra, "glu32")                     ? 2
               : (d85 && eq(xtra, "xmlparser"))        ? 3
               : (d85 && eq(xtra, "vlist"))            ? 4
               : (d85 && eq(xtra, "amplitude"))        ? 5
                                                       : 0;
      if (id < 1 || id > (d10 ? 6 : 2))
        id = 0;
      if (!id) {
        if (d10) {
          // Authored code probes optional Xtras and tolerates their absence
          // through objectp guards; answer VOID instead of failing.
          char text[96];
          snprintf(text, sizeof(text), "XTRA_UNAVAILABLE %.64s", xtra);
          if (d->platform.trace) d->platform.trace(d->context, text);
          *out = (lv_t){0};
          return true;
        }
        error(d, "unsupported Xtra", xtra);
      }
      *out = lv_make(LV_XTRA, id);
      return true;
    }
    // A vList file object (Löwenzahn 8 and Optik keep their preferences in
    // one): a property list naming the save file read() and write() use.
    if (d85 && (ln == LN_NEW) && argc == 2 && lv_type(a[0]) == LV_XTRA && lv_id(a[0]) == 4) {
      lv_t pairs[2] = {lv_symbol(r, "vlistfile"), lv_text(r, d10_path_base(lv_cstr(r, a[1])), false)};
      *out = lv_list(r, 2, pairs, true);
      return true;
    }
    if ((ln == LN_NEW) && argc == 1 && lv_type(a[0]) == LV_XTRA) {
      // An XML parser object: a property list parseString fills (d10.inc).
      if (d85 && lv_id(a[0]) == 3) {
        lv_t pairs[4] = {lv_symbol(r, "child"), lv_list(r, 0, NULL, false),
                         lv_symbol(r, "xmlerror"), (lv_t){0}};
        *out = lv_list(r, 4, pairs, true);
        return true;
      }
      if (lv_id(a[0]) == 2) {
        *out = a[0];
        return true;
      }
      // The Amplitude Xtra keeps one curve; its object is the Xtra itself.
      if (d85 && lv_id(a[0]) == 5) {
        d->amp_resolution = 15;
        *out = a[0];
        return true;
      }
      if (lv_id(a[0]) == 1) {
        for (unsigned i = 0; i < 4; i++)
          if (d->files[i].used && !d->files[i].opened && !d->files[i].dirty &&
              !lv_has_reference(r, LV_FILE, (int32_t)i))
            d->files[i].used = false;
        for (unsigned i = 0; i < 4; i++)
          if (!d->files[i].used) {
            memset(&d->files[i], 0, sizeof(d->files[i]));
            d->files[i].used = true;
            *out = lv_make(LV_FILE, (int32_t)i);
            return true;
          }
        error(d, "save handle capacity", "exceeded");
        return true;
      }
    }
    if (ln == LN_GLUREGISTER) {
      ARITY(1);
      *out = lv_num(0);
      return true;
    }
    if (d85) {
      // Amplitude Xtra lip sync (Löwenzahn 8's dog quiz, the Adventskalender):
      // registration succeeds, ampSetCurve takes the authored loudness list for
      // a sound channel and ampValue reads it at the channel's position.
      if ((ln == LN_AMPREGISTER) || (ln == LN_GETAMPERROR)) {
        *out = ln == LN_AMPREGISTER ? lv_num(0) : lv_text(r, "", false);
        return true;
      }
      if ((ln == LN_AMPSETCURVE) && argc >= 3 && lv_type(a[0]) == LV_XTRA && lv_id(a[0]) == 5) {
        r->roots[DG_AMP_ROOT] = a[1];
        int channel = lv_integer(r, a[2]);
        d->amp_channel = (uint16_t)(channel >= 1 && (unsigned)channel <= sound_max ? channel : 0);
        *out = lv_num(0);
        return true;
      }
    }
    if (ln == LN_GLUNEW) {
      ARITY(7);
      if (lv_type(a[0]) != LV_XTRA || lv_id(a[0]) != 2 ||
          !eq(lv_cstr(r, a[2]), "initdisplay"))
        error(d, "unsupported GLU entry", name);
      *out = lv_num(0);
      return true;
    }
    if ((ln == LN_GLUCALL) || (ln == LN_GLUGETLASTERROR)) {
      ARITY(1);
      *out = lv_num(0);
      return true;
    }
    if (ln == LN_GLUGETERRORSTRING) {
      ARITY(2);
      *out = lv_text(r, "", false);
      return true;
    }
    if (ln == LN_BADISKINFO) {
      ARITY(2);
      if (!eq(lv_cstr(r, a[1]), "type"))
        error(d, "unsupported disk information", name);
      *out = lv_text(r, eq(lv_cstr(r, a[0]), "d") ? "CD-ROM" : "Unknown", false);
      return true;
    }
    if (ln == LN_BASETDISPLAY) {
      *out = lv_num(1);
      return true;
    }
    if (ln == LN_ALERT) {
      ARITY(1);
      if (d->platform.trace)
        d->platform.trace(d->context, lv_cstr(r, a[0]));
      return true;
    }
    // An authoring-time diagnostic: the shipped projector had no debug Xtra,
    // so the message reached nobody. It stays a trace, never a stage dialog.
    if (d10 && (ln == LN_DEBUGALERT) && argc == 1) {
      if (d->platform.trace) {
        char text[192];
        snprintf(text, sizeof(text), "DEBUG_ALERT %s", lv_cstr(r, a[0]));
        d->platform.trace(d->context, text);
      }
      return true;
    }
  }
  if (file_call(d, name, argc, a, out))
    return true;
  if (ln == LN_STARTTIMER) {
    ARITY(0);
    d->timer = d->ticks;
    return true;
  }
  if (ln == LN_UPDATESTAGE) {
    ARITY(0);
    // Director 6 updates the stage synchronously; it does not wait a timer
    // tick per object. The platform displays the latest stage when ready.
    if (d10)
      dg_films_present(d, true);
    dg_update_stage(d);
    if (begin_transition(d)) *yield = true;
    return true;
  }
  if (ln == LN_DELAY) {
    ARITY(1);
    int delay = N(0);
    if (delay < 0) {
      error(d, "negative delay", name);
      return true;
    }
    d->resume_tick = d->ticks + (unsigned)delay;
    *yield = true;
    return true;
  }
  if (extended) {
    // label("name"): the labelled frame, zero when absent (Christmas' door 4
    // probes its own labels this way).
    if ((ln == LN_LABEL) && argc == 1 && (lv_type(a[0]) == LV_STRING || lv_type(a[0]) == LV_SYMBOL)) {
      unsigned frame = 0;
      for (unsigned i = 0; i < d->movie->label_count; i++)
        if (eq(d->movie->labels[i].name, lv_cstr(r, a[0]))) frame = d->movie->labels[i].frame;
      *out = lv_num((int32_t)frame);
      return true;
    }
    // label(n) with a number is marker(n): Optik's lexicon goes to
    // label(-1) + 2.
    if ((ln == LN_MARKER) || ((ln == LN_LABEL) && argc == 1 && lv_type(a[0]) == LV_NUMBER)) {
      ARITY(1);
      if (lv_type(a[0]) == LV_STRING || lv_type(a[0]) == LV_SYMBOL) {
        if (d10) {
          // Authored existence probes branch on marker(name); an absent label
          // answers zero under Director MX, never an alert.
          const char *label = lv_cstr(r, a[0]);
          for (unsigned i = 0; i < d->movie->label_count; i++)
            if (eq(d->movie->labels[i].name, label)) {
              *out = lv_num(d->movie->labels[i].frame);
              return true;
            }
          *out = lv_num(0);
          return true;
        }
        *out = lv_num(frame_number(d, a[0])); return true;
      }
      int index = -1, count = (int)d->movie->label_count, delta = N(0);
      for (int i = 0; i < count; i++)
        if (d->movie->labels[i].frame <= d->frame) index = i;
      if (!count || (index < 0 && !delta)) {*out = lv_num(0);return true;}
      int64_t target = (int64_t)index + delta;
      target = target < 0 ? 0 : target >= count ? count - 1 : target;
      *out = lv_num(d->movie->labels[target].frame); return true;
    }
  }
  if (d10 && (ln == LN_GOTOMOVIE) && argc == 1) {
    snprintf(d->next_movie, sizeof(d->next_movie), "%s", basename_(lv_cstr(r, a[0])));
    snprintf(d->next_movie_path, sizeof(d->next_movie_path), "%s", lv_cstr(r, a[0]));
    char *dot = strrchr(d->next_movie, '.');
    if (dot && eq(dot, ".dir")) memcpy(dot, ".DXR", 5);
    // The corpus navigates by bare movie stems; registered names carry .DXR.
    if (!dot && strlen(d->next_movie) + 4 < sizeof(d->next_movie))
      strcat(d->next_movie, ".DXR");
    d->next_movie_label[0] = 0;
    d->next_movie_frame = 1;
    *yield = true;
    return true;
  }
  if (ln == LN_GO) {
    if (argc < 1 || argc > 2) {
      error(d, "go arguments", name);
      return true;
    }
    if (argc == 2) {
      snprintf(d->next_movie, sizeof(d->next_movie), "%s",
               basename_(lv_cstr(r, a[1])));
      if (d10)
        snprintf(d->next_movie_path, sizeof(d->next_movie_path), "%s", lv_cstr(r, a[1]));
      char *extension = strrchr(d->next_movie, '.');
      if (extension && eq(extension, ".dir")) memcpy(extension, ".DXR", 5);
      if (modern) {
        d->next_movie_label[0]=0;
        if(lv_type(a[0])==LV_STRING || lv_type(a[0])==LV_SYMBOL) {
          snprintf(d->next_movie_label,sizeof(d->next_movie_label),"%s",lv_cstr(r,a[0]));
          d->next_movie_frame=1;
        } else {
          d->next_movie_frame = (unsigned)N(0);
        }
      } else {
        d->next_movie_frame = (unsigned)N(0);
      }
    } else
      d->next_frame = frame_number(d, a[0]);
    // A handler run for its value (success = call(#dragNow, obj) in
    // Birthday's event relay) cannot suspend: its go takes effect when the
    // service loop next runs, as Director's does after the handler.
    *yield = d85 ? !r->atomic_depth : true;
    return true;
  }
  if (d85) {
    // play movie: go to it, remembering where play done comes back to.
    if ((ln == LN_PLAY_MOVIE) && argc == 1 && d->movie) {
      if (d->play_depth == 4) {
        memmove(d->play_return[0], d->play_return[1], sizeof(d->play_return[0]) * 3);
        memmove(&d->play_return_frame[0], &d->play_return_frame[1], sizeof(d->play_return_frame[0]) * 3);
        d->play_depth--;
      }
      snprintf(d->play_return[d->play_depth], sizeof(d->play_return[0]), "%s", d->movie->code->name);
      d->play_return_frame[d->play_depth++] = d->frame;
      return call(r, "gotomovie", 1, a, out, yield);
    }
    if ((ln == LN_PLAY_DONE) && !argc && d->play_depth) {
      d->play_depth--;
      snprintf(d->next_movie, sizeof(d->next_movie), "%s", d->play_return[d->play_depth]);
      d->next_movie_path[0] = 0;
      d->next_movie_label[0] = 0;
      d->next_movie_frame = d->play_return_frame[d->play_depth];
      *yield = true;
      return true;
    }
  }
  if (ln == LN_PLAY_MOVIE) {
    ARITY(1);
    error(d, "nested movie needs continuation stack", lv_cstr(r, a[0]));
    return true;
  }
  // play done with nothing played does nothing (Christmas' DAG01 has a
  // leftover button that says it).
  if (ln == LN_PLAY_DONE) {
    ARITY(0);
    return true;
  }
  if (ln == LN_QUIT) {
    d->quit = true;
    return true;
  }
  if (ln == LN_CURSOR) {
    ARITY(1);
    cursor_set(d, &d->cursor, a[0]);
    return true;
  }
  if (ln == LN_PUPPETTEMPO) {
    ARITY(1);
    int tempo = N(0);
    if (tempo < 0 || (unsigned)tempo > dg_p_max_tempo(&d->profile)) {
      error(d, "unsupported puppet tempo", name);
      return true;
    }
    d->puppet_tempo = (unsigned)tempo;
    return true;
  }
  if (ln == LN_PUPPETSPRITE) {
    ARITY(2);
    if (d10 && lv_type(a[0]) == LV_SPRITE && lv_id(a[0]) >= 0 &&
        ((uint32_t)lv_id(a[0]) & DG_CHILD_SPRITE)) {
      film_child_set(d, LN_PUPPET, a[0], a[1]);
      return true;
    }
    int index = N(0);
    dg_sprite_t *s = sprite(d, lv_make(LV_SPRITE, index));
    if (s) {
      dg_sprite_changed(d, (unsigned)index);
      bool old = s->puppet;
      s->puppet = lv_truth(r, a[1]);
      if (!s->puppet) {
        s->auto_mask = 0;
        if (old && index > 0) {
          apply(s, &d->score[index + 5], DG_ALL);
          if (d10)
            set_member(s, d10_swap_member(d, s->value.member));
        }
      }
      if (modern)
        event_channel_changed(d, (unsigned)index);
    }
    return true;
  }
  if (ln == LN_ROLLOVER) {
    ARITY(1);
    int index = N(0), l, t, rr, b;
    if (index == 0) {
      *out = lv_num(dg_hit(d, d->mouse_x, d->mouse_y));
      return true;
    }
    dg_bounds(d, (unsigned)index, &l, &t, &rr, &b);
    *out = lv_num(d->mouse_x >= l && d->mouse_x < rr && d->mouse_y >= t &&
                  d->mouse_y < b);
    return true;
  }
  if (ln == LN_SOUNDBUSY) {
    ARITY(1);
    int ch = N(0);
    if (ch < 1 || (unsigned)ch > sound_max) {
      error(d, "audio channel", name);
      return true;
    }
    *out = lv_num(d->platform.sound_busy &&
                  d->platform.sound_busy(d->context, (unsigned)ch - 1));
    return true;
  }
  if ((ln == LN_PUPPETSOUND) || (ln == LN_SOUND_STOP)) {
    if (argc < 1 || argc > 2) {
      error(d, "audio arguments", name);
      return true;
    }
    int ch = (argc == 2 || (ln == LN_SOUND_STOP)) ? N(0) : 1;
    if (ch < 1 || (unsigned)ch > sound_max) {
      error(d, "audio channel", name);
      return true;
    }
    uint32_t id = 0;
    if (!(ln == LN_SOUND_STOP)) {
      lv_t ref = reference(r, "member", a[argc - 1], (lv_t){0});
      id = (uint32_t)lv_id(ref);
    }
    const dg_member_t *m = dg_member(d, id);
    if (id && (!m || m->type != 6)) {
      // Director ignores references to empty/non-sound cast slots. The disc
      // contains live examples (MALAR's music toggle, BRODER's padded result).
      // Missing converted files for an actual sound remain fatal in the
      // adapter.
      if (d->platform.trace) {
        char text[80];
        snprintf(text, sizeof(text), "EMPTY_SOUND_REFERENCE member=%lu",
                 (unsigned long)id);
        d->platform.trace(d->context, text);
      }
      return true;
    }
    if (modern)
      cancel_fade(d, ch - 1);
    d->sounds[ch - 1] = id;
    d->sound_serial[ch - 1]++;
    d->sound_puppet[ch - 1] = id != 0;
    play_member(d, (unsigned)ch - 1, m);
    return true;
  }
  if (ln == LN_SPRITEBOX) {
    ARITY(5);
    int index = N(0);
    dg_sprite_t *s = sprite(d, lv_make(LV_SPRITE, index));
    if (s) {
      dg_sprite_changed(d, (unsigned)index);
      int l = N(1), t = N(2), rr = N(3), b = N(4);
      s->value.width = rr - l;
      s->value.height = b - t;
      s->stretch = true;
      s->auto_mask |= DG_SIZE | DG_POSITION;
      const dg_member_t *m = dg_member(d, s->value.member);
      s->value.x = l + (m && m->width ? m->reg_x * s->value.width / m->width
                                      : s->value.width / 2);
      s->value.y = t + (m && m->height ? m->reg_y * s->value.height / m->height
                                       : s->value.height / 2);
    }
    return true;
  }
  if ((ln == LN_WITHIN) || (ln == LN_INTERSECTS)) {
    ARITY(2);
    int al, at, ar, ab, bl, bt, br, bb;
    if (lv_type(a[0]) == LV_LIST) {
      al = ar = lv_integer(r, lv_at(r, a[0], 1));
      at = ab = lv_integer(r, lv_at(r, a[0], 2));
    } else
      dg_bounds(d, (unsigned)N(0), &al, &at, &ar, &ab);
    if (lv_type(a[1]) == LV_LIST) {
      bl = lv_integer(r, lv_at(r, a[1], 1));
      bt = lv_integer(r, lv_at(r, a[1], 2));
      br = lv_integer(r, lv_at(r, a[1], 3));
      bb = lv_integer(r, lv_at(r, a[1], 4));
    } else
      dg_bounds(d, (unsigned)N(1), &bl, &bt, &br, &bb);
    *out = lv_num((ln == LN_WITHIN) ? al >= bl && at >= bt && ar <= br && ab <= bb
                               : al < br && ar > bl && at < bb && ab > bt);
    return true;
  }
  if (ln == LN_GETNTHFILENAMEINFOLDER) {
    ARITY(2);
    const char *name =
        d->platform.nth_file
            ? d->platform.nth_file(d->context, lv_cstr(r, a[0]), N(1))
            : "";
    *out = lv_text(r, name ? name : "", false);
    return true;
  }
  if (ln == LN_OPENXLIB || eq(name, "closexlib")) {
    ARITY(1);
    if (!eq(basename_(lv_cstr(r, a[0])), "fileio") &&
        !eq(basename_(lv_cstr(r, a[0])), "filextra"))
      error(d, "unsupported external library", lv_cstr(r, a[0]));
    return true;
  }
  if (ln == LN_UNLOAD) {
    if (argc > 2) error(d, "unload arguments", "range");
    return true; // Frame cache hint; packaged media uses the bounded host cache.
  }
  if ((ln == LN_PRELOADCAST) || (ln == LN_PRELOADMEMBER))
    return true; // Bounded asset-cache policy replaces memory hints.
  if (ln == LN_NOTHING) {
    ARITY(0);
    return true;
  }
  if (ln == LN_BEEP) {
    if (d->platform.trace)
      d->platform.trace(d->context, "BEEP");
    return true;
  }
  if (ln == LN_PUPPETPALETTE) {
    if(argc<1 || argc>3){error(d,"puppetPalette arguments","expected palette[,speed[,frames]]");return true;}
    if(lv_type(a[0])==LV_NUMBER && lv_integer(r,a[0])==0) {
      d->palette_puppet=false;
      (void)palette_command(d,d->score[5].member,true);
      return true;
    }
    uint32_t id=0;
    if(lv_type(a[0])==LV_MEMBER)id=(uint32_t)lv_id(a[0]);
    else {
      const char *palette=lv_cstr(r,a[0]);
      id=eq(palette,"System - Win") ? 0xff9a : eq(palette,"System - Mac") ? 0xffff : eq(palette,"Grayscale") ? 0xfffd : 0;
      if(!id) {
        lv_t member=reference(r,"member",a[0],(lv_t){0});
        id=(uint32_t)lv_id(member);
      }
    }
    if(id && palette_command(d,id,false))d->palette_puppet=true;
    return true;
  }
  if (ln == LN_PUPPETTRANSITION)
    return puppet_transition(d, argc, a);

  // An unrecognized method on a sprite dispatches to its behaviors — the
  // dot form of sendSprite, which authored show/hide toolkits use.
  if (d10 && argc >= 1 && lv_type(a[0]) == LV_SPRITE && argc + 1 <= LV_LOCALS - 4) {
    lv_t forwarded[LV_LOCALS];
    forwarded[0] = a[0];
    forwarded[1] = lv_text(r, name, false);
    if (argc > 1) memcpy(forwarded + 2, a + 1, (argc - 1) * sizeof(lv_t));
    return call(r, "sendsprite", argc + 1, forwarded, out, yield);
  }
  return false;
#undef N
#undef ARITY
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
static lv_t get(lv_runtime_t *r, const char *name, lv_t owner) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10) {
    target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
  }
  lv_t result = get_value(r, name, owner);
  if (d10) {
    r->context = base;
    window_native_end(base, target);
  }
  return result;
}
static void set(lv_runtime_t *r, const char *name, lv_t owner, lv_t value) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10) {
    target = window_native_begin(base, owner);
    r->context = window_access_target(base, owner);
  }
  set_value(r, name, owner, value);
  if (d10) {
    r->context = base;
    window_native_end(base, target);
  }
}
static bool call(lv_runtime_t *r, const char *name, unsigned argc,
                 const lv_t *a, lv_t *out, bool *yield) {
  dg_runtime_t *base = r->context;
  dg_runtime_t *target = NULL;
  bool d10 = dg_p_d10(&base->profile);
  if (d10)
    target = window_native_begin(base, argc ? a[0] : (lv_t){0});
  bool result = call_value(r, name, argc, a, out, yield);
  if (d10)
    window_native_end(base, target);
  return result;
}
static void trace(lv_runtime_t *r, lv_t value) {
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
      .get = get,
      .set = set,
      .reference = reference,
      .call = call,
      .trace = trace,
      .property_get = modern && !dg_p_d5(p) ? native_property_get : NULL,
      .property_set = modern && !dg_p_d5(p) ? native_property_set : NULL,
      .text_splice = modern && !dg_p_d5(p) ? native_text_splice : NULL,
      .property_changed = dg_p_d10(p) ? d10_flash_property_changed : NULL,
      .resolve = modern ? resolve_script : NULL,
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
  // Rewinds must preserve this default even before its first sprite delta.
  for (unsigned ch = 6; ch < sizeof(d->score) / sizeof(d->score[0]); ch++)
    d->score[ch].blend = 100;
}
static void apply(dg_sprite_t *s, const dg_spec_t *v, unsigned mask) {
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
    s->value.fore_rgb = v->fore_rgb;
    s->value.flags = (s->value.flags & ~16) | (v->flags & 16);
  }
  if (mask & DG_BACK) {
    s->value.back_rgb = v->back_rgb;
    s->value.flags = (s->value.flags & ~32) | (v->flags & 32);
  }
  if (mask & DG_ROTATION)
    s->value.rotation = v->rotation;
  if (mask & DG_SKEW)
    s->value.skew = v->skew;
  if (mask & DG_FORE)
    s->value.fore = v->fore;
  if (mask & DG_BACK)
    s->value.back = v->back;
  if (mask & DG_THICKNESS)
    s->value.thickness = v->thickness;
  if (mask & DG_BLEND)
    s->value.blend = v->blend;
  if (mask & DG_TYPE)
    s->value.type = v->type;
  if (mask & DG_MOVEABLE) {
    s->value.flags = v->flags;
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
  if (d10) {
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
        if (s->value.behaviors != v->behaviors || (new_span && v->behavior_count)) {
          if (d85)
            d->span_start[i] = (changed[i] & DG_SPAN) ? d->seek_span[i] : 0;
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
      unsigned release = mask | ((mask & DG_MEMBER) ? DG_SIZE : 0);
      if (!s->puppet && !span_kept)
        s->auto_mask &= ~release;
      mask &= ~s->auto_mask;
      if (!s->puppet && mask) {
        apply(s, v, mask);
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
    d->cleanup_active = d->ending_sprites = d->movie_ready = d->quit_requested = false;
    // Cue state holds a member out of the score being left behind.
    memset(d->cue_state, 0, sizeof(d->cue_state));
  }
  d->loaded[0] = movie;
  d->loaded_count = 1;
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
  for (unsigned i = 1; i < sprite_limit; i++) {
    d->sprites[i].visible = true;
    if (modern) {
      d->sprites[i].value.loc_z = i;
      d->begin_pending[i] = false;
      d->values->roots[DG_BEHAVIOR_ROOT + i] = (lv_t){0};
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
  if (d10) {
    // The script channel starts each movie unattached, so its first span
    // reattaches even where the new movie reuses the old one's frame script.
    d->frame_script_member = 0;
    d->frame_script_begin_pending = false;
    if (extended) {
      d->frame_behaviors = NULL;
      d->values->roots[DG_BEHAVIOR_ROOT] = (lv_t){0};
    }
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
    d->mouse_down_script[0] = d->key_down_script[0] = 0;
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
    button_release(d,d->click_on,d->click_on && dg_mouse_hit(d,x,y)==d->click_on);
  d->mouse_pressed |= pressed;
  d->mouse_released |= !down && d->mouse_down;
  d->mouse_down = down;
  if (d85 && pressed)
    d->tempo_clicked = true;
  if (d10 && (pressed || (!down && d->mouse_released)))
    d->last_input_tick = d->ticks;
  if (pressed) {
    if (d5 && d->score_wait==128) d->score_wait=0;
    d->click_on = dg_mouse_hit(d, x, y);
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
static bool d6_queue_cleanup(dg_runtime_t *d, unsigned frame, bool advance,
                              bool timed, bool movie) {
  if (d->cleanup_active || !d->frame || (!movie && frame == d->frame)) return false;
  const dg_behavior_t *target[DG_SPRITES] = {0};
  if (!movie) {
    if (!frame || frame > d->movie->frame_count) return false;
    if (frame > d->frame)
      for (unsigned i=1;i<DG_SPRITES;i++) target[i]=d->score[i+5].behaviors;
    for (unsigned f=frame>d->frame?d->frame+1:1;f<=frame;f++) {
      const dg_frame_t *source=&d->movie->frames[f-1];
      for (unsigned n=0;n<source->count;n++) {
        const dg_delta_t *delta=&d->movie->deltas[source->first+n];
        if (delta->channel>=6 && delta->channel<DG_SCORE_CHANNELS)
          target[delta->channel-5]=delta->value.behaviors;
      }
    }
  }
  lv_runtime_t *r=d->values;
  lv_t pairs={0}; unsigned entries=0;
  for (unsigned i=1;i<DG_SPRITES;i++) {
    lv_t list=r->roots[DG_BEHAVIOR_ROOT+i];
    if ((!movie && d->sprites[i].value.behaviors==target[i]) || lv_type(list)!=LV_LIST) continue;
    bool ending=false;
    for (unsigned n=1;n<=lv_count(r,list) && !ending;n++) {
      lv_t script=lv_get(r,NULL,"script",lv_at(r,list,n));
      const lv_movie_t *owner=NULL;
      ending=resolve_script(r,script,"endsprite",&owner)!=NULL;
    }
    if (!ending) continue;
    if (lv_type(pairs)==LV_VOID) pairs=lv_list(r,0,NULL,false);
    lv_set_at(r,pairs,++entries,lv_num(i));
    // Copy the attachment list so a callback cannot discard later receivers.
    unsigned size=lv_count(r,list);
    lv_t snapshot=lv_list(r,0,NULL,false);
    for (unsigned n=1;n<=size;n++) lv_set_at(r,snapshot,n,lv_at(r,list,n));
    lv_set_at(r,pairs,++entries,snapshot);
  }
  if (!entries && !movie) return false;
  if (lv_type(pairs)==LV_VOID) pairs=lv_list(r,0,NULL,false);
  lv_t args[]={pairs,lv_num(frame),lv_num(advance),lv_num(timed),lv_num(movie),
               lv_num(0),lv_num(d->current_event_sprite),r->result};
  d->cleanup_active=d->ending_sprites=true;
  lv_start(r,&d6_cleanup_movie,"cleanup",0,8,args);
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
    // seek_now rewinds begin_cursor whenever it queues a new attachment.
    // Once drained, avoid scanning every score slot between each event.
    if (extended && d->begin_cursor < sprite_limit && !d->cleanup_active &&
        (!d->start_movie_pending || !r->depth)) {
      // A handler that ran out of budget just as a call returned resumes
      // reading that call's result; every handler the fan-out runs resets
      // it. Birthday's scoreWrite saved its animation object as 0 and the
      // next room's load failed on it.
      if (d85)
        r->roots[DG_HELD_RESULT_ROOT] = r->result;
      for (unsigned i = 1; i < sprite_limit && !r->failed; i++) {
        if (!d->begin_pending[i]) continue;
        d->begin_pending[i] = false;
        lv_t list = r->roots[DG_BEHAVIOR_ROOT + i];
        unsigned previous = d->current_event_sprite;
        d->current_event_sprite = i;
        for (unsigned n = 1; n <= lv_count(r, list) && !r->failed; n++) {
          lv_t instance = lv_at(r, list, n);
          lv_t script = lv_get(r, NULL, "script", instance);
          const lv_movie_t *owner = NULL;
          // Dispatch keeps collection running across the begin fan-out.
          if (resolve_script(r, script, "beginsprite", &owner))
            lv_dispatch_method(r, r->depth ? &r->frames[r->depth - 1] : NULL,
                               "beginsprite", instance, 0, NULL);
        }
        d->current_event_sprite = previous;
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
    if (d85)
      d85_sound_service(d);
    if (d5 && d->source_paused) break;
    if (modern) {
      if (d10 && d->frame_script_begin_pending) {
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
      unsigned hit = dg_mouse_hit(d, d->mouse_x, d->mouse_y);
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
            if (sprite->flip_h) u = 1 - u;
            if (sprite->flip_v) v = 1 - v;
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
