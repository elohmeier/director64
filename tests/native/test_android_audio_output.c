// Failed AAudio setup must be a runtime failure rather than silent success.
#define _POSIX_C_SOURCE 200809L
#include "../../platforms/android/jni/mixer.c"
#include <assert.h>

static unsigned mode, closed, deleted;
static int perf_requested, sharing_requested;
static int32_t buffer_size_set;
static AAudioStreamBuilder builder;
static AAudioStream device;

int __android_log_print(int priority, const char *tag, const char *format, ...) {
  (void)priority; (void)tag; (void)format; return 0;
}
void sound_release(sound_t *sound) { (void)sound; }
int AAudio_createStreamBuilder(AAudioStreamBuilder **out) {
  *out = mode == 1 ? NULL : &builder;
  return mode == 1 ? -1 : AAUDIO_OK;
}
void AAudioStreamBuilder_setFormat(AAudioStreamBuilder *b, int f) { (void)b; (void)f; }
void AAudioStreamBuilder_setChannelCount(AAudioStreamBuilder *b, int n) { (void)b; (void)n; }
void AAudioStreamBuilder_setUsage(AAudioStreamBuilder *b, int u) { (void)b; (void)u; }
void AAudioStreamBuilder_setContentType(AAudioStreamBuilder *b, int t) { (void)b; (void)t; }
void AAudioStreamBuilder_setSharingMode(AAudioStreamBuilder *b, int m) { (void)b; sharing_requested = m; }
void AAudioStreamBuilder_setPerformanceMode(AAudioStreamBuilder *b, int m) { (void)b; perf_requested = m; }
void AAudioStreamBuilder_setDataCallback(AAudioStreamBuilder *b,
    aaudio_data_callback_result_t (*fn)(AAudioStream *, void *, void *, int32_t), void *ctx) {
  (void)b; (void)fn; (void)ctx;
}
void AAudioStreamBuilder_setErrorCallback(AAudioStreamBuilder *b,
    void (*fn)(AAudioStream *, void *, aaudio_result_t), void *ctx) {
  (void)b; (void)fn; (void)ctx;
}
int AAudioStreamBuilder_openStream(AAudioStreamBuilder *b, AAudioStream **out) {
  (void)b; *out = mode == 2 ? NULL : &device; return mode == 2 ? -2 : AAUDIO_OK;
}
int32_t AAudioStream_getSampleRate(AAudioStream *s) { (void)s; return mode == 3 ? 0 : 48000; }
int32_t AAudioStream_getPerformanceMode(AAudioStream *s) { (void)s; return perf_requested; }
int32_t AAudioStream_getFramesPerBurst(AAudioStream *s) { (void)s; return 192; }
int32_t AAudioStream_getBufferCapacityInFrames(AAudioStream *s) { (void)s; return 1920; }
int32_t AAudioStream_setBufferSizeInFrames(AAudioStream *s, int32_t n) { (void)s; buffer_size_set = n; return n; }
int32_t AAudioStream_getBufferSizeInFrames(AAudioStream *s) { (void)s; return buffer_size_set ? buffer_size_set : 384; }
int64_t AAudioStream_getFramesWritten(AAudioStream *s) { (void)s; return 0; }
int AAudioStream_getTimestamp(AAudioStream *s, clockid_t c, int64_t *f, int64_t *ns) {
  (void)s; (void)c; (void)f; (void)ns; return -1;
}
int AAudioStream_requestStart(AAudioStream *s) { (void)s; return mode == 4 ? -4 : AAUDIO_OK; }
int AAudioStream_close(AAudioStream *s) { assert(s == &device); closed++; return AAUDIO_OK; }
int AAudioStreamBuilder_delete(AAudioStreamBuilder *b) {
  assert(b == &builder); deleted++; return AAUDIO_OK;
}

int main(void) {
  const char *expected[] = {"", "create", "open", "sample rate", "start"};
  for (mode = 0; mode <= 4; mode++) {
    failure[0] = 0;
    stream = NULL;
    closed = deleted = 0;
    perf_requested = sharing_requested = 0;
    buffer_size_set = 0;
    open_output();
    char error[512];
    assert(audio_error(error, sizeof(error)) == (mode != 0));
    assert(strstr(error, expected[mode]));
    assert((stream != NULL) == (mode == 0));
    assert(deleted == (mode != 1));
    assert(closed == (mode == 3 || mode == 4));
    if (mode == 0) {
      assert(sharing_requested == AAUDIO_SHARING_MODE_SHARED);
      assert(perf_requested == AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
      assert(buffer_size_set == 384);
    }
  }
  puts("Android AAudio: create/open/rate/start failures and low-latency setup verified");
  return 0;
}
