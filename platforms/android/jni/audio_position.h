#ifndef DIRECTOR64_ANDROID_AUDIO_POSITION_H
#define DIRECTOR64_ANDROID_AUDIO_POSITION_H
#include <stdbool.h>
#include <stdint.h>
#include <math.h>

typedef struct {
  double position, loop_start, loop_end;
  bool looping;
} audio_start_position_t;

// Resolve an asynchronously decoded sound at its current active playback
// time. A release while decoding first wraps at the release instant, then
// advances through the remaining tail without wrapping again.
static inline audio_start_position_t audio_start_position(
    uint32_t frames, uint32_t rate, bool looping, uint32_t start, uint32_t end,
    double offset, double release_offset) {
  audio_start_position_t out = {.position=offset * rate, .loop_end=frames, .looping=looping};
  if (!looping) return out;
  if (end > frames) end = frames;
  if (start < end) { out.loop_start=start; out.loop_end=end; }
  if (release_offset >= 0) out.position=release_offset * rate;
  if (out.position >= out.loop_end && out.loop_end > out.loop_start)
    out.position=out.loop_start + fmod(out.position - out.loop_start, out.loop_end - out.loop_start);
  if (release_offset >= 0) {
    out.position += fmax(0, offset - release_offset) * rate;
    out.looping=false;
  }
  return out;
}

// Output pipeline latency in seconds from AAudio's presentation timestamp,
// falling back to the active buffer size when timestamps have not settled yet.
static inline double audio_output_latency_s(
    int64_t frames_written, int64_t timestamp_frame, int64_t timestamp_ns,
    double now_s, int32_t output_rate, int32_t buffer_frames,
    bool have_timestamp) {
  if (output_rate <= 0) return 0.0;
  double latency = 0.0;
  if (have_timestamp && frames_written >= timestamp_frame) {
    double written_at = (double)timestamp_ns / 1e9 +
                        (double)(frames_written - timestamp_frame) / (double)output_rate;
    latency = written_at - now_s;
  } else if (buffer_frames > 0) {
    latency = (double)buffer_frames / (double)output_rate;
  }
  if (latency < 0.0) return 0.0;
  if (latency > 0.5) return 0.5;
  return latency;
}

// Presented playback position in milliseconds for lip-sync / cue points.
// Holds at 0 while async decode is pending or the initial burst is still in
// the output pipeline; returns -1 when no sound is active.
static inline int32_t audio_presented_ms(
    double mixed_frames, uint32_t sound_rate, double play_rate,
    double rendered_at, double active_now_s, double output_latency_s,
    bool paused, bool pending) {
  if (pending) return 0;
  if (!sound_rate) return -1;
  double mixed_s = mixed_frames / (double)sound_rate;
  double interp_s = 0.0;
  if (!paused && rendered_at > 0.0) {
    interp_s = (active_now_s - rendered_at) * (play_rate > 0.0 ? play_rate : 1.0);
    if (interp_s < 0.0) interp_s = 0.0;
    if (interp_s > 0.1) interp_s = 0.1;
  }
  double presented_s = mixed_s + interp_s - output_latency_s;
  if (presented_s < 0.0) presented_s = 0.0;
  return (int32_t)(presented_s * 1000.0);
}
#endif
