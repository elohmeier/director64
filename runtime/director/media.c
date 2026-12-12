// Score transitions and local SWA streamed audio playback.
#include "director_internal.h"
#include <math.h>
#include <stdio.h>

static inline bool eq(const char *a, const char *b) { return dg_eq(a, b); }
static inline void error(dg_runtime_t *d, const char *op, const char *name) {
  dg_error(d, op, name);
}
static inline void play_member(dg_runtime_t *d, unsigned ch, const dg_member_t *m) {
  dg_play_member(d, ch, m);
}

// Numeric transition identifiers and millisecond cast fields are recovered
// format facts; see source transition records and clean ScummVM41ac2b3.
bool queue_transition(dg_runtime_t *d, unsigned type, unsigned milliseconds,
                             unsigned chunk, unsigned area) {
  if (type > 52 || area > 1 || chunk > 65535 || milliseconds > 65535) {
    error(d, "transition parameters out of range", "puppetTransition");
    return false;
  }
  if(type==47 || type==48) {
    error(d,"transition geometry is not implemented", "puppetTransition");
    return false;
  }
  d->transition_type = type;
  d->transition_duration = (milliseconds * 60u + 999u) / 1000u;
  if (d->transition_duration < 15) d->transition_duration = 15;
  d->transition_chunk = chunk ? chunk : 1;
  d->transition_area = area;
  d->transition_serial++;
  d->transition_pending = type != 0;
  return true;
}
bool puppet_transition(dg_runtime_t *d, unsigned argc, const lv_t *args) {
  lv_runtime_t *r = d->values;
  if (argc < 1 || argc > 4) {
    error(d, "transition argument count", "puppetTransition");
    return true;
  }
  if (lv_type(args[0]) == LV_MEMBER) {
    const dg_member_t *m = dg_member(d, (uint32_t)lv_id(args[0]));
    if (!m || m->type != 14 || !m->transition_present)
      error(d, "missing converted transition cast metadata", "puppetTransition");
    else
      queue_transition(d, m->transition_type, m->transition_ms,
                        m->transition_chunk, m->transition_area);
    return true;
  }
  int type = lv_integer(r, args[0]);
  int time = argc > 1 ? lv_integer(r, args[1]) : 1;
  int chunk = argc > 2 ? lv_integer(r, args[2]) : 1;
  int area = argc > 3 ? lv_integer(r, args[3]) : 1;
  if (type < 0 || time < 0 || time > 262 || chunk < 0 || area < 0)
    error(d, "transition parameters out of range", "puppetTransition");
  else
    queue_transition(d, (unsigned)type, (unsigned)time * 250u,
                      (unsigned)chunk, (unsigned)area);
  return true;
}
bool begin_transition(dg_runtime_t *d) {
  if (!d->transition_pending || !d->transition_type) return false;
  d->transition_pending = false;
  d->transition_active = true;
  d->transition_start = d->ticks;
  d->frame_deadline += (uint64_t)d->transition_duration * 1000000u;
  d->frame_stalled = true;
  return true;
}
bool transition_waiting(dg_runtime_t *d) {
  if (!d->transition_active) return false;
  if (d->ticks - d->transition_start < d->transition_duration && !d->mouse_pressed)
    return true;
  d->transition_active = false;
  if (d->mouse_pressed) {
    // A click skips a reveal; it is consumed by the presentation itself.
    unsigned elapsed = d->ticks - d->transition_start;
    if (elapsed < d->transition_duration)
      d->frame_deadline -= (uint64_t)(d->transition_duration - elapsed) * 1000000u;
    d->mouse_pressed = false;
    d->mouse_down = d->mouse_released = d->mouse_up_dispatch = false;
    d->mouse_down_dispatch = false;
  }
  return false;
}

// Local SWA cast playback. Source audio is decoded at conversion, so preload
// completes synchronously. State values follow Macromedia's SWA API: stopped0,
// ready2, playing3, paused4, finished5 and file error9. Missing retail files
// retain state9 and a diagnostic; they never turn into manufactured silence.
static int swa_slot(dg_runtime_t *d, const dg_member_t *m, bool create) {
  if (!m || m->source_xtra != 6 || m->type != 6) return -1;
  unsigned i = 0;
  for (; i < d->swa_count; i++) if (d->swa[i].member == m->id) return (int)i;
  if (!create) return -1;
  if (i == DG_FIELDS) { error(d, "SWA member capacity", m->name); return -1; }
  d->swa_count++;
  d->swa[i].member = m->id;
  d->swa[i].volume = 255;
  d->swa[i].channel = 4; // SWA's independent channel, after the four score channels.
  return (int)i;
}
static unsigned swa_state(dg_runtime_t *d, unsigned i) {
  unsigned ch = d->swa[i].channel;
  if (d->swa[i].state == 3 &&
      (d->sounds[ch] != d->swa[i].member || !d->platform.sound_busy ||
       !d->platform.sound_busy(d->context, ch))) d->swa[i].state = 5;
  return d->swa[i].state;
}
bool swa_get(dg_runtime_t *d, const char *name, lv_t owner, lv_t *out) {
  if (lv_type(owner) != LV_MEMBER) return false;
  const dg_member_t *m = dg_member(d, (uint32_t)lv_id(owner));
  if (!m || m->source_xtra != 6) return false;
  lv_runtime_t *r = d->values;
  int i = swa_slot(d, m, true); if (i < 0) return true;
  bool available = m->asset && *m->asset && m->rate && m->samples;
  if (eq(name, "state")) *out = lv_num(swa_state(d, (unsigned)i));
  else if (eq(name, "percentplayed")) {
    unsigned state = swa_state(d, (unsigned)i);
    double position = d->platform.sound_position ? d->platform.sound_position(d->context, d->swa[i].channel) : 0;
    double duration = m->rate ? (double)m->samples * 1000 / m->rate : 0;
    *out = lv_num(state == 5 ? 100 : state == 3 && duration > 0 ? fmin(100, position * 100 / duration) : 0);
  }
  else if (eq(name, "percentstreamed")) *out = lv_num(available ? 100 : 0);
  else if (eq(name, "duration")) *out = lv_num(m->rate ? (double)m->samples * 1000 / m->rate : 0);
  else if (eq(name, "volume")) *out = lv_num(d->swa[i].volume);
  else if (eq(name, "soundchannel")) *out = lv_num(d->swa[i].channel + 1);
  else if (eq(name, "samplerate")) *out = lv_num(m->rate);
  else if (eq(name, "url") || eq(name, "streamname") || eq(name, "filename"))
    *out = lv_text(r, m->text ? m->text : "", false);
  else return false;
  return true;
}
bool swa_set(dg_runtime_t *d, const char *name, lv_t owner, lv_t value) {
  if (lv_type(owner) != LV_MEMBER) return false;
  const dg_member_t *m = dg_member(d, (uint32_t)lv_id(owner));
  if (!m || m->source_xtra != 6) return false;
  int i = swa_slot(d, m, true); if (i < 0) return true;
  if (eq(name, "volume")) {
    unsigned v = (unsigned)fmax(0, fmin(255, lv_number(d->values, value)));
    d->swa[i].volume = (uint16_t)v;
    unsigned ch = d->swa[i].channel;
    if (d->sounds[ch] == m->id) d->channel_volume[ch] = (uint16_t)v;
    return true;
  }
  return false;
}
bool swa_call(dg_runtime_t *d, const char *name, unsigned argc, const lv_t *args, lv_t *out) {
  if (argc != 1 || lv_type(args[0]) != LV_MEMBER) return false;
  const dg_member_t *m = dg_member(d, (uint32_t)lv_id(args[0]));
  if (!m || m->source_xtra != 6 ||
      !(eq(name, "play_frame") || eq(name, "play") || eq(name, "stop") || eq(name, "preloadbuffer"))) return false;
  int i = swa_slot(d, m, true); if (i < 0) return true;
  unsigned ch = d->swa[i].channel;
  if (eq(name, "stop")) {
    if (d->sounds[ch] == m->id) play_member(d, ch, NULL);
    if (d->sounds[ch] == m->id) d->sounds[ch] = 0;
    d->swa[i].state = 0;
  } else if (!m->asset || !*m->asset || !m->rate || !m->samples) {
    d->swa[i].state = 9;
    if (d->platform.trace) {
      char message[160];
      snprintf(message, sizeof(message), "SWA_FILE_ERROR %s %s", m->name, m->text ? m->text : "");
      d->platform.trace(d->context, message);
    }
  } else if (eq(name, "preloadbuffer")) d->swa[i].state = 2;
  else {
    d->sound_puppet[ch] = true;
    d->sounds[ch] = m->id;
    d->sound_serial[ch]++;
    d->channel_volume[ch] = d->swa[i].volume;
    play_member(d, ch, m);
    d->swa[i].state = 3;
  }
  *out = lv_num(0);
  return true;
}

