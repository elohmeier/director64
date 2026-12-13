// Lingo property getter/setter and command dispatch bridge for Director.
#include "director_internal.h"
#include "buttons.h"
#include "flash_runtime.h"
#include "user_files.h"
#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static inline bool eq(const char *a, const char *b) { return dg_eq(a, b); }
static inline void error(dg_runtime_t *d, const char *op, const char *name) {
  dg_error(d, op, name);
}
static inline void script_error(dg_runtime_t *d, const char *op, const char *name) {
  dg_script_error(d, op, name);
}
static inline dg_sprite_t *sprite(dg_runtime_t *d, lv_t owner) {
  return dg_sprite(d, owner);
}
static inline int field(dg_runtime_t *d, uint32_t member) {
  return dg_field(d, member);
}
static inline unsigned member_cast(dg_runtime_t *d, uint32_t id) {
  return dg_member_cast(d, id);
}
static inline bool member_looping(dg_runtime_t *d, const dg_member_t *m) {
  return dg_member_looping(d, m);
}
static inline lv_t reference(lv_runtime_t *r, const char *kind, lv_t value, lv_t lib) {
  return dg_reference(r, kind, value, lib);
}
static inline void sprite_rect(dg_runtime_t *d, const dg_sprite_t *s,
                               int *l, int *t, int *r, int *b) {
  dg_sprite_rect(d, s, l, t, r, b);
}
static inline const char *basename_(const char *path) { return dg_basename(path); }
static inline unsigned frame_number(dg_runtime_t *d, lv_t value) {
  return dg_frame_number(d, value);
}
static inline dg_runtime_t *sound_host(dg_runtime_t *d) { return dg_sound_host(d); }
static inline void play_member(dg_runtime_t *d, unsigned ch, const dg_member_t *m) {
  dg_play_member(d, ch, m);
}
static inline lv_t behavior_property(dg_runtime_t *d, unsigned ch, const char *name) {
  return dg_behavior_property(d, ch, name);
}
static inline void set_member(dg_sprite_t *s, uint32_t id) { dg_set_member(s, id); }
static inline unsigned native_xtra_count(const dg_profile_t *p) {
  return dg_native_xtra_count(p);
}
static inline unsigned native_xtra_index(const dg_profile_t *p, unsigned n) {
  return dg_native_xtra_index(p, n);
}
static inline const char *native_xtra_name(unsigned id) {
  return dg_native_xtra_name(id);
}
static inline void cancel_fade(dg_runtime_t *d, unsigned ch) { dg_cancel_fade(d, ch); }
static inline void start_fade(dg_runtime_t *d, unsigned ch, unsigned from,
                              unsigned to, uint32_t ticks, bool restore) {
  dg_start_fade(d, ch, from, to, ticks, restore);
}
static inline void set_position(dg_runtime_t *d, dg_sprite_t *s, int x, int y) {
  dg_set_position(d, s, x, y);
}
static inline bool palette_command(dg_runtime_t *d, uint32_t id, bool score_cmd) {
  return dg_palette_command(d, id, score_cmd);
}
static inline const lv_handler_t *resolve_script(lv_runtime_t *r, lv_t script,
                                                 const char *name,
                                                 const lv_movie_t **owner) {
  return dg_resolve_script(r, script, name, owner);
}
static inline void event_channel_changed(dg_runtime_t *d, unsigned i) {
  dg_event_channel_changed(d, i);
}
static inline void cursor_set(dg_runtime_t *d, dg_cursor_t *target, lv_t value) {
  dg_cursor_set(d, target, value);
}
static inline lv_t cursor_get(dg_runtime_t *d, dg_cursor_t value) {
  return dg_cursor_get(d, value);
}
static inline void apply(const dg_runtime_t *d, dg_sprite_t *s,
                         const dg_spec_t *v, unsigned mask) {
  dg_apply_spec(d, s, v, mask);
}
static inline bool call(lv_runtime_t *r, const char *name, unsigned argc,
                        const lv_t *a, lv_t *out, bool *yield) {
  return dg_call(r, name, argc, a, out, yield);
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
  if (dg_p_d7_up(&d->profile)) {
    // A property list from frame to name, as Director 7 and later answer it:
    // Löwenzahn 8's sailing reads getProp(the markerList, marker(0)) and
    // Mucklas HUSET reads getOne(the markerList, "hopp").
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
static __attribute__((noinline)) lv_t label_list(lv_runtime_t *r, dg_runtime_t *d) {
  static char buf[8192];
  size_t pos = 0;
  for (unsigned i = 0; d->movie && i < d->movie->label_count; i++) {
    const char *s = d->movie->labels[i].name;
    size_t len = strlen(s);
    if (pos + len + 2 >= sizeof(buf)) break;
    memcpy(buf + pos, s, len);
    pos += len;
    buf[pos++] = '\r';
  }
  buf[pos] = 0;
  return lv_text(r, buf, false);
}
lv_t dg_get_value(lv_runtime_t *r, const char *name, lv_t owner) {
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
  } else if (dg_p_d8(&d->profile)) {
    lv_t img_result = {0};
    if (dg_imaging_get(d, name, owner, &img_result)) return img_result;
  }
  if (lv_type(owner) == LV_VOID) {
    if (ln == LN_IDLEHANDLERPERIOD)
      return lv_num(d->idle_handler_period);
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
        unsigned sw = d->profile.stage_width ? d->profile.stage_width : 640u;
        unsigned sh = d->profile.stage_height ? d->profile.stage_height : 480u;
        lv_t rect = lv_rect(r, 0, 0, (int)sw, (int)sh);
        return lv_list(r, 12,
                       (lv_t[]){lv_text(r, "rect", true), rect,
                                lv_text(r, "sourcerect", true), rect,
                                lv_text(r, "drawrect", true), rect,
                                lv_text(r, "bgcolor", true), lv_make(LV_COLOR, (int32_t)d->stage_color),
                                lv_text(r, "image", true), lv_make(LV_IMAGE, 0),
                                lv_text(r, "picture", true), lv_make(LV_IMAGE, 0)}, true);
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
        return lv_num((int32_t)(d->profile.stage_width ? d->profile.stage_width : 640u));
      if (ln == LN_STAGEBOTTOM)
        return lv_num((int32_t)(d->profile.stage_height ? d->profile.stage_height : 480u));
      if (ln == LN_DESKTOPRECTLIST) {
        unsigned sw = d->profile.stage_width ? d->profile.stage_width : 640u;
        unsigned sh = d->profile.stage_height ? d->profile.stage_height : 480u;
        return lv_list(r, 1, (lv_t[]){lv_rect(r, 0, 0, (int)sw, (int)sh)}, false);
      }
      if (ln == LN_MARKERLIST)
        return marker_list(r, d);
      if (ln == LN_LABELLIST)
        return label_list(r, d);
      if (ln == LN_FRAMESCRIPT) {
        uint32_t id = d->score[0].script;
        unsigned cast = id ? member_cast(d, id) : 0;
        return lv_num(id ? ((cast ? cast - 1 : 0) << 17) | (id & 65535) : 0);
      }
      if (ln == LN_FRAMEPALETTE) {
        uint32_t id = d->score[5].member;
        if ((int32_t)id < 0) return lv_num((int32_t)id);
        unsigned cast = id ? member_cast(d, id) : 0;
        return lv_num(id ? ((cast ? cast - 1 : 0) << 17) | (id & 65535) : 0);
      }
      if (ln == LN_PAUSESTATE)
        return lv_num(d->source_paused ? 1 : 0);
      if (ln == LN_ENVIRONMENT) {
        return lv_list(r, 10,
                       (lv_t[]){lv_symbol(r, "runmode"), lv_text(r, "Projector", false),
                                lv_symbol(r, "platform"), lv_text(r, "Windows,32", false),
                                lv_symbol(r, "colordepth"), lv_num(d->color_depth),
                                lv_symbol(r, "osversion"), lv_text(r, "Windows XP", false),
                                lv_symbol(r, "productversion"), lv_text(r, "8.5.1", false)},
                       true);
      }
      if (ln == LN_COLORQD || ln == LN_CENTERSTAGE)
        return lv_num(1);
      if (ln == LN_ABBRDATE)
        return lv_text(r, "Sun, Oct 11, 2026", false);
      if (ln == LN_DATE || ln == LN_SHORTDATE)
        return lv_text(r, "11.10.2026", false);
      if (ln == LN_LONGTIME || ln == LN_SHORTTIME || ln == LN_TIME) {
        unsigned seconds = d->ticks / 60u;
        char text[16];
        if (ln == LN_LONGTIME)
          snprintf(text, sizeof(text), "%u:%02u:%02u", 10 + seconds / 3600u % 12u,
                   seconds / 60u % 60u, seconds % 60u);
        else
          snprintf(text, sizeof(text), "%u:%02u", 10 + seconds / 3600u % 12u,
                   seconds / 60u % 60u);
        return lv_text(r, text, false);
      }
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
      if (ln == LN_KEYUPSCRIPT) return lv_text(r, d->key_up_script, false);
    }
    if (ln == LN_LABELLIST)
      return label_list(r, d);
    if (ln == LN_FRAMESCRIPT) {
      uint32_t id = d->score[0].script;
      return lv_num(id & 65535);
    }
    if (ln == LN_FRAMEPALETTE) {
      uint32_t id = d->score[5].member;
      return lv_num((int32_t)id < 0 ? (int32_t)id : (int32_t)(id & 65535));
    }
    if (ln == LN_PAUSESTATE)
      return lv_num(d->source_paused ? 1 : 0);
    if (ln == LN_COLORQD || ln == LN_CENTERSTAGE)
      return lv_num(1);
    if (ln == LN_IDLEREADCHUNKSIZE)
      return lv_num(32768);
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
    if ((ln == LN_IDLELOADMODE) || (ln == LN_PRELOADEVENTABORT) ||
        (ln == LN_IDLELOADTAG))
      return lv_num(0);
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
    if (ln == LN_LINESIZE)
      return lv_num((s->value.thickness & 15) ? (s->value.thickness & 15) - 1 : 0);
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
    } else if (modern && ln == LN_ORIGINMODE) {
      return lv_symbol(r, "center");
    } else if (modern && (ln == LN_ORIGINH || ln == LN_ORIGINV)) {
      return lv_num(0);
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
    if (d10 && ln == LN_PAN)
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
    if (ln == LN_MEMBER) {
      uint32_t id = d->sounds[lv_id(owner) - 1];
      return id ? lv_make(LV_MEMBER, (int32_t)id) : (lv_t){0};
    }
  } else if (modern && lv_type(owner) == LV_XTRA) {
    if (ln == LN_NAME)
      return lv_text(r, native_xtra_name((unsigned)lv_id(owner)), false);
  } else if (lv_type(owner) == LV_MEMBER || lv_type(owner) == LV_FIELD) {
    const dg_member_t *m = dg_member(d, (uint32_t)lv_id(owner));
    if (modern && ln==LN_HILITE && m && m->type==7)
      return lv_num(dg_button_hilite(d,m->id));
    if (ln == LN_PATTERN) return lv_num(dg_member_pattern(d,m));
    if (modern && ln == LN_FILLMODE)
      return lv_symbol(r, (m && m->vector_shape && !m->vector_shape->filled) ? "none" : "solid");
    if (modern && ln == LN_DEFAULTRECT)
      return lv_rect(r, 0, 0, m ? m->width : 0, m ? m->height : 0);
    if (modern && (ln == LN_PALETTEREF || ln == LN_PALETTE))
      return lv_symbol(r, "systemwin");
    if (modern && ln == LN_DITHER)
      return lv_num(0);
    if (modern && ln == LN_COMMENTS)
      return lv_text(r, "", false);
    if (modern && ln == LN_MEMBER)
      return owner;
    if (modern && ln == LN_HTML) {
      lv_t txt = lv_get(r, NULL, "text", owner);
      const char *raw = lv_cstr(r, txt);
      static char html_buf[4096];
      snprintf(html_buf, sizeof(html_buf), "<html><body>%s</body></html>", raw ? raw : "");
      return lv_text(r, html_buf, false);
    }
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
        if (ln == LN_NUMBER) {
          unsigned num = (unsigned)lv_id(owner) & 65535u;
          if (!num) return lv_num(-1);
          unsigned cast = member_cast(d, (uint32_t)lv_id(owner));
          return lv_num((cast > 1 ? (cast - 1) << 17 : 0) | num);
        }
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
    if (ln == LN_NUMBER) {
      unsigned cast = member_cast(d, (uint32_t)lv_id(owner));
      return lv_num((cast > 1 ? (cast - 1) << 17 : 0) | m->number);
    }
    if (ln == LN_MEMBERNUM)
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
void dg_set_value(lv_runtime_t *r, const char *name, lv_t owner, lv_t value) {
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
  if (!d10 &&
      (dg_p_d8(&d->profile) || (modern && lv_type(owner) == LV_MEMBER && ln == LN_REGPOINT)) &&
      dg_imaging_set(d, name, owner, value))
    return;
  if (lv_type(owner) == LV_VOID) {
    if (ln == LN_IDLEHANDLERPERIOD) {
      d->idle_handler_period = (int32_t)lv_integer(r, value);
      return;
    }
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
    if (extended && ((ln == LN_MOUSEDOWNSCRIPT) || (ln == LN_KEYDOWNSCRIPT) || (ln == LN_KEYUPSCRIPT))) {
      char *target = (ln == LN_MOUSEDOWNSCRIPT) ? d->mouse_down_script
                   : (ln == LN_KEYDOWNSCRIPT)   ? d->key_down_script
                                                : d->key_up_script;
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
    if ((ln == LN_IDLELOADMODE) || (ln == LN_PRELOADEVENTABORT) ||
        (ln == LN_IDLELOADTAG) || (ln == LN_IDLEREADCHUNKSIZE) ||
        (ln == LN_CENTERSTAGE))
      return;
    // the alertHook names a script that would answer alerts; the port's
    // alerts are traced, never shown.
    if (modern && ln == LN_ALERTHOOK)
      return;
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
        s->auto_mask |= DG_AUTO_FLIP_H;
        return;
      }
      if (ln == LN_FLIPV) {
        s->flip_v = lv_truth(r, value);
        s->auto_mask |= DG_AUTO_FLIP_V;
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
    if (modern && (ln == LN_ORIGINMODE || ln == LN_ORIGINH || ln == LN_ORIGINV ||
                   ln == LN_SCALEMODE || ln == LN_TWEENED))
      return;
    if (ln == LN_LOCH || ln == LN_LOCV || (d10 && ln == LN_BLENDLEVEL) || ln == LN_BLEND ||
        ln == LN_WIDTH || ln == LN_HEIGHT || ln == LN_LINESIZE || ln == LN_FORECOLOR ||
        (modern && (ln == LN_COLOR || ln == LN_BACKCOLOR || ln == LN_BGCOLOR)) ||
        ln == LN_LEFT || ln == LN_RIGHT || ln == LN_TOP || ln == LN_BOTTOM) {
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
      if (ln == LN_LINESIZE) {
        if (v < 0)
          v = 0;
        if (v > 14)
          v = 14;
        s->value.thickness = (uint8_t)((s->value.thickness & ~15u) | (unsigned)(v + 1));
        s->auto_mask |= DG_THICKNESS;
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
    if (d10 && (ln == LN_PAN) && lv_id(owner) >= 1 && (unsigned)lv_id(owner) <= sound_max) {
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
    if (ln == LN_PURGEPRIORITY || ln == LN_PRELOADTIME)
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
          (ln == LN_FLASHRECT) || (ln == LN_ORIGINPOINT) ||
          (ln == LN_FILLMODE) || (ln == LN_DEFAULTRECT) ||
          (ln == LN_PALETTEREF) || (ln == LN_PALETTE) || (ln == LN_DITHER))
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
  if (d10 && d10_flash_set(d, name, owner, value))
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
  if (METHOD("readtoken")) {
    if (!f->opened || f->position >= f->length) {
      *out = lv_text(r, "", false);
      return true;
    }
    const char *skip_s = argc > 1 ? lv_cstr(r, a[1]) : "";
    const char *break_s = argc > 2 ? lv_cstr(r, a[2]) : "";
    while (f->position < f->length && *skip_s && strchr(skip_s, f->data[f->position]))
      f->position++;
    unsigned begin = f->position;
    while (f->position < f->length && (!*break_s || !strchr(break_s, f->data[f->position])))
      f->position++;
    if (f->position < f->length && *skip_s == '\0')
      f->position++;
    *out = lv_bytes(r, f->data + begin, f->position - begin);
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
bool dg_call_value(lv_runtime_t *r, const char *name, unsigned argc,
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
  if (!d10 && dg_p_d8(&d->profile) && dg_imaging_call(d, name, argc, a, out)) return true;
  if (argc == 0 && (ln == LN_TICKS || ln == LN_MILLISECONDS || ln == LN_KEY)) {
    if (ln == LN_KEY) {
      char text[2] = {dg_p_cap_keyboard(&d->profile) ? (char)d->key_character : 0, 0};
      *out = lv_text(r, text, false);
    } else {
      *out = lv_num(ln == LN_TICKS ? (double)d->ticks : (double)(d->clock / 60000u));
    }
    return true;
  }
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
        // Director 8.5.1r104 verified on native Windows (schatten-probe):
        // messaging a newly entered sprite during an earlier channel's
        // beginSprite delivers the target's beginSprite first, once, so
        // sprite(30).setMyNames() sees pSprite initialized and beginSprite
        // does not overwrite the state setMyNames populated afterward.
        if (d85 && channel > 0 && d->begin_pending[channel] && !eq(event, "beginsprite")) {
          dg_dispatch_begin_sprite(d, channel);
          if (r->failed) return true;
          list = r->roots[DG_BEHAVIOR_ROOT + channel];
        }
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
    // isPastCuePoint(sound(n), cueNameOrIndex): returns 1 once playback on the
    // channel has reached or passed the named/indexed cue point (Loewenzahn 3
    // I1HASE.DXR sound sync).
    if (ln == LN_ISPASTCUEPOINT && argc == 2) {
      int ch_num = lv_type(a[0]) == LV_SOUND ? (int)lv_id(a[0]) : N(0);
      unsigned sound_max = dg_p_sound_channels(&d->profile);
      if (ch_num < 1 || (unsigned)ch_num > sound_max) {
        *out = lv_num(0);
        return true;
      }
      unsigned ch = (unsigned)(ch_num - 1);
      const dg_member_t *m = dg_member(d, d->sounds[ch]);
      if (!m || !m->cue_count) {
        *out = lv_num(0);
        return true;
      }
      unsigned pos =
          d->platform.sound_position ? d->platform.sound_position(d->context, ch) : 0u;
      bool passed = false;
      if (lv_type(a[1]) == LV_NUMBER) {
        long idx = lv_integer(r, a[1]);
        if (idx >= 1 && (unsigned)idx <= m->cue_count)
          passed = pos >= m->cues[idx - 1].milliseconds ||
                   (d->cue_state[ch].serial == d->sound_serial[ch] &&
                    d->cue_state[ch].next >= (unsigned)idx);
      } else {
        const char *cue_name = lv_cstr(r, a[1]);
        for (unsigned i = 0; i < m->cue_count; i++) {
          if (m->cues[i].name && eq(m->cues[i].name, cue_name)) {
            passed = pos >= m->cues[i].milliseconds ||
                     (d->cue_state[ch].serial == d->sound_serial[ch] &&
                      d->cue_state[ch].next > i);
            break;
          }
        }
      }
      *out = lv_num(passed ? 1 : 0);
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
      if (argc < 1 || argc > 2) {
        error(d, "argument count", name);
        return true;
      }
      if (d->platform.trace) {
        lv_t msg = a[0];
        if (lv_type(msg) != LV_STRING && argc == 2 && lv_type(a[1]) == LV_PROPLIST) {
          lv_t m = lv_index_get(r, a[1], lv_text(r, "message", true));
          if (lv_type(m) == LV_STRING) msg = m;
        }
        d->platform.trace(d->context, lv_cstr(r, msg));
      }
      if (argc == 2) *out = lv_num(0);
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
  if (((ln == LN_CONSTRAINH) || (ln == LN_CONSTRAINV)) && argc == 2) {
    // D2+ builtins clamp coordinates to the channel's live, inclusive bounds.
    int channel = N(0), value = N(1);
    *out = lv_num(0);
    if (channel > 0 && (unsigned)channel < dg_p_sprite_limit(&d->profile)) {
      int left, top, right, bottom;
      dg_bounds(d, (unsigned)channel, &left, &top, &right, &bottom);
      int low = (ln == LN_CONSTRAINH) ? left : top;
      int high = (ln == LN_CONSTRAINH) ? right : bottom;
      *out = lv_num(value < low ? low : value > high ? high : value);
    }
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
          apply(d, s, &d->score[index + 5], DG_ALL);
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
    if (argc > 1) {
      error(d, "argument count", name);
      return true;
    }
    int index = argc ? N(0) : 0, l, t, rr, b;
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
    const char *lib = basename_(lv_cstr(r, a[0]));
    if (!eq(lib, "fileio") && !eq(lib, "fileio.x32") && !eq(lib, "fileio.dll") &&
        !eq(lib, "filextra") && !eq(lib, "filextra.x32") && !eq(lib, "filextra.dll"))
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
  if ((ln == LN_PAUSE || ln == LN_CONTINUE) && argc == 0) {
    d->source_paused = (ln == LN_PAUSE);
    return true;
  }
  if (modern && (ln == LN_HANDLERS) && argc == 1 &&
      (lv_type(a[0]) == LV_INSTANCE || lv_type(a[0]) == LV_SCRIPT)) {
    lv_t script = lv_type(a[0]) == LV_SCRIPT ? a[0] : lv_get(r, NULL, "script", a[0]);
    lv_t names[128];
    unsigned count = 0;
    const dg_movie_t *movie =
        lv_type(script) == LV_SCRIPT ? dg_loaded(d, DG_ID_FILE(lv_id(script))) : NULL;
    unsigned cast = DG_ID_CAST(lv_id(script));
    if (movie && cast && cast <= movie->cast_count) {
      const char *cast_name = movie->casts[cast - 1].name;
      unsigned member = (uint32_t)lv_id(script) & 65535;
      for (unsigned i = 0; i < movie->code->count && count < 128; i++) {
        const lv_handler_t *h = &movie->code->handlers[i];
        if (h->member == member && eq(h->cast, cast_name))
          names[count++] = lv_symbol(r, h->name);
      }
    }
    *out = lv_list(r, count, names, false);
    return true;
  }
  if (ln == LN_GETHOURS || ln == LN_GETMINUTES || ln == LN_GETSECONDS || ln == LN_GETYEAR) {
    ARITY(0);
    time_t now = time(NULL);
    struct tm local = *localtime(&now);
    *out = lv_num(ln == LN_GETHOURS     ? local.tm_hour
                  : ln == LN_GETMINUTES ? local.tm_min
                  : ln == LN_GETYEAR    ? local.tm_year + 1900
                                        : local.tm_sec);
    return true;
  }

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
