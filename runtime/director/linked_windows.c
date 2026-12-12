// Linked movie sprites and Movie-in-a-Window (MIAW) runtimes.
#include "director_internal.h"
#include "flash_runtime.h"
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static inline bool eq(const char *a, const char *b) { return dg_eq(a, b); }
static inline void error(dg_runtime_t *d, const char *op, const char *name) {
  dg_error(d, op, name);
}
static inline const char *basename_(const char *path) { return dg_basename(path); }
static inline unsigned frame_number(dg_runtime_t *d, lv_t value) {
  return dg_frame_number(d, value);
}
static inline dg_runtime_t *sound_host(dg_runtime_t *d) { return dg_sound_host(d); }
static inline bool sprite_event(dg_runtime_t *d, const char *event,
                                unsigned channel, unsigned mask) {
  return dg_sprite_event(d, event, channel, mask);
}

// Embedded Director movies own their score/playhead and suspended call stack,
// while sharing the host's global table, objects and symbols. Inactive roots
// remain registered with the shared heap's collector. Behavioral reference:
// Macromedia MX2004 Using Director p202: Enable Scripts enables cast and
// sprite handlers; frame/movie scripts do not run. The host controls tempo,
// transitions and palette. Child playheads advance with the host's frames.
// https://dit.uoi.gr/files/director_mx_2004using_director_compressed-151-350.pdf
#include "linked_geometry.h"
#define DG_LINKED_LIMIT 8u
#define DG_LINKED_DEPTH 4u
typedef struct dg_linked_state {
  lv_root_span_t roots_span, stack_span, self_span;
  lv_t roots[LV_ROOTS], stack[LV_STACK_SLOTS], self[LV_FRAMES + 2];
  lv_frame_t frames[LV_FRAMES];
  unsigned depth, shared_count;
  const lv_movie_t *current, *shared[LV_SHARED];
  lv_t result, the_result;
  bool yielded, aborted;
} dg_linked_state_t;
typedef struct dg_linked_child {
  struct dg_linked_child *next;
  dg_runtime_t *runtime;
  unsigned channel;
  uint32_t member;
} dg_linked_child_t;
// Global script/member references may point into a parent or sibling movie.
// Resolve their immutable descriptors without changing implicit movie lookup.
const dg_movie_t *linked_loaded(const dg_runtime_t *d, unsigned file, const lv_movie_t *code) {
  for (unsigned i = 0; i < d->loaded_count; i++)
    if ((file && d->loaded[i]->id == file) || (code && d->loaded[i]->code == code)) return d->loaded[i];
  for (const dg_linked_child_t *c = d->linked_children; c; c = c->next) {
    const dg_movie_t *found = linked_loaded(c->runtime, file, code);
    if (found) return found;
  }
  return NULL;
}
static bool linked_state_new(dg_runtime_t *d) {
  if (d->linked_state) return true;
  dg_linked_state_t *s = calloc(1, sizeof(*s));
  if (!s) { lv_fail(d->values, "linked movie interpreter allocation failed"); return false; }
  d->linked_state = s;
  s->roots_span = (lv_root_span_t){.next = d->values->external_roots, .values = s->roots, .count = LV_ROOTS};
  s->stack_span = (lv_root_span_t){.next = &s->roots_span, .values = s->stack};
  s->self_span = (lv_root_span_t){.next = &s->stack_span, .values = s->self};
  d->values->external_roots = &s->self_span;
  return true;
}
static void linked_save(dg_runtime_t *d) {
  lv_runtime_t *r = d->values;
  dg_linked_state_t *s = d->linked_state;
  s->depth = r->depth; s->current = r->current; s->shared_count = r->shared_count;
  s->result = r->result; s->the_result = r->the_result;
  s->yielded = r->yielded; s->aborted = r->aborted;
  memcpy(s->roots, r->roots, sizeof(s->roots));
  memcpy(s->shared, r->shared, sizeof(s->shared));
  memcpy(s->frames, r->frames, r->depth * sizeof(lv_frame_t));
  unsigned used = 0;
  for (unsigned i = 0; i < r->depth; i++) {
    const lv_frame_t *f = &r->frames[i];
    unsigned end = (unsigned)(f->temps - r->stack) + (f->temp_count > f->temp_extent ? f->temp_count : f->temp_extent);
    if (used < end) used = end;
    s->self[i] = f->self;
  }
  memcpy(s->stack, r->stack, used * sizeof(lv_t));
  s->stack_span.count = used;
  s->self[r->depth] = r->result; s->self[r->depth + 1] = r->the_result;
  s->self_span.count = r->depth + 2;
}
static void linked_restore(dg_runtime_t *d) {
  lv_runtime_t *r = d->values;
  dg_linked_state_t *s = d->linked_state;
  r->depth = s->depth; r->current = s->current; r->shared_count = s->shared_count;
  r->result = s->result; r->the_result = s->the_result;
  r->yielded = s->yielded; r->aborted = s->aborted; r->context = d;
  memcpy(r->roots, s->roots, sizeof(s->roots));
  memcpy(r->shared, s->shared, sizeof(s->shared));
  memcpy(r->frames, s->frames, s->depth * sizeof(lv_frame_t));
  memcpy(r->stack, s->stack, s->stack_span.count * sizeof(lv_t));
  // Resolution caches depend on which movies supply script/global handlers.
  memset(r->call_cache, 0, sizeof(r->call_cache));
  r->call_generation++; r->name_id_for = NULL; r->symbol_for = NULL;
}
static dg_linked_child_t *linked_find(const dg_runtime_t *d, unsigned channel) {
  for (dg_linked_child_t *c = d->linked_children; c; c = c->next)
    if (c->channel == channel) return c;
  return NULL;
}
const dg_runtime_t *dg_linked_movie(const dg_runtime_t *d, unsigned channel) {
  dg_linked_child_t *child = linked_find(d, channel);
  return child ? child->runtime : NULL;
}
dg_runtime_t *dg_linked_begin(dg_runtime_t *d, unsigned channel) {
  if (d->values->context != d) { lv_fail(d->values, "linked movie context mismatch"); return NULL; }
  dg_linked_child_t *child = linked_find(d, channel);
  if (!child || !d->linked_state) return NULL;
  linked_save(d); linked_restore(child->runtime);
  return child->runtime;
}
void dg_linked_end(dg_runtime_t *d) {
  dg_runtime_t *child = d->values->context;
  if (child == d || !d->linked_state) return;
  if (!child || child->linked_parent != d) { lv_fail(d->values, "linked movie restore mismatch"); return; }
  linked_save(child); linked_restore(d);
}
static void linked_unroot(lv_runtime_t *r, lv_root_span_t *span) {
  lv_root_span_t **p = &r->external_roots;
  while (*p && *p != span) p = &(*p)->next;
  if (*p) *p = span->next;
}
void dg_linked_dispose(dg_runtime_t *d) {
  window_dispose(d);
  dg_flash_dispose(d);
  if (d->linked_parent || d->window_parent) dg_stop_sounds(d);
  while (d->linked_children) {
    dg_linked_child_t *c = d->linked_children;
    d->linked_children = c->next;
    dg_linked_dispose(c->runtime);
    dg_films_dispose(c->runtime);
    dg_images_dispose(c->runtime);
    free(c->runtime); free(c);
  }
  dg_linked_state_t *s = d->linked_state;
  if (s) {
    linked_unroot(d->values, &s->self_span);
    linked_unroot(d->values, &s->stack_span);
    linked_unroot(d->values, &s->roots_span);
    free(s); d->linked_state = NULL;
  }
}
static bool linked_libraries_walk(dg_runtime_t *parent, const dg_movie_t *movie,
                                  unsigned root, const dg_movie_t **shared, unsigned *count) {
  for (unsigned i = 0; i < movie->cast_count; i++) {
    unsigned id = movie->casts[i].file;
    if (!id || id == movie->id || id == root) continue;
    bool found = false;
    for (unsigned j = 0; j < *count; j++) if (shared[j]->id == id) found = true;
    if (found) continue;
    if (*count >= DG_FILES - 1 || *count >= LV_SHARED) {
      lv_fail(parent->values, "linked movie external cast capacity"); return false;
    }
    const dg_movie_t *cast = parent->platform.find_movie ? parent->platform.find_movie(parent->context, NULL, id) : NULL;
    if (!cast) { lv_fail(parent->values, "linked movie external cast missing"); return false; }
    shared[(*count)++] = cast;
    if (!linked_libraries_walk(parent, cast, root, shared, count)) return false;
  }
  return true;
}
static bool linked_libraries(dg_runtime_t *parent, const dg_movie_t *movie,
                              const dg_movie_t **shared, unsigned *count) {
  return linked_libraries_walk(parent, movie, movie->id, shared, count);
}
static unsigned linked_count(const dg_runtime_t *d) {
  unsigned count = 0;
  for (const dg_linked_child_t *c = d->linked_children; c; c = c->next)
    count += 1 + linked_count(c->runtime);
  return count;
}
static dg_linked_child_t *linked_create(dg_runtime_t *parent, unsigned channel, const dg_member_t *member) {
  if (!member->width || !member->height) {
    lv_fail(parent->values, "linked movie has empty bounds"); return NULL;
  }
  dg_runtime_t *host = parent;
  while (host->linked_parent) host = host->linked_parent;
  if (host->linked_next_instance >= UINT32_MAX / DG_SPRITES - 1) {
    lv_fail(parent->values, "linked movie instance identity exhausted"); return NULL;
  }
  if (linked_count(host) >= DG_LINKED_LIMIT || parent->linked_depth >= DG_LINKED_DEPTH) {
    lv_fail(parent->values, "linked movie nesting or instance capacity exceeded"); return NULL;
  }
  const dg_movie_t *movie = parent->platform.find_movie && member->linked_movie
      ? parent->platform.find_movie(parent->context, NULL, member->linked_movie) : NULL;
  if (!movie) { lv_fail(parent->values, "linked movie target unavailable"); return NULL; }
  for (const dg_runtime_t *p = parent; p; p = p->linked_parent)
    if (p->movie && p->movie->id == movie->id) { lv_fail(parent->values, "recursive linked movie"); return NULL; }
  const dg_movie_t *shared[DG_FILES]; unsigned shared_count = 0;
  if (!linked_libraries(parent, movie, shared, &shared_count) || !linked_state_new(parent)) return NULL;
  dg_linked_child_t *entry = calloc(1, sizeof(*entry));
  dg_runtime_t *child = entry ? calloc(1, sizeof(*child)) : NULL;
  if (!child) { free(entry); lv_fail(parent->values, "linked movie allocation failed"); return NULL; }
  child->values = parent->values; child->platform = parent->platform; child->context = parent->context;
  child->profile = parent->profile;
  child->linked_parent = parent; child->linked_depth = parent->linked_depth + 1;
  child->linked_instance = ++host->linked_next_instance;
  child->linked_flags = member->linked_flags;
  child->ticks = parent->ticks; child->clock = parent->clock;
  child->sound_level = parent->sound_level; child->color_depth = parent->color_depth;
  child->float_precision = parent->float_precision;
  child->idle_handler_period = dg_p_d7_up(&parent->profile) ? 1 : 0;
  for (unsigned ch = 0; ch < DG_SOUND_CHANNELS; ch++) child->channel_volume[ch] = parent->channel_volume[ch];
  if (!(member->linked_flags & 8)) {
    child->platform.sound = NULL; child->platform.sound_busy = NULL;
    child->platform.sound_pause = NULL; child->platform.sound_position = NULL;
    child->platform.sound_break_loop = NULL;
    child->platform.play_file = NULL;
  }
  if (!linked_state_new(child)) { free(child); free(entry); return NULL; }
  entry->runtime = child; entry->channel = channel; entry->member = member->id;
  entry->next = parent->linked_children; parent->linked_children = entry;
  linked_save(parent); linked_restore(child);
  bool ok = dg_enter(child, movie, 1, shared, shared_count);
  linked_save(child); linked_restore(parent);
  if (!ok) return NULL;
  parent->visual_revision++;
  return entry;
}
static void linked_remove(dg_runtime_t *parent, dg_linked_child_t **link) {
  dg_linked_child_t *entry = *link;
  // Finish the child's sprite/movie lifecycle in its own context before its
  // roots and frame continuations are released. Suspended handlers are ended.
  dg_runtime_t *child = dg_linked_begin(parent, entry->channel);
  if (child) {
    child->values->depth = 0;
    for (unsigned i = 1; i < DG_SPRITES && !child->values->failed; i++) {
      if (child->sprites[i].value.type && sprite_event(child, "endsprite", i, 0))
        lv_run(child->values, DG_SERVICE_BUDGET);
      child->values->depth = 0;
    }
    if (dg_event(child, "stopmovie", 0)) lv_run(child->values, DG_SERVICE_BUDGET);
    child->values->depth = 0;
    dg_stop_sounds(child);
    dg_linked_end(parent);
  }
  *link = entry->next;
  if (parent->linked_focus == entry->channel) parent->linked_focus = 0;
  dg_linked_dispose(entry->runtime); dg_films_dispose(entry->runtime); dg_images_dispose(entry->runtime);
  free(entry->runtime); free(entry); parent->visual_revision++;
}
void linked_reset(dg_runtime_t *d) {
  while (d->linked_children) linked_remove(d, &d->linked_children);
}
void linked_reset_member(dg_runtime_t *d, uint32_t member) {
  dg_linked_child_t **link = &d->linked_children;
  while (*link) {
    if ((*link)->member == member) linked_remove(d, link);
    else link = &(*link)->next;
  }
}
bool linked_update(dg_runtime_t *parent, unsigned budget) {
  lv_runtime_t *r = parent->values;
  bool any = false;
  for (unsigned word = 0; word < (DG_SPRITES + 31) / 32; word++) any |= parent->linked_channels[word] != 0;
  if (!any && !parent->linked_children) return !r->failed;
  dg_linked_child_t **link = &parent->linked_children;
  while (*link) {
    dg_linked_child_t *entry = *link;
    const dg_sprite_t *s = &parent->sprites[entry->channel];
    const dg_member_t *m = dg_member(parent, s->value.member);
    if (!s->value.type || !s->visible || !m || m->type != 9 || m->id != entry->member)
      linked_remove(parent, link);
    else link = &entry->next;
  }
  for (unsigned i = 1; i < DG_SPRITES && !r->failed; i++) {
    if (!(parent->linked_channels[i >> 5] & (UINT32_C(1) << (i & 31)))) continue;
    const dg_sprite_t *s = &parent->sprites[i];
    if (!s->visible || !s->value.type) continue;
    const dg_member_t *m = dg_member(parent, s->value.member);
    if (!m || m->type != 9) continue;
    dg_linked_child_t *entry = linked_find(parent, i);
    if (!entry) entry = linked_create(parent, i, m);
    if (!entry) break;
    float quad[8], u = 0, v = 0;
    dg_sprite_quad(parent, s, quad);
    bool inside = dg_quad_uv(quad, parent->mouse_x + 0.5f, parent->mouse_y + 0.5f, &u, &v) &&
                  dg_hit(parent, parent->mouse_x, parent->mouse_y) == i;
    if (s->custom_quad) {
      if (s->flip_h) u = 1 - u;
      if (s->flip_v) v = 1 - v;
    }
    inside = inside && dg_linked_uv(m, s, &u, &v);
    int x = inside ? m->linked_left + (int)fminf(m->width - 1, u * m->width) : -32768;
    int y = inside ? m->linked_top + (int)fminf(m->height - 1, v * m->height) : -32768;
    dg_runtime_t *child = dg_linked_begin(parent, i);
    if (!child) break;
    if (parent->linked_focus == i && parent->mouse_down && !child->mouse_down && !inside)
      parent->linked_focus = 0;
    unsigned revision = child->visual_revision;
    uint16_t previous_volume[DG_SOUND_CHANNELS];
    memcpy(previous_volume, child->channel_volume, sizeof(previous_volume));
    bool paused = s->film_paused || child->linked_paused;
    // Stopping the playhead retains sprite interaction. Pin its host-frame
    // serial while stopped, rather than suspending the entire interpreter.
    if (paused) child->linked_frame_serial = parent->frame_serial;
    {
      if (child->ticks < parent->ticks) {
        child->ticks = parent->ticks - 1; child->clock = parent->clock - 1000000;
        dg_tick(child, x, y, (inside || child->mouse_down) && parent->mouse_down, budget);
      } else dg_service(child, budget);
      if (child->next_movie[0] && dg_transition_ready(child)) {
        char stem[sizeof(child->next_movie)];
        snprintf(stem, sizeof(stem), "%s", basename_(child->next_movie));
        char *dot = strrchr(stem, '.'); if (dot) *dot = 0;
        const dg_movie_t *next = parent->platform.find_movie ? parent->platform.find_movie(parent->context, stem, 0) : NULL;
        const dg_movie_t *shared[DG_FILES]; unsigned count = 0;
        if (!next || !linked_libraries(parent, next, shared, &count)) lv_fail(r, "linked movie transition target missing");
        else dg_enter(child, next, child->next_movie_frame, shared, count);
      }
      dg_update_stage(child);
    }
    if (child->linked_flags & 8)
      for (unsigned ch = 0; ch < DG_SOUND_CHANNELS; ch++)
        if (child->channel_volume[ch] != previous_volume[ch] &&
            sound_host(child)->linked_sound_owner[ch] == child)
          parent->channel_volume[ch] = child->channel_volume[ch];
    dg_linked_end(parent);
    if (child->visual_revision != revision) parent->visual_revision++;
  }
  return !r->failed;
}
bool linked_key(dg_runtime_t *parent, unsigned code, unsigned character, bool down) {
  bool routed = false;
  for (dg_linked_child_t *c = parent->linked_children; c; c = c->next) {
    dg_runtime_t *child = c->runtime;
    bool held = (child->keys_down[code >> 5] & (UINT32_C(1) << (code & 31))) != 0;
    // Release follows the instance that received the press even after focus
    // moves. Physical key state remains visible in each enclosing runtime.
    if ((down && c->channel == parent->linked_focus && (child->linked_flags & 16)) || (!down && held)) {
      dg_key(child, code, character, down);
      routed = true;
    }
  }
  return routed;
}
bool linked_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out) {
  if (lv_type(owner) != LV_SPRITE) return false;
  unsigned n = (unsigned)lv_id(owner);
  const dg_runtime_t *child = dg_linked_movie(d, n);
  const dg_member_t *m = n < DG_SPRITES ? dg_member(d, d->sprites[n].value.member) : NULL;
  if (!m || m->type != 9) return false;
  unsigned ln = lv_name_id(d->values, name);
  if (ln == LN_FRAME) *out = lv_num(child ? child->frame : 1);
  else if (ln == LN_PLAYING) *out = lv_num(child && !child->linked_paused && !d->sprites[n].film_paused);
  else return false;
  return true;
}
bool linked_call(dg_runtime_t *d, const char *name, unsigned argc, const lv_t *a, lv_t *out) {
  if (!argc || lv_type(a[0]) != LV_SPRITE) return false;
  unsigned n = (unsigned)lv_id(a[0]);
  const dg_member_t *m = n < DG_SPRITES ? dg_member(d, d->sprites[n].value.member) : NULL;
  if (!m || m->type != 9) return false;
  unsigned ln = lv_name_id(d->values, name);
  bool seek = ln == LN_GOTOFRAME || ln == LN_SPRITE_GO || ln == LN_GOTOANDPLAY || ln == LN_GOTOANDSTOP;
  if (!seek && ln != LN_PLAY && ln != LN_STOP && ln != LN_REWIND) return false;
  if (argc != (seek ? 2u : 1u)) { lv_fail(d->values, "linked movie control arguments"); return true; }
  if (!linked_find(d, n) && !linked_create(d, n, m)) return true;
  dg_runtime_t *child = dg_linked_begin(d, n);
  if (seek || ln == LN_REWIND) {
    unsigned frame = ln == LN_REWIND ? 1 : frame_number(child, a[1]);
    child->values->depth = 0; child->values->yielded = false;
    if (frame) dg_seek(child, frame);
  }
  if (ln == LN_STOP || ln == LN_GOTOANDSTOP) child->linked_paused = true;
  if (ln == LN_PLAY || ln == LN_GOTOANDPLAY) child->linked_paused = false;
  d->sprites[n].film_paused = child->linked_paused;
  dg_update_stage(child); dg_linked_end(d); d->visual_revision++;
  *out = lv_num(1); return true;
}

// Named MIAW contexts use the same heap/global table as the stage, with a
// separate score, tempo, lifecycle and suspended interpreter stack. Reuse the
// context/root transport used by linked movies without their host-clock or
// script restrictions. The selected corpus authors only window("control").
static dg_runtime_t *window_root(dg_runtime_t *d) {
  while (d->window_parent) d = d->window_parent;
  return d;
}
dg_runtime_t *window_target(dg_runtime_t *d) {
  while(d->tell_depth && d->tell_levels[d->tell_depth-1]>d->values->depth)d->tell_depth--;
  return d->tell_depth ? d->tell_targets[d->tell_depth - 1] : d;
}
dg_runtime_t *window_access_target(dg_runtime_t *d, lv_t owner) {
  dg_runtime_t *target = window_target(d), *root = window_root(d);
  if(lv_type(owner)==LV_SOUND && (d->window_parent || root->window_runtime))return root;
  // A character/word range retains the cast member it addresses, including
  // when a shared controller object sends it back to the stage.
  for(unsigned depth=0;depth<8 && lv_type(owner)==LV_PROPLIST;depth++) {
    lv_t next={0};
    for(unsigned i=1;i<=lv_count(d->values,owner);i++) {
      lv_t key=lv_at(d->values,owner,i*2-1);
      if((lv_type(key)==LV_STRING || lv_type(key)==LV_SYMBOL) && eq(lv_cstr(d->values,key),"_textRange"))
        next=lv_at(d->values,owner,i*2);
    }
    if(lv_type(next)==LV_VOID)break;
    owner=next;
  }
  if (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD) {
    unsigned file = DG_ID_FILE((uint32_t)lv_id(owner));
    // A cast member has one mutable value even when addressed through a
    // resident window interface. Prefer the stage for shared cast archives;
    // window-only libraries use the controller's persistent member roots.
    if (root->movie && d10_stage_uses(root, dg_loaded(root, file))) return root;
    if (root->window_runtime && dg_loaded(root->window_runtime, file)) return root->window_runtime;
  }
  return target;
}
dg_runtime_t *dg_member_context(dg_runtime_t *d,uint32_t member) {
  return member ? window_access_target(d,lv_make(LV_MEMBER,(int32_t)member)) : window_root(d);
}
dg_runtime_t *window_native_begin(dg_runtime_t *base, lv_t owner) {
  if (base->window_native) return NULL;
  dg_runtime_t *target = window_access_target(base, owner);
  if (target == base || !target->linked_state || !linked_state_new(base)) return NULL;
  // Only the native service's member roots change. The caller's Lingo frames
  // and continuation remain active, including nested tell stage/end blocks.
  linked_save(base);
  memcpy(base->values->roots, target->linked_state->roots, sizeof(base->values->roots));
  base->window_native = true;
  return target;
}
void window_native_end(dg_runtime_t *base, dg_runtime_t *target) {
  if (!target) return;
  memcpy(target->linked_state->roots, base->values->roots, sizeof(base->values->roots));
  memcpy(base->values->roots, base->linked_state->roots, sizeof(base->values->roots));
  base->window_native = false;
  dg_runtime_t *root=window_root(target);
  if (target!=root && root->window_visible && target->visual_revision!=root->window_revision) {
    root->window_revision=target->visual_revision;root->visual_revision++;
  }
  if(root->window_forget && target==root->window_runtime && base!=target && base->values->context==base)
    window_dispose(root);
}
bool window_tell(dg_runtime_t *d, unsigned ln, unsigned argc, const lv_t *a) {
  if (ln == LN_TELL_END) {
    if (d->tell_depth) d->tell_depth--;
    d->tell_window = d->tell_depth && d->tell_targets[d->tell_depth - 1] != window_root(d);
    return true;
  }
  if (ln != LN_TELL_WINDOW && ln != LN_TELL_STAGE) return false;
  if ((ln == LN_TELL_WINDOW && argc != 1) || (ln == LN_TELL_STAGE && argc)) {
    error(d, "window tell", "argument count"); return true;
  }
  dg_runtime_t *root = window_root(d), *target = root;
  if (ln == LN_TELL_WINDOW) {
    if (lv_type(a[0]) != LV_WINDOW && !eq(lv_cstr(d->values, a[0]), "control")) {
      error(d, "window tell", "unsupported window"); return true;
    }
    target = root->window_runtime;
    if (!target) { error(d, "window tell", "movie not loaded"); return true; }
  }
  if (d->tell_depth == sizeof(d->tell_targets) / sizeof(*d->tell_targets)) {
    error(d, "window tell", "nesting capacity"); return true;
  }
  d->tell_levels[d->tell_depth]=d->values->depth;
  d->tell_targets[d->tell_depth++] = target;
  d->tell_window = target != root;
  return true;
}
dg_runtime_t *dg_window_begin(dg_runtime_t *d) {
  if (d->values->context != d || !d->window_runtime || !d->linked_state) return NULL;
  linked_save(d); linked_restore(d->window_runtime);
  return d->window_runtime;
}
void dg_window_end(dg_runtime_t *d) {
  dg_runtime_t *child = d->values->context;
  if (!child || child->window_parent != d) {
    error(d, "window context", "restore mismatch"); return;
  }
  linked_save(child); linked_restore(d);
}
bool window_load(dg_runtime_t *d, const dg_movie_t *movie) {
  d = window_root(d);
  lv_runtime_t *r = d->values;
  if (!movie) { error(d, "window movie", "missing target"); return false; }
  if (d->window_runtime && d->window_runtime->movie == movie) return true;
  if(d->window_runtime && r->context==d->window_runtime) {
    // A window cannot replace the interpreter currently servicing its setter.
    // Queue the same ordinary movie cleanup/transition as an authored go.
    snprintf(d->window_runtime->next_movie,sizeof(d->window_runtime->next_movie),"%s",movie->code->name);
    d->window_runtime->next_movie_frame=1;return true;
  }
  const dg_movie_t *shared[DG_FILES]; unsigned count = 0;
  if (!linked_libraries(d, movie, shared, &count) || !linked_state_new(d)) return false;
  dg_runtime_t *child = d->window_runtime;
  if (!child) {
    child = calloc(1, sizeof(*child));
    if (!child) { error(d, "window movie", "allocation failed"); return false; }
    child->values = r; child->platform = d->platform; child->context = d->context;
    child->profile = d->profile;
    child->window_parent = d;
    child->ticks = d->ticks; child->clock = d->clock;
    child->sound_level = d->sound_level; child->color_depth = d->color_depth;
    child->float_precision = d->float_precision;
    child->idle_handler_period = dg_p_d7_up(&d->profile) ? 1 : 0;
    child->linked_instance = ++d->linked_next_instance;
    memcpy(child->channel_volume, d->channel_volume, sizeof(child->channel_volume));
    if (!linked_state_new(child)) { free(child); return false; }
    d->window_runtime = child;
  }
  // Loading a fileName runs its movie initialization before the next authored
  // statement can call its global interfaces. Save the *active* interpreter,
  // which may itself be the controller making a request through tell stage.
  dg_runtime_t *active = r->context;
  if (!active || !linked_state_new(active)) return false;
  linked_save(active); linked_restore(child);
  r->depth = 0; r->yielded = r->aborted = false;
  child->tell_depth = 0;
  bool ok = dg_enter(child, movie, 1, shared, count);
  // Loading/telling a window initializes its global interfaces synchronously.
  // A single normal 288-instruction tick can stop half way through startMovie.
  // Keep the initialization bounded independently of the gameplay clock.
  for(unsigned round=0;ok && round<4096;round++) {
    ok=dg_service(child,DG_SERVICE_BUDGET);
    if(!child->start_movie_pending && !r->depth)break;
    if(round==4095) {error(d,"window initialization","instruction budget exceeded");ok=false;}
  }
  linked_save(child); linked_restore(active);
  d->window_movie = movie;
  if (!d->window_home) d->window_home = movie;
  child->window_home = d->window_home;
  snprintf(d->window_movie_name, sizeof(d->window_movie_name), "%s", movie->code->name);
  d->window_open = true; d->window_forget = false;
  d->window_revision=child->visual_revision;
  d->visual_revision++;
  // Sharing immutable code does not broadcast the window's lifecycle into
  // the stage; d10_window_only keeps those event lists separate.
  if (active == d) d10_window_share(d);
  if (d->platform.trace) d->platform.trace(d->context, "WINDOW_MOVIE_ATTACHED");
  return ok && !r->failed;
}
void window_dispose(dg_runtime_t *d) {
  dg_runtime_t *child = d->window_runtime;
  if (!child) return;
  dg_runtime_t *active = d->values->context;
  if (active && active != child && linked_state_new(active)) {
    linked_save(active); linked_restore(child);
    child->values->depth = 0;
    for (unsigned i = 1; i < DG_SPRITES && !child->values->failed; i++) {
      if (child->sprites[i].value.type && sprite_event(child, "endsprite", i, 0))
        lv_run(child->values, DG_SERVICE_BUDGET);
      child->values->depth = 0;
    }
    if (dg_event(child, "stopmovie", 0)) lv_run(child->values, DG_SERVICE_BUDGET);
    child->values->depth = 0;
    dg_stop_sounds(child);
    linked_save(child); linked_restore(active);
  }
  d->window_runtime = NULL;
  dg_linked_dispose(child); dg_films_dispose(child); dg_images_dispose(child);
  free(child);
  d->window_movie = NULL;
  // Immutable controller code may still be referenced by shared objects.
  // Retaining its home descriptor also keeps its movie events out of stage
  // broadcasts after forget; the independent score/roots have been released.
  d->window_movie_name[0] = d->window_movie_queue[0] = 0;
  d->window_open = d->window_visible = d->window_focus = d->window_pointer = false;
  d->window_forget = false; d->tell_depth = 0;
  d->visual_revision++;
}
void window_pointer(dg_runtime_t *d, int *x, int *y, bool *down) {
  if (!d->window_runtime) return;
  bool inside = d->window_visible && *x >= d->window_rect[0] && *x < d->window_rect[2] &&
      *y >= d->window_rect[1] && *y < d->window_rect[3];
  bool pressed = *down && !d->window_pointer_down;
  if (pressed) { d->window_focus = inside; d->window_pointer = inside; }
  d->window_pointer_x = inside || d->window_pointer ? *x - d->window_rect[0] : -32768;
  d->window_pointer_y = inside || d->window_pointer ? *y - d->window_rect[1] : -32768;
  d->window_pointer_down = *down;
  if (d->window_pointer || (inside && !d->mouse_down)) { *x = *y = -32768; *down = false; }
}
bool window_key(dg_runtime_t *d, unsigned code, unsigned character, bool down) {
  dg_runtime_t *child = d->window_runtime;
  if (!child) return false;
  bool held = (child->keys_down[code >> 5] & (UINT32_C(1) << (code & 31))) != 0;
  if ((!down && held) || (down && d->window_visible && d->window_focus)) {
    dg_key(child, code, character, down); return true;
  }
  return false;
}
bool window_update(dg_runtime_t *d, unsigned budget) {
  if (d->window_parent || !d->window_runtime) return !d->values->failed;
  if (d->window_forget) { window_dispose(d); return !d->values->failed; }
  dg_runtime_t *child = dg_window_begin(d);
  if (!child) return !d->values->failed;
  bool changed_movie=false;
  // Hidden windows still own an independent 60Hz clock and authored tempo.
  if (child->ticks < d->ticks) {
    child->ticks = d->ticks - 1; child->clock = d->clock - 1000000;
    dg_tick(child, d->window_pointer_x, d->window_pointer_y,
        d->window_pointer_down && d->window_pointer, budget);
  } else dg_service(child, budget);
  if (dg_transition_ready(child)) {
    char stem[sizeof(child->next_movie)];
    snprintf(stem, sizeof(stem), "%s", basename_(child->next_movie));
    char *dot = strrchr(stem, '.'); if (dot) *dot = 0;
    const dg_movie_t *movie = d->platform.find_movie ? d->platform.find_movie(d->context, stem, 0) : NULL;
    const dg_movie_t *shared[DG_FILES]; unsigned count = 0;
    if (!movie || !linked_libraries(d, movie, shared, &count)) error(d, "window transition", stem);
    else {
      dg_enter(child, movie, child->next_movie_frame, shared, count);
      d->window_movie = movie;
      changed_movie=true;
      snprintf(d->window_movie_name, sizeof(d->window_movie_name), "%s", movie->code->name);
    }
  }
  dg_update_stage(child);
  dg_window_end(d);
  if(changed_movie)d10_window_share(d);
  if (!d->window_pointer_down) d->window_pointer = false;
  if (child->visual_revision != d->window_revision) {
    d->window_revision=child->visual_revision;
    if (d->window_visible) d->visual_revision++;
  }
  return !d->values->failed;
}
