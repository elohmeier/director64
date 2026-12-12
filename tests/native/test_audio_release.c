#include "../../platforms/android/jni/audio_position.h"
#include <assert.h>
#include <stdio.h>
int main(void) {
  audio_start_position_t p=audio_start_position(600,60,true,120,360,7.25,-1);
  assert(p.looping && p.position==195);
  p=audio_start_position(600,60,true,120,360,8.25,7.25);
  assert(!p.looping && p.position==255); // Decode completes one active second after release.
  p=audio_start_position(600,60,true,120,360,14,7.25);
  assert(!p.looping && p.position==600); // Pending release has already reached the tail end.
  p=audio_start_position(600,60,true,120,360,1.5,0.5);
  assert(!p.looping && p.position==90); // Release during the intro does not skip to the loop.
  p=audio_start_position(600,60,true,0,0,12,11);
  assert(!p.looping && p.position==120 && p.loop_start==0 && p.loop_end==600);
  p=audio_start_position(600,60,true,120,1000,10.5,-1);
  assert(p.looping && p.position==150 && p.loop_end==600);
  p=audio_start_position(600,60,false,120,360,8.25,7.25);
  assert(!p.looping && p.position==495); // Non-looping playback ignores release metadata.
  // Output pipeline latency from AAudio timestamps and buffer fallback.
  double lat=audio_output_latency_s(4800, 2400, 1000000000LL, 1.020, 48000, 384, true);
  assert(lat > 0.029 && lat < 0.031); // 50ms written ahead - 20ms elapsed = 30ms latency
  double fallback=audio_output_latency_s(0, 0, 0, 1.0, 48000, 960, false);
  assert(fallback > 0.019 && fallback < 0.021); // 960/48000 = 20ms buffer fallback
  assert(audio_output_latency_s(96000, 0, 0, 0.0, 48000, 384, true) == 0.5); // clamped
  // Presented playback position holds at 0 while decoding or inside initial pipeline delay.
  assert(audio_presented_ms(0, 0, 1.0, 0.0, 1.0, 0.030, false, true) == 0);
  assert(audio_presented_ms(0, 0, 1.0, 0.0, 1.0, 0.030, false, false) == -1);
  assert(audio_presented_ms(480, 48000, 1.0, 1.0, 1.0, 0.030, false, false) == 0);
  int32_t ms=audio_presented_ms(24000, 48000, 1.0, 1.0, 1.010, 0.030, false, false);
  assert(ms >= 479 && ms <= 481); // 500ms mixed + 10ms interp - 30ms latency = 480ms
  int32_t paused_ms=audio_presented_ms(24000, 48000, 1.0, 1.0, 1.050, 0.030, true, false);
  assert(paused_ms >= 469 && paused_ms <= 471); // paused does not interpolate forward
  puts("Android audio: pending decode release, latency and presented position contracts passed");
}
