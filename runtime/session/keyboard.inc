#include "session_input.h"
// Single-owner hosts reserve space before submitting a press/release pair.
EMSCRIPTEN_KEEPALIVE unsigned d64_key_capacity(void) {
  if (!dg_p_cap_keyboard(&director.profile))
    return 32;
  return booted && !values.failed && director.key_count <= 32
             ? 32 - director.key_count
             : 0;
}
// One character typed into a key field, pressed and released as the host's
// keyboard sends it; 8 deletes.
EMSCRIPTEN_KEEPALIVE void d64_type_key(unsigned character, int down) {
  if (dg_p_cap_keyboard(&director.profile) && booted && !values.failed &&
      character <= 255 && director.key_count < 32)
    dg_key(&director, dg_session_typed_key_code(character), character,
           down != 0);
}
// A key of the page's keyboard, as a desktop projector receives it: the
// Macintosh virtual key code and the character it types (dg_key).
EMSCRIPTEN_KEEPALIVE void d64_key(unsigned code, unsigned character, int down) {
  // The page may outrun the score (a held key repeats, typing is fast);
  // what the queue cannot take is dropped rather than failing the game.
  if (dg_p_cap_keyboard(&director.profile) && booted && !values.failed &&
      code < 128 && character <= 255 && director.key_count < 32)
    dg_key(&director, code, character, down != 0);
}
