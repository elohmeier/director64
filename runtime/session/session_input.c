#include "session_input.h"
#include <ctype.h>
#include <string.h>

static bool eq_ascii_ci(const char *a, const char *b) {
  while (*a && *b && tolower((unsigned char)*a) == tolower((unsigned char)*b)) {
    a++;
    b++;
  }
  return *a == *b;
}

bool dg_session_input(dg_runtime_t *d, const input_sample_t *sample,
                      const char *right_mouse_movie) {
  unsigned buttons = sample->connected ? sample->buttons : 0;
  d->right_mouse_down = false;
  if (*d->notice) {
    unsigned dismiss = buttons & (INPUT_A | INPUT_B | INPUT_START);
    if (!dismiss)
      d->notice_armed = true;
    if (dismiss && d->notice_armed) {
      d->notice[0] = 0;
      d->notice_armed = false;
      d->await_release = true;
    }
    return false;
  }
  if (right_mouse_movie && !d->await_release && d->movie &&
      !strcmp(d->movie->code->name, right_mouse_movie))
    d->right_mouse_down = (buttons & INPUT_B) != 0;
  return true;
}

void dg_session_pad_arrows(dg_runtime_t *d, const input_sample_t *sample,
                           const char *movie, uint32_t owned[4]) {
  uint32_t wanted[4] = {0};
  uint8_t chars[128] = {0};
  if (movie && d->movie && !strcmp(d->movie->code->name, movie)) {
    static const unsigned primary[] = {INPUT_C_UP, INPUT_C_RIGHT, INPUT_C_DOWN,
                                       INPUT_C_LEFT};
    static const unsigned arrows[] = {126, 124, 125, 123};
    static const uint8_t arrow_chars[] = {30, 29, 31, 28};
    for (unsigned i = 0; i < 4; i++) {
      unsigned code = arrows[i];
      if (sample->connected && (sample->buttons & primary[i])) {
        wanted[code >> 5] |= UINT32_C(1) << (code & 31);
        chars[code] = arrow_chars[i];
      }
    }
  }
  for (unsigned code = 0; code < 128; code++) {
    uint32_t bit = UINT32_C(1) << (code & 31);
    if ((owned[code >> 5] | wanted[code >> 5]) & bit)
      dg_key(d, code, chars[code], !!(wanted[code >> 5] & bit));
  }
  memcpy(owned, wanted, 4 * sizeof(uint32_t));
}

bool dg_session_key_field_global(dg_runtime_t *d, unsigned sprite,
                                 const char *movie, unsigned target_sprite,
                                 const char *global_name,
                                 const char *expected_value) {
  if (sprite != target_sprite || !d->movie ||
      strcmp(d->movie->code->name, movie))
    return false;
  int id = lv_global_id(d->values, global_name);
  return id >= 0 &&
         eq_ascii_ci(lv_cstr(d->values, d->values->globals[id]),
                     expected_value);
}

unsigned dg_session_typed_key_code(unsigned c) {
  static const uint8_t letters[] = {0,  11, 8,  2,  14, 3,  5,  4,  34,
                                    38, 40, 37, 46, 45, 31, 35, 12, 15,
                                    1,  17, 32, 9,  13, 7,  16, 6};
  if (c >= 'a' && c <= 'z')
    c -= 'a' - 'A';
  if (c >= 'A' && c <= 'Z')
    return letters[c - 'A'];
  return c == 8 ? 51 : c == 13 ? 36 : c == ' ' ? 49 : c == '-' ? 27 : 18;
}
