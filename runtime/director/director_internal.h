#ifndef DIRECTOR64_DIRECTOR_INTERNAL_H
#define DIRECTOR64_DIRECTOR_INTERNAL_H

#include "director.h"
#include "avm1.h"
#include <ctype.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Case-insensitive string compare helpers shared by Director and Flash units.
static inline bool dg_eq_full(const char *a, const char *b) {
  while (*a && *b && tolower((unsigned char)*a) == tolower((unsigned char)*b)) {
    a++;
    b++;
  }
  return *a == *b;
}

static inline bool dg_eq(const char *a, const char *b) {
  unsigned char x = (unsigned char)a[0], y = (unsigned char)b[0];
  if (x < 128 && y < 128 &&
      (x >= 'A' && x <= 'Z' ? x + 32 : x) !=
          (y >= 'A' && y <= 'Z' ? y + 32 : y))
    return false;
  return dg_eq_full(a, b);
}

// Decode one UTF-8 sequence. An ill-formed byte passes through as its own
// codepoint so converted windows-1252 text can never wedge the walk.
static inline unsigned dg_utf8_next(const char **text) {
  const unsigned char *s = (const unsigned char *)*text;
  unsigned cp = s[0], extra = 0;
  if (cp >= 0xf0) {
    cp &= 7;
    extra = 3;
  } else if (cp >= 0xe0) {
    cp &= 15;
    extra = 2;
  } else if (cp >= 0xc0) {
    cp &= 31;
    extra = 1;
  }
  unsigned used = 1;
  for (; used <= extra; used++) {
    if ((s[used] & 0xc0) != 0x80) {
      cp = s[0];
      used = 1;
      break;
    }
    cp = cp << 6 | (s[used] & 63u);
  }
  *text += used;
  return cp;
}

// Core Director helpers implemented in director.c.
void dg_error(dg_runtime_t *d, const char *operation, const char *name);
void dg_script_error(dg_runtime_t *d, const char *operation, const char *name);
dg_sprite_t *dg_sprite(dg_runtime_t *d, lv_t owner);
bool dg_member_looping(dg_runtime_t *d, const dg_member_t *m);
unsigned dg_member_cast(dg_runtime_t *d, uint32_t id);
lv_t dg_reference(lv_runtime_t *r, const char *kind, lv_t value, lv_t library);
void dg_sprite_rect(dg_runtime_t *d, const dg_sprite_t *s, int *left, int *top,
                    int *right, int *bottom);
dg_runtime_t *dg_sound_host(dg_runtime_t *d);
void dg_play_member(dg_runtime_t *d, unsigned channel, const dg_member_t *m);
const char *dg_sound_member_file(const dg_runtime_t *d, const dg_member_t *m);
bool dg_play_stream_path(dg_runtime_t *d, unsigned channel, const char *path);
bool dg_sprite_event(dg_runtime_t *d, const char *event, unsigned channel,
                     unsigned mask);
unsigned dg_style_advance(const dg_text_style_t *style, unsigned cp);
lv_t dg_behavior_property(dg_runtime_t *d, unsigned channel, const char *name);
void dg_film_stop_action(const dg_member_t *m, dg_sprite_t *s);
void dg_set_member(dg_sprite_t *s, uint32_t id);
unsigned dg_native_xtra_count(const dg_profile_t *p);
unsigned dg_native_xtra_index(const dg_profile_t *p, unsigned number);
const char *dg_native_xtra_name(unsigned id);
void dg_cancel_fade(dg_runtime_t *d, unsigned channel);
void dg_start_fade(dg_runtime_t *d, unsigned channel, unsigned from,
                   unsigned to, uint32_t ticks, bool restore);
void dg_set_position(dg_runtime_t *d, dg_sprite_t *s, int x, int y);
bool dg_palette_command(dg_runtime_t *d, uint32_t id, bool score_command);
const lv_handler_t *dg_resolve_script(lv_runtime_t *r, lv_t script,
                                      const char *name,
                                      const lv_movie_t **owner);
void dg_event_channel_changed(dg_runtime_t *d, unsigned i);
void dg_dispatch_begin_sprite(dg_runtime_t *d, unsigned channel);
void dg_cursor_set(dg_runtime_t *d, dg_cursor_t *target, lv_t value);
lv_t dg_cursor_get(dg_runtime_t *d, dg_cursor_t value);
void dg_apply_spec(const dg_runtime_t *d, dg_sprite_t *s, const dg_spec_t *v,
                   unsigned mask);
lv_t dg_get(lv_runtime_t *r, const char *name, lv_t owner);
void dg_set(lv_runtime_t *r, const char *name, lv_t owner, lv_t value);
bool dg_call(lv_runtime_t *r, const char *name, unsigned argc,
             const lv_t *a, lv_t *out, bool *yield);
void dg_trace(lv_runtime_t *r, lv_t value);

// Lingo property and command bridge (properties.c).
const char *dg_basename(const char *path);
unsigned dg_frame_number(dg_runtime_t *d, lv_t value);
lv_t dg_get_value(lv_runtime_t *r, const char *name, lv_t owner);
void dg_set_value(lv_runtime_t *r, const char *name, lv_t owner, lv_t value);
bool dg_call_value(lv_runtime_t *r, const char *name, unsigned argc,
                   const lv_t *a, lv_t *out, bool *yield);

// Text fields, text boxes, rich-text formats, and native buttons (text_fields.c).
int dg_field(dg_runtime_t *d, uint32_t member);
bool text_box_property(dg_runtime_t *d, unsigned ln, uint32_t id, lv_t *out);
int text_mouse_line(dg_runtime_t *d);
bool text_box_accepts_key(dg_runtime_t *d, uint32_t id, const char *proposed);
bool text_box_set(dg_runtime_t *d, unsigned ln, uint32_t id, lv_t value);
unsigned format_name_id(lv_runtime_t *r, const char *name);
unsigned format_units(const char *text, size_t bytes);
void format_clear(dg_runtime_t *d, uint32_t member);
bool format_apply(dg_runtime_t *d, const dg_member_t *m, unsigned start,
                  unsigned end, unsigned ln, lv_t value);
bool format_hilite(dg_runtime_t *d, lv_t owner);
bool format_member_set(dg_runtime_t *d, uint32_t member, unsigned ln, lv_t value);
bool format_member_get(dg_runtime_t *d, uint32_t member, unsigned ln, lv_t *out);
void button_forget(dg_runtime_t *d, uint32_t member);
void button_press(dg_runtime_t *d, unsigned channel);
void button_release(dg_runtime_t *d, unsigned channel, bool inside);

// Film-loop child sprites & playback (film_children.c).
lv_t film_child_get(dg_runtime_t *d, unsigned ln, lv_t sprite);
void film_child_set(dg_runtime_t *d, unsigned ln, lv_t sprite, lv_t value);
bool film_picture_changed(dg_runtime_t *d, const dg_sprite_t *sprite);
void film_picture_committed(dg_runtime_t *d, const dg_sprite_t *sprite);

// Linked movies and MIAW windows (linked_windows.c).
const dg_movie_t *linked_loaded(const dg_runtime_t *d, unsigned file,
                                const lv_movie_t *code);
void linked_reset(dg_runtime_t *d);
void linked_reset_member(dg_runtime_t *d, uint32_t member);
bool linked_update(dg_runtime_t *parent, unsigned budget);
bool linked_key(dg_runtime_t *parent, unsigned code, unsigned character, bool down);
bool linked_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool linked_call(dg_runtime_t *d, const char *name, unsigned argc,
                 const lv_t *a, lv_t *out);
dg_runtime_t *window_target(dg_runtime_t *d);
dg_runtime_t *window_access_target(dg_runtime_t *d, lv_t owner);
dg_runtime_t *window_native_begin(dg_runtime_t *base, lv_t owner);
void window_native_end(dg_runtime_t *base, dg_runtime_t *target);
bool window_tell(dg_runtime_t *d, unsigned ln, unsigned argc, const lv_t *a);
bool window_load(dg_runtime_t *d, const dg_movie_t *movie);
void window_dispose(dg_runtime_t *d);
void window_pointer(dg_runtime_t *d, int *x, int *y, bool *down);
bool window_key(dg_runtime_t *d, unsigned code, unsigned character, bool down);
bool window_update(dg_runtime_t *d, unsigned budget);

// Director 5 extensions (d5.c).
void d5_media_init(dg_runtime_t *d, dg_sprite_t *s);
bool d5_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool d5_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value);
bool d5_call(dg_runtime_t *d, const char *name, unsigned argc,
             const lv_t *a, lv_t *out);
bool d5_input(dg_runtime_t *d);
void d5_score_sounds(dg_runtime_t *d);
void d5_media_tick(dg_runtime_t *d);
bool d5_waiting(dg_runtime_t *d);

// Director 6 extensions, SWA audio, and transitions (d6.c).
void d6_erase_field(dg_runtime_t *d, uint32_t id);
const char *d6_text(dg_runtime_t *d, const dg_member_t *m);
bool d6_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool d6_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value);
bool d6_save_cast(dg_runtime_t *d, const dg_cast_t *cast);
void d6_restore_cast_file(dg_runtime_t *d, const dg_cast_t *cast,
                          const char *filename);
void d6_restore_casts(dg_runtime_t *d);
bool d6_call(dg_runtime_t *d, const char *name, unsigned argc,
             const lv_t *a, lv_t *out);
bool swa_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool swa_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value);
bool swa_call(dg_runtime_t *d, const char *name, unsigned argc,
              const lv_t *args, lv_t *out);
bool queue_transition(dg_runtime_t *d, unsigned type, unsigned milliseconds,
                      unsigned chunk, unsigned area);
bool puppet_transition(dg_runtime_t *d, unsigned argc, const lv_t *args);
bool begin_transition(dg_runtime_t *d);
bool transition_waiting(dg_runtime_t *d);

// Director 8.5 / 10 extensions (d10.c).
const char *d10_path_base(const char *path);
const dg_movie_t *d10_cast_target(dg_runtime_t *d, const char *cast_name);
uint32_t d10_swap_member(dg_runtime_t *d, uint32_t id);
const dg_cast_t *d10_castlib(dg_runtime_t *d, int32_t id);
int32_t d10_castlib_id(dg_runtime_t *d, const char *name);
const char *d10_cast_store(dg_runtime_t *d, uint32_t file);
void d10_window_share(dg_runtime_t *d);
bool d10_stage_uses(const dg_runtime_t *d, const dg_movie_t *m);
bool d10_window_only(const dg_runtime_t *d, const dg_movie_t *m);
int d10_window_member(dg_runtime_t *d, const char *cast_name,
                      lv_t value, uint32_t *id);
bool d10_timeouts(dg_runtime_t *d);
bool d10_flash_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool d10_flash_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value);
bool d10_flash_property_get(lv_runtime_t *r, lv_t object,
                            const char *name, lv_t *out);
void d10_flash_property_changed(lv_runtime_t *r, lv_t object, const char *name);
void d10_video_tick(dg_runtime_t *d);
bool d85_idle_timeout(dg_runtime_t *d);
void d85_sound_service(dg_runtime_t *d);
bool d10_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool d10_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value);
bool d10_call(dg_runtime_t *d, const char *name, unsigned argc,
              const lv_t *a, lv_t *out);

// Owned Imaging Lingo surfaces implemented in imaging.c.
typedef struct dg_image_entry {
  struct dg_image_entry *next;
  dg_pixel_image_t image;
  uint8_t *matte;
  double *vertices;
  double *handles;
  uint8_t *handle_flags;
  unsigned vertex_count;
  uint32_t vector_stroke, vector_fill;
  uint32_t id, member, step, revision;
  dg_runtime_t *owner;
  bool changed, stage, vector_colored;
} dg_image_entry_t;

dg_image_entry_t *dg_imaging_new(dg_runtime_t *d, int w, int h, unsigned depth);
dg_image_entry_t *dg_imaging_member(const dg_runtime_t *d, uint32_t member);
dg_image_entry_t *dg_imaging_read(dg_runtime_t *d, uint32_t member);
dg_image_entry_t *dg_imaging_copy(dg_runtime_t *d, dg_image_entry_t *source,
                                  int l, int t, int r, int b);
void dg_imaging_changed(dg_runtime_t *d, dg_image_entry_t *p);
bool dg_imaging_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out);
bool dg_imaging_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value);
bool dg_imaging_call(dg_runtime_t *d, const char *name, unsigned argc,
                     const lv_t *a, lv_t *out);
unsigned dg_cast_images_count(dg_runtime_t *d, const dg_cast_t *cast);
void dg_cast_images_erase(dg_runtime_t *d, uint32_t member);
bool dg_cast_images_write(dg_runtime_t *d, const dg_cast_t *cast, uint8_t *data,
                          unsigned capacity, unsigned *offset);
bool dg_cast_images_restore(dg_runtime_t *d, const dg_cast_t *cast,
                            const uint8_t *data, unsigned length, unsigned at,
                            unsigned reserved, bool apply);

// Player-selected user file capabilities implemented in user_files.c.
bool dg_user_files_call(dg_runtime_t *d, const char *name, unsigned argc,
                        const lv_t *a, lv_t *out, bool *yield);

// Flash sprite playback & Lingo<->AVM1 bridge implemented in runtime/flash/.
bool dg_flash_initial_paused(dg_runtime_t *d, const dg_member_t *m);
uint32_t dg_flash_rate(dg_runtime_t *d, const dg_member_t *m,
                       const dg_sprite_t *s, unsigned *mode_out);
bool dg_flash_playback_property(dg_runtime_t *d, const char *name, lv_t owner,
                                lv_t *value, bool write);
void dg_flash_tick(dg_runtime_t *d, dg_sprite_t *s, const dg_member_t *m);
void dg_flash_seek_sprite(dg_runtime_t *d, dg_sprite_t *s,
                          const dg_member_t *m);
bool dg_flash_step_sprite(dg_runtime_t *d, dg_sprite_t *s,
                          const dg_member_t *m);

lv_t dg_d10_avm_to_lingo(lv_t value);
dg_avm1_t *dg_d10_avm_receiver(dg_runtime_t *d, lv_t receiver, lv_t *object);
lv_t dg_d10_avm_property(dg_runtime_t *d, dg_avm1_t *vm, lv_t object,
                         const char *name);
bool dg_d10_avm_property_get(lv_runtime_t *r, lv_t object, const char *name,
                             lv_t *out);
bool dg_d10_avm_property_set(lv_runtime_t *r, lv_t object, const char *name,
                             lv_t value);
bool dg_d10_avm_call(dg_runtime_t *d, const char *name, unsigned argc,
                     const lv_t *a, lv_t *out);

#endif
