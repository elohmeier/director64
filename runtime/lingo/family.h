#ifndef DIRECTOR64_FAMILY_H
#define DIRECTOR64_FAMILY_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
// Director runtime profiles: every version-dependent behavior is selected at
// run time from dg_profile_t (loaded from the game package header, or from
// dg_profile_default() for standalone tests). The compile-time macros below
// remain only as defaults while callers migrate to runtime profile selection.
#ifndef DIRECTOR64_DIRECTOR_VERSION
#define DIRECTOR64_DIRECTOR_VERSION 6
#endif
#ifndef DIRECTOR64_EXTENDED_D6
#define DIRECTOR64_EXTENDED_D6 0
#endif
#ifndef DIRECTOR64_FULL_ENGINE
#define DIRECTOR64_FULL_ENGINE 0
#endif
#ifndef DIRECTOR64_D85
#define DIRECTOR64_D85 0
#endif
#ifndef DIRECTOR64_NATIVE_STAGE
#define DIRECTOR64_NATIVE_STAGE 0
#endif
#ifndef DIRECTOR64_SOURCE_CURSOR_MASK
#define DIRECTOR64_SOURCE_CURSOR_MASK 0u
#endif
#ifndef DIRECTOR64_COLOR_DEPTH
#define DIRECTOR64_COLOR_DEPTH 0
#endif
#ifndef DIRECTOR64_SAVE_SLOT_BYTES
#define DIRECTOR64_SAVE_SLOT_BYTES 65536u
#endif
#define DG_STRINGIFY_1(x) #x
#define DG_STRINGIFY(x) DG_STRINGIFY_1(x)

typedef struct {
  uint16_t version; // 500, 600, 700, 800, 850, 1000
  bool extended_d6; // D6 with D7-era behaviors/text/film loops (also set for D7/D8.5/D10)
  bool full_engine; // D10 rich member tables on D6-D8 without changing language family
  bool d85;         // Director 8.5 media/ink/list semantics
  uint16_t stage_width, stage_height;
  uint32_t source_cursor_mask;
  uint8_t color_depth;
  bool stream_paths;
  uint32_t save_slot_bytes;
  const char *media_root;
} dg_profile_t;

static inline dg_profile_t dg_profile_make(uint16_t version, bool extended_d6, bool full_engine) {
  bool d85 = version == 850;
  return (dg_profile_t){
      .version = version,
      .extended_d6 = extended_d6,
      .full_engine = full_engine,
      .d85 = d85,
      .stage_width = version >= 850 ? 800u : 640u,
      .stage_height = version >= 850 ? 600u : 480u,
      .save_slot_bytes = 65536u,
  };
}

static inline dg_profile_t dg_profile_default(void) {
  uint16_t version = DIRECTOR64_D85 ? 850u : (uint16_t)(DIRECTOR64_DIRECTOR_VERSION * 100u);
  return (dg_profile_t){
      .version = version,
      .extended_d6 = DIRECTOR64_EXTENDED_D6 != 0,
      .full_engine = DIRECTOR64_FULL_ENGINE != 0,
      .d85 = DIRECTOR64_D85 != 0 || version == 850u,
      .stage_width = DIRECTOR64_NATIVE_STAGE ? 800u : 640u,
      .stage_height = DIRECTOR64_NATIVE_STAGE ? 600u : 480u,
      .source_cursor_mask = (uint32_t)DIRECTOR64_SOURCE_CURSOR_MASK,
      .color_depth = (uint8_t)DIRECTOR64_COLOR_DEPTH,
#ifdef DIRECTOR64_STREAM_PATHS
      .stream_paths = (DIRECTOR64_STREAM_PATHS + 0) != 0,
#else
      .stream_paths = false,
#endif
      .save_slot_bytes = (uint32_t)DIRECTOR64_SAVE_SLOT_BYTES,
#ifdef DIRECTOR64_MEDIA_ROOT
      .media_root = DG_STRINGIFY(DIRECTOR64_MEDIA_ROOT),
#else
      .media_root = NULL,
#endif
  };
}

// Runtime capability and family predicates (exact equivalents of the legacy macros).
static inline bool dg_p_d5(const dg_profile_t *p) { return p->version == 500; }
static inline bool dg_p_d6_plain(const dg_profile_t *p) { return p->version == 600 && !p->extended_d6; }
static inline bool dg_p_d6x(const dg_profile_t *p) { return p->version == 600 && p->extended_d6; }
static inline bool dg_p_d7(const dg_profile_t *p) { return p->version == 700; }
static inline bool dg_p_d8(const dg_profile_t *p) { return p->version == 800; }
static inline bool dg_p_d85(const dg_profile_t *p) { return p->d85 || p->version == 850; }
static inline bool dg_p_d10_family(const dg_profile_t *p) { return p->version >= 850; }
static inline bool dg_p_d10(const dg_profile_t *p) { return p->version >= 850 || p->full_engine; }
static inline bool dg_p_extended(const dg_profile_t *p) { return p->extended_d6; }
static inline bool dg_p_d7_up(const dg_profile_t *p) { return p->version >= 700; }
static inline bool dg_p_modern(const dg_profile_t *p) { return !dg_p_d6_plain(p); }
static inline bool dg_p_cap_text_box(const dg_profile_t *p) { return p->extended_d6 || p->version >= 700; }
static inline bool dg_p_d7_or_d10(const dg_profile_t *p) { return p->version == 700 || p->version >= 850; }
static inline bool dg_p_cap_keyboard(const dg_profile_t *p) { return p->version >= 700 || p->full_engine; }
static inline bool dg_p_cap_constraints(const dg_profile_t *p) { return p->extended_d6 || p->version >= 700; }
static inline bool dg_p_cap_wide(const dg_profile_t *p) { return p->version >= 700 || p->full_engine; }
static inline bool dg_p_cap_random16(const dg_profile_t *p) { return p->version >= 700; }
static inline unsigned dg_p_max_tempo(const dg_profile_t *p) {
  return (dg_p_d5(p) || dg_p_d6_plain(p)) ? 120u : 999u;
}
static inline unsigned dg_p_sprite_limit(const dg_profile_t *p) {
  if (dg_p_d5(p)) return 49u;
  if (dg_p_d10(p)) return 1001u;
  if (dg_p_cap_wide(p)) return 801u;
  return 121u;
}
static inline unsigned dg_p_sound_channels(const dg_profile_t *p) {
  if (dg_p_d10(p) || dg_p_cap_wide(p)) return 8u;
  if (dg_p_d5(p) || dg_p_extended(p)) return 4u;
  return 2u;
}

// Legacy compile-time guards (retained during incremental migration).
#define DG_FAMILY_D5 (DIRECTOR64_DIRECTOR_VERSION == 5)
#define DG_FAMILY_D6 (DIRECTOR64_DIRECTOR_VERSION == 6 && !DIRECTOR64_EXTENDED_D6)
#define DG_FAMILY_D6X (DIRECTOR64_DIRECTOR_VERSION == 6 && DIRECTOR64_EXTENDED_D6)
#define DG_FAMILY_D7 (DIRECTOR64_DIRECTOR_VERSION == 7)
#define DG_FAMILY_D8 (DIRECTOR64_DIRECTOR_VERSION == 8)
#define DG_FAMILY_D10 (DIRECTOR64_DIRECTOR_VERSION >= 10)
#define DG_D5 DG_FAMILY_D5
#define DG_D8 DG_FAMILY_D8
#define DG_D10 (DG_FAMILY_D10 || DIRECTOR64_FULL_ENGINE)
#define DG_EXTENDED DIRECTOR64_EXTENDED_D6
#define DG_D7_UP (DIRECTOR64_DIRECTOR_VERSION >= 7)
#define DG_MODERN (!DG_FAMILY_D6)
#define DG_CAP_TEXT_BOX (DG_EXTENDED || DG_D7_UP)
#define DG_D7_OR_D10 (DG_FAMILY_D7 || DG_FAMILY_D10)
#define DG_CAP_KEYBOARD (DG_D7_UP || DIRECTOR64_FULL_ENGINE)
#define DG_CAP_CONSTRAINTS DG_D7_UP
#define DG_CAP_WIDE (DG_D7_UP || DIRECTOR64_FULL_ENGINE)
#define DG_CAP_ALLOCATION_CHAIN 1
#define DG_CAP_EMERGENCY_COLLECT 1
#define DG_CAP_RANDOM16 DG_D7_UP
#endif
