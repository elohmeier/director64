#ifndef DIRECTOR64_SESSION_INPUT_H
#define DIRECTOR64_SESSION_INPUT_H
#include "director.h"
#include "input.h"
#include <stdbool.h>
#include <stdint.h>

// Handle platform notice dismissal and optional per-movie right-mouse button
// mapping. Returns false when a platform notice consumed this sample.
bool dg_session_input(dg_runtime_t *d, const input_sample_t *sample,
                      const char *right_mouse_movie);

// Translate controller C-buttons into Macintosh arrow keys while the given
// movie is active, releasing previously held keys on disconnect or movie exit.
void dg_session_pad_arrows(dg_runtime_t *d, const input_sample_t *sample,
                           const char *movie, uint32_t owned[4]);

// True when `sprite` is `target_sprite` in `movie` and global `global_name`
// matches `expected_value` case-insensitively.
bool dg_session_key_field_global(dg_runtime_t *d, unsigned sprite,
                                 const char *movie, unsigned target_sprite,
                                 const char *global_name,
                                 const char *expected_value);

// Macintosh virtual key code for a typed character (8=Backspace, 13=Return).
unsigned dg_session_typed_key_code(unsigned character);
#endif
