#ifndef DIRECTOR64_WEB_COMPOSITOR_DAMAGE_H
#define DIRECTOR64_WEB_COMPOSITOR_DAMAGE_H

// Exact damage-rectangle tracking for incremental stage redraws.
// Every pixel outside the computed disjoint damage rects sees the exact same
// ordered subsequence of immutable sprites as the previous scene, so skipping
// those pixels is bit-for-bit identical to a full-stage recomposite.
enum { WC_DAMAGE_RECTS = 4 };

typedef struct {
  int l, t, r, b;
} wc_rect_t;

typedef struct wc_scene_item {
  uint16_t channel;
  uint8_t direct;
  uint8_t sprite_type;
  uint32_t member_id;
  const dg_member_t *member;
  const dg_member_t *mask;
  int16_t x, y, width, height, loc_z;
  uint8_t ink, blend, flags, fore, back, thickness, spec_stretch;
  uint32_t fore_rgb, back_rgb;
  int32_t rotation, skew;
  bool stretch, flip_h, flip_v, custom_quad;
  float quad[8];
  unsigned film_frame;
  uint16_t film_instance;
  uint8_t flash_variant, flash_clock;
  unsigned pattern;
  bool button_hilite;
  uint64_t film_sig[2];
  wc_rect_t bounds;
  bool dynamic;
} wc_scene_item_t;

static inline bool damage_rect_empty(wc_rect_t r) {
  return r.r <= r.l || r.b <= r.t;
}

static inline uint64_t damage_rect_area(wc_rect_t r) {
  return damage_rect_empty(r)
             ? 0
             : (uint64_t)(r.r - r.l) * (uint64_t)(r.b - r.t);
}

static inline wc_rect_t damage_rect_union(wc_rect_t a, wc_rect_t b) {
  return (wc_rect_t){a.l < b.l ? a.l : b.l, a.t < b.t ? a.t : b.t,
                     a.r > b.r ? a.r : b.r, a.b > b.b ? a.b : b.b};
}

static inline bool damage_rect_touches(wc_rect_t a, wc_rect_t b) {
  return a.l <= b.r && b.l <= a.r && a.t <= b.b && b.t <= a.b;
}

static bool damage_member_static(dg_runtime_t *d, const dg_member_t *m,
                                 unsigned ink, unsigned depth) {
  if (!m)
    return true;
  if (depth > 4 || m->source_xtra || m->flash_clip_count ||
      m->flash_field_count || m->flash_direct_to_stage || dg_is_video(m) ||
      dg_member_image(d, m->id))
    return false;
  if (ink == 9) {
    const dg_member_t *mask = dg_member(d, m->id + 1);
    if (mask && mask->type == 1 && dg_member_image(d, mask->id))
      return false;
  }
  if (depth > 0 && dg_button_kind(m))
    return false;
  if (m->type == 1 || m->type == 5 || m->type == 12)
    return !dg_button_kind(m);
  if (m->type == 8)
    return true;
  if (m->type == 3 || m->type == 7) {
    if (d->hilite_member == m->id)
      return false;
    for (unsigned j = 0; j < d->field_count; j++)
      if (d->field_members[j] == m->id)
        return false;
    for (unsigned j = 0; j < d->text_format_count; j++)
      if (d->text_format_members[j] == m->id)
        return false;
    return true;
  }
  return false;
}

static void damage_sig_bytes(uint64_t sig[2], const void *data, size_t len) {
  const uint8_t *p = (const uint8_t *)data;
  for (size_t i = 0; i < len; i++) {
    sig[0] = (sig[0] ^ p[i]) * UINT64_C(1099511628211);
    sig[1] = (sig[1] * UINT64_C(6364136223846793005)) + p[i] + UINT64_C(1442695040888963407);
  }
}

static bool damage_film_frame_static(dg_runtime_t *d,
                                     const dg_film_frame_t *frame,
                                     unsigned depth, uint64_t sig[2]) {
  if (!frame || depth > 4)
    return false;
  damage_sig_bytes(sig, &frame->count, sizeof(frame->count));
  for (unsigned k = 0; k < frame->count; k++) {
    const dg_film_layer_t *item = &frame->layers[k];
    damage_sig_bytes(sig, &item->channel, sizeof(item->channel));
    damage_sig_bytes(sig, &item->film_frame, sizeof(item->film_frame));
    damage_sig_bytes(sig, &item->value, sizeof(item->value));
    damage_sig_bytes(sig, &item->affine, sizeof(item->affine));
    if (item->affine)
      damage_sig_bytes(sig, item->matrix, sizeof(item->matrix));
    if (item->asset)
      damage_sig_bytes(sig, item->asset, strlen(item->asset) + 1);
    if (!item->value.member && (!item->asset || !*item->asset))
      return false; // Flash overlay field or dynamic placeholder.
    if (item->asset && *item->asset)
      continue; // Immutable raster pose asset.
    const dg_member_t *lm = dg_member(d, item->value.member);
    if (!lm)
      continue;
    if (lm->type == 2) {
      if (lm->source_xtra || lm->flash_clip_count || lm->flash_field_count ||
          lm->flash_direct_to_stage || lm->film_track_count)
        return false;
      if (lm->film_frames) {
        dg_sprite_t child = {.value = item->value,
                             .film_frame = item->film_frame};
        const dg_film_frame_t *sub =
            &lm->film_frames[dg_film_storage_pose(lm, &child)];
        if (!damage_film_frame_static(d, sub, depth + 1, sig))
          return false;
      }
      if (item->value.ink == 9) {
        const dg_member_t *mask = dg_member(d, lm->id + 1);
        if (mask && mask->type == 1 && dg_member_image(d, mask->id))
          return false;
      }
    } else if (!damage_member_static(d, lm, item->value.ink, depth + 1)) {
      return false;
    }
  }
  return true;
}

static bool damage_sprite_static(dg_runtime_t *d, unsigned channel,
                                 const dg_sprite_t *s, const dg_member_t *m,
                                 uint64_t sig[2]) {
  sig[0] = UINT64_C(14695981039346656037);
  sig[1] = UINT64_C(0x9e3779b97f4a7c15);
  if (!m)
    return true;
  if (m->type == 2) {
    const bool d10 = dg_p_d10(&d->profile);
    if (m->source_xtra || m->flash_clip_count || m->flash_field_count ||
        m->flash_direct_to_stage || (d10 && dg_film_driven(d, channel)))
      return false;
    if (s->value.ink == 9) {
      const dg_member_t *mask = dg_member(d, m->id + 1);
      if (mask && mask->type == 1 && dg_member_image(d, mask->id))
        return false;
    }
    if (!d10 || (!m->film_frames && !m->film_track_count))
      return true; // Pre-baked film pose asset keyed solely by sprite state.
    if (m->film_frames)
      return damage_film_frame_static(
          d, &m->film_frames[dg_film_storage_pose(m, s)], 0, sig);
    dg_film_frame_t resolved;
    dg_film_layer_t *layers = dg_film_frame_resolve(d, channel, s, m, &resolved);
    if (!layers)
      return false;
    bool ok = damage_film_frame_static(d, &resolved, 0, sig);
    free(layers);
    return ok;
  }
  return damage_member_static(d, m, s->value.ink, 0);
}

static bool damage_item_equal(const wc_scene_item_t *a,
                              const wc_scene_item_t *b) {
  if (a->dynamic || b->dynamic)
    return false;
  if (a->channel != b->channel || a->direct != b->direct ||
      a->sprite_type != b->sprite_type || a->member_id != b->member_id ||
      a->member != b->member || a->mask != b->mask || a->x != b->x ||
      a->y != b->y || a->width != b->width || a->height != b->height ||
      a->loc_z != b->loc_z || a->ink != b->ink || a->blend != b->blend ||
      a->flags != b->flags || a->fore != b->fore || a->back != b->back ||
      a->thickness != b->thickness || a->spec_stretch != b->spec_stretch ||
      a->fore_rgb != b->fore_rgb || a->back_rgb != b->back_rgb ||
      a->rotation != b->rotation || a->skew != b->skew ||
      a->stretch != b->stretch || a->flip_h != b->flip_h ||
      a->flip_v != b->flip_v || a->custom_quad != b->custom_quad ||
      a->film_frame != b->film_frame || a->film_instance != b->film_instance ||
      a->flash_variant != b->flash_variant || a->flash_clock != b->flash_clock ||
      a->pattern != b->pattern || a->button_hilite != b->button_hilite ||
      a->film_sig[0] != b->film_sig[0] || a->film_sig[1] != b->film_sig[1] ||
      a->bounds.l != b->bounds.l ||
      a->bounds.t != b->bounds.t || a->bounds.r != b->bounds.r ||
      a->bounds.b != b->bounds.b)
    return false;
  if (a->custom_quad && memcmp(a->quad, b->quad, sizeof(a->quad)) != 0)
    return false;
  return true;
}

static bool damage_snapshot(wc_t *c, dg_runtime_t *d, const uint16_t *order,
                            unsigned count, wc_scene_item_t **out_items,
                            unsigned *out_count, unsigned *out_cap) {
  const bool d10 = dg_p_d10(&d->profile);
  const bool cap_text_box = dg_p_cap_text_box(&d->profile);
  unsigned used = 0;
  for (unsigned direct = 0; direct < 2; direct++) {
    if (direct && !d10)
      continue;
    for (unsigned draw = 0; draw < count; draw++) {
      unsigned i = order[draw];
      const dg_sprite_t *s = &d->sprites[i];
      const dg_member_t *m = dg_member(d, s->value.member);
      if (d10 && (m && m->flash_direct_to_stage) != !!direct)
        continue;
      if (m && (m->type == 4 || m->type == 6 || m->type == 11 || m->type == 14))
        continue;
      if (m && (m->type == 1 || m->type == 2 || m->type == 5 || m->type == 12) &&
          (!m->width || !m->height) && (!d10 || !dg_member_image(d, m->id)))
        continue;
      bool forced_opaque =
          direct || (d10 && dg_film_container_effects(d, m));
      if (!s->visible || !s->value.type ||
          (!forced_opaque && !dg_sprite_opacity(d, s)))
        continue;
      int l, t, r, b;
      dg_sprite_bounds(d, s, &l, &t, &r, &b);
      if (d10 && m && m->flash_field_count) {
        l = 0;
        t = 0;
        r = (int)c->width;
        b = (int)c->height;
      }
      if (cap_text_box && m && (m->type == 3 || m->type == 7)) {
        dg_text_box_settings_t box;
        if (dg_text_box_settings(d, m->id, &box) && box.present) {
          int gl = (int)box.margin, gt = (int)box.margin / 2,
              gb = (int)box.margin - gt, n = (int)box.border,
              sh = (int)box.shadow;
          l -= gl + n;
          t -= gt + n;
          r += gl + n + (sh > 0 ? sh : 0);
          b += gb + n + (sh > 0 ? sh : 0);
          if (sh < 0) {
            l += sh;
            t += sh;
          }
        }
      }
      if (l < 0) l = 0;
      if (t < 0) t = 0;
      if (r > (int)c->width) r = (int)c->width;
      if (b > (int)c->height) b = (int)c->height;
      if (r <= l || b <= t)
        continue;
      if (used == *out_cap) {
        unsigned next = *out_cap ? *out_cap * 2 : 64;
        wc_scene_item_t *grown = realloc(*out_items, next * sizeof(*grown));
        if (!grown)
          return false;
        *out_items = grown;
        *out_cap = next;
      }
      const dg_member_t *mask =
          m && s->value.ink == 9 ? dg_member(d, m->id + 1) : NULL;
      uint64_t film_sig[2] = {0, 0};
      bool is_static = damage_sprite_static(d, i, s, m, film_sig);
      wc_scene_item_t item = {
          .channel = (uint16_t)i,
          .direct = (uint8_t)direct,
          .sprite_type = s->value.type,
          .member_id = s->value.member,
          .member = m,
          .mask = mask,
          .x = s->value.x,
          .y = s->value.y,
          .width = s->value.width,
          .height = s->value.height,
          .loc_z = s->value.loc_z,
          .ink = s->value.ink,
          .blend = s->value.blend,
          .flags = s->value.flags,
          .fore = s->value.fore,
          .back = s->value.back,
          .thickness = s->value.thickness,
          .spec_stretch = s->value.stretch,
          .fore_rgb = s->value.fore_rgb,
          .back_rgb = s->value.back_rgb,
          .rotation = s->value.rotation,
          .skew = s->value.skew,
          .stretch = s->stretch,
          .flip_h = s->flip_h,
          .flip_v = s->flip_v,
          .custom_quad = s->custom_quad,
          .film_frame = s->film_frame,
          .film_instance = s->film_instance,
          .flash_variant = s->flash_variant,
          .flash_clock = s->flash_clock,
          .pattern = m && m->type == 8 ? dg_member_pattern(d, m) : 0u,
          .button_hilite = m && dg_button_kind(m) ? dg_button_hilite(d, m->id) : false,
          .film_sig = {film_sig[0], film_sig[1]},
          .bounds = {l, t, r, b},
          .dynamic = !is_static,
      };
      if (s->custom_quad)
        memcpy(item.quad, s->quad, sizeof(item.quad));
      (*out_items)[used++] = item;
    }
  }
  *out_count = used;
  return true;
}

static void damage_push_rect(wc_rect_t *rects, unsigned *count, wc_rect_t r) {
  if (damage_rect_empty(r))
    return;
  // Maintain a strictly pairwise-disjoint set of up to WC_DAMAGE_RECTS rects.
  for (;;) {
    bool merged = false;
    for (unsigned i = 0; i < *count; i++) {
      if (damage_rect_touches(rects[i], r)) {
        r = damage_rect_union(rects[i], r);
        rects[i] = rects[--(*count)];
        merged = true;
        break;
      }
    }
    if (!merged)
      break;
  }
  if (*count < WC_DAMAGE_RECTS) {
    rects[(*count)++] = r;
    return;
  }
  // Choose the pair (among existing rects + r) whose merge adds the least area.
  wc_rect_t all[WC_DAMAGE_RECTS + 1];
  for (unsigned i = 0; i < WC_DAMAGE_RECTS; i++)
    all[i] = rects[i];
  all[WC_DAMAGE_RECTS] = r;
  unsigned n = WC_DAMAGE_RECTS + 1;
  uint64_t best_waste = UINT64_MAX;
  unsigned best_a = 0, best_b = 1;
  for (unsigned i = 0; i < n; i++)
    for (unsigned j = i + 1; j < n; j++) {
      wc_rect_t u = damage_rect_union(all[i], all[j]);
      uint64_t waste =
          damage_rect_area(u) - damage_rect_area(all[i]) - damage_rect_area(all[j]);
      if (waste < best_waste) {
        best_waste = waste;
        best_a = i;
        best_b = j;
      }
    }
  wc_rect_t combined = damage_rect_union(all[best_a], all[best_b]);
  all[best_a] = combined;
  all[best_b] = all[--n];
  // Re-insert into a fresh disjoint list so merging cannot introduce overlaps.
  *count = 0;
  for (unsigned i = 0; i < n; i++)
    damage_push_rect(rects, count, all[i]);
}

// Compute disjoint damage rectangles between `prev` and `cur` using an
// order-preserving common subsequence match. Returns false if total damage
// area exceeds 75% of the stage (caller should do a full-stage redraw).
static bool damage_diff(const wc_t *c, const wc_scene_item_t *prev,
                        unsigned prev_count, const wc_scene_item_t *cur,
                        unsigned cur_count, wc_rect_t rects[WC_DAMAGE_RECTS],
                        unsigned *rect_count) {
  *rect_count = 0;
  unsigned q = 0;
  for (unsigned p = 0; p < prev_count; p++) {
    unsigned match = cur_count;
    if (!prev[p].dynamic) {
      for (unsigned j = q; j < cur_count; j++) {
        if (damage_item_equal(&prev[p], &cur[j])) {
          match = j;
          break;
        }
      }
    }
    if (match < cur_count) {
      for (unsigned j = q; j < match; j++)
        damage_push_rect(rects, rect_count, cur[j].bounds);
      q = match + 1;
    } else {
      damage_push_rect(rects, rect_count, prev[p].bounds);
    }
  }
  for (; q < cur_count; q++)
    damage_push_rect(rects, rect_count, cur[q].bounds);
  uint64_t area = 0;
  for (unsigned i = 0; i < *rect_count; i++)
    area += damage_rect_area(rects[i]);
  uint64_t stage = (uint64_t)c->width * c->height;
  return area * 4 <= stage * 3;
}
#endif
