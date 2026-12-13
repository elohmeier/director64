#define _POSIX_C_SOURCE 200809L
#include <assert.h>
#include <stdio.h>
#include <time.h>
static double stamp;
static int fake_clock(clockid_t id, struct timespec *out) {
  (void)id;
  out->tv_sec = (time_t)stamp;
  out->tv_nsec = (long)((stamp - out->tv_sec) * 1e9);
  return 0;
}
#define clock_gettime fake_clock
#include "../../platforms/android/jni/mixer.c"
#undef clock_gettime
static unsigned trial;
int __android_log_print(int p, const char *tag, const char *fmt, ...) {
  (void)p;
  (void)tag;
  (void)fmt;
  return 0;
}
int AAudioStream_getTimestamp(AAudioStream *s, clockid_t c, int64_t *f, int64_t *ns) {
  (void)s; (void)c; (void)f; (void)ns; return -1;
}
int64_t AAudioStream_getFramesWritten(AAudioStream *s) { (void)s; return 0; }
int32_t AAudioStream_getBufferSizeInFrames(AAudioStream *s) { (void)s; return 0; }
sound_t *sound_retain(sound_t *s) {
  if (s)
    atomic_fetch_add(&s->references, 1);
  return s;
}
void sound_release(sound_t *s) {
  if (s && atomic_fetch_sub(&s->references, 1) == 1) {
    free(s->pcm);
    free(s);
  }
}
size_t sound_bytes(const sound_t *s) { return s->frames * 2; }
sound_t *sound_source_bounds(sound_t *s, const uint8_t *d, size_t n) {
  (void)d; (void)n; return s;
}
bool is_wav(const uint8_t *d, size_t n) {
  (void)d;
  (void)n;
  return false;
}
sound_t *decode_wav(const uint8_t *d, size_t n) {
  (void)d;
  (void)n;
  return NULL;
}
sound_t *decode_media(int fd, uint64_t o, uint64_t n, char *error, size_t cap) {
  (void)fd;
  (void)o;
  (void)n;
  (void)error;
  (void)cap;
  if (trial == 0) {
    audio_suspend(true);
    stamp = 30;
  }
  if (trial == 1) {
    stamp = 1;
    audio_pause(0, true);
    audio_suspend(true);
    stamp = 31;
    audio_suspend(false);
    stamp = 33;
    audio_pause(0, false);
    stamp = 34;
  }
  if (trial == 2) {
    stamp = 2;
    video_sprite[0] = 19;
    audio_video_rate(19, 2.0, 1.0f);
    stamp = 3;
    audio_suspend(true);
    stamp = 33;
    audio_suspend(false);
    stamp = 34;
  }
  if (trial == 3) {
    stop_voice(0);
    stamp = 30;
  }
  if (trial == 4) stamp = 10;
  if (trial == 5) stamp = 0.6; // Speech stream decoded after 600 ms must still start at 0.
  if (trial == 6) stamp = 0.2; // Non-looping 10 s thunder SFX decoded in 200 ms starts at 0.
  stopping = true;
  sound_t *s = calloc(1, sizeof(*s));
  s->rate = 100;
  s->channels = 1;
  s->frames = trial == 4 ? 10 : trial == 6 ? 10 * 100 : (trial == 0 ? 5 : 60) * 100;
  s->pcm = calloc(s->frames, 2);
  for (unsigned i = 0; i < s->frames; i++)
    s->pcm[i] = 10000;
  atomic_init(&s->references, 1);
  return s;
}
int main(void) {
  pack_t pack = {.fd = 1};
  sound_pack = &pack;
  stream_pack = &pack;
  output_rate = 100;
  for (trial = 0; trial < 7; trial++) {
    stamp = 0;
    stopping = false;
    job_count = 1;
    suspended_total = suspended_at = 0;
    atomic_store(&suspended, false);
    unsigned v = trial == 2 ? CHANNELS : 0;
    voices[v] = (voice_t){.pending = 1, .rate = 1, .release_offset = -1};
    gains[v] = 1;
    jobs[0] = (job_t){.voice = v, .token = 1, .stream = trial == 5, .name = "pending.opus"};
    decoder(NULL);
    if (trial == 3)
      assert(!voices[v].sound);
    else {
      assert(voices[v].sound);
      assert(voices[v].position ==
             (trial == 0 || trial == 4 || trial == 5 || trial == 6 ? 0
              : trial == 1 ? 200
                           : 600));
      if (trial == 5) {
        // Streamed speech is cached under stream:<name> for instant replay.
        sound_t *hit = cached("stream:pending.opus");
        assert(hit != NULL);
        sound_release(hit);
      }
      if (trial == 0) {
        float out[20];
        render(NULL, NULL, out, 10);
        for (unsigned i = 0; i < 20; i++)
          assert(out[i] == 0);
        assert(voices[v].position == 0);
        audio_suspend(false);
        render(NULL, NULL, out, 10);
        assert(out[0] > 0.3f && voices[v].position == 10);
        // audio_position_ms reports live mixed position (10 frames @ 100 Hz = 100ms).
        assert(audio_position_ms(0) == 100);
      }
    }
    stop_voice(v);
    assert(audio_position_ms(0) == -1);
    for (unsigned i = 0; i < cache_count; i++) {
      sound_release(cache[i].sound);
      free(cache[i].name);
    }
    free(cache);
    cache = NULL;
    cache_count = cache_cap = 0;
    cache_bytes = 0;
  }
  // Priority scheduling: non-looping thunderstorm / speech runs ahead of a long
  // looping ambience track, and stale cancelled jobs are discarded immediately.
  voices[7] = (voice_t){.pending = 10, .rate = 1, .release_offset = -1};
  voices[1] = (voice_t){.pending = 11, .rate = 1, .release_offset = -1};
  voices[0] = (voice_t){.pending = 99, .rate = 1, .release_offset = -1}; // stale token 12
  jobs[0] = (job_t){.voice = 7, .token = 10, .length = 377393, .looping = true, .name = "atmo"};
  jobs[1] = (job_t){.voice = 0, .token = 12, .length = 1000, .looping = false, .name = "stale"};
  jobs[2] = (job_t){.voice = 1, .token = 11, .length = 110885, .looping = false, .name = "thunder"};
  job_count = 3;
  job_t picked;
  assert(take_job(&picked) && !strcmp(picked.name, "thunder"));
  assert(take_job(&picked) && !strcmp(picked.name, "atmo"));
  assert(!take_job(&picked));
  voices[7].pending = voices[1].pending = voices[0].pending = 0;
  // Soft-knee limiter prevents harsh hard clipping when loud voices sum > 1.0.
  sound_t *loud0 = calloc(1, sizeof(*loud0)), *loud1 = calloc(1, sizeof(*loud1));
  loud0->rate = loud1->rate = 100;
  loud0->channels = loud1->channels = 1;
  loud0->frames = loud1->frames = 10;
  loud0->pcm = calloc(10, 2);
  loud1->pcm = calloc(10, 2);
  for (unsigned i = 0; i < 10; i++) loud0->pcm[i] = loud1->pcm[i] = 32767;
  atomic_init(&loud0->references, 1);
  atomic_init(&loud1->references, 1);
  voices[0] = (voice_t){.sound = loud0, .rate = 1, .release_offset = -1};
  voices[1] = (voice_t){.sound = loud1, .rate = 1, .release_offset = -1};
  gains[0] = gains[1] = 1.0f;
  float mixed[20];
  render(NULL, NULL, mixed, 10);
  assert(mixed[0] > 0.9f && mixed[0] < 1.0f);
  stop_voice(0);
  stop_voice(1);
  puts("Android mixer: pending decode excludes global/channel holds, preserves "
       "rates and cancellation");
  return 0;
}
