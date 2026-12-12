// OpenGL ES 3.0 Android renderer lifecycle, VRAM cache, dirty-rect upload,
// error fallback, and compositor hybrid GPU/CPU equivalence contracts.
#include "../../platforms/android/jni/gl_renderer.c"
#include "ink.h"
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ---- Stateful mock EGL + GLES 3.0 ----

struct ANativeWindow {
  unsigned refs;
};

static struct {
  int init_fail;
  int swap_fail_err;
  int max_tex_size;
  int surf_w, surf_h;
  EGLContext current_ctx;
  EGLSurface current_surf;
  unsigned ctx_creates, ctx_destroys;
  unsigned win_surf_creates, win_surf_destroys;
  unsigned pbuf_creates, pbuf_destroys;
  unsigned swaps, draw_calls, clear_calls;
  unsigned tex_creates, tex_deletes;
  unsigned tex_image_uploads, tex_sub_uploads;
  int last_sub_x, last_sub_y, last_sub_w, last_sub_h;
  int unpack_row_length, pack_row_length;
  GLuint next_id;
  EGLint last_err;
} mock;

static void mock_reset(void) {
  memset(&mock, 0, sizeof(mock));
  mock.max_tex_size = 2048;
  mock.surf_w = 1920;
  mock.surf_h = 1080;
  mock.next_id = 1;
  mock.last_err = EGL_SUCCESS;
}

int __android_log_print(int prio, const char *tag, const char *fmt, ...) {
  (void)prio; (void)tag; (void)fmt;
  return 0;
}
void ANativeWindow_acquire(ANativeWindow *w) { w->refs++; }
void ANativeWindow_release(ANativeWindow *w) { assert(w->refs > 0); w->refs--; }

EGLDisplay eglGetDisplay(EGLNativeDisplayType d) {
  (void)d;
  return mock.init_fail ? EGL_NO_DISPLAY : (EGLDisplay)(uintptr_t)0x10;
}
EGLBoolean eglInitialize(EGLDisplay d, EGLint *maj, EGLint *min) {
  (void)d;
  if (mock.init_fail) return EGL_FALSE;
  if (maj) *maj = 1;
  if (min) *min = 5;
  return EGL_TRUE;
}
EGLBoolean eglTerminate(EGLDisplay d) { (void)d; return EGL_TRUE; }
EGLint eglGetError(void) { return mock.last_err; }
EGLBoolean eglChooseConfig(EGLDisplay d, const EGLint *a, EGLConfig *c, EGLint n, EGLint *out) {
  (void)d; (void)a;
  if (n < 1) return EGL_FALSE;
  c[0] = (EGLConfig)(uintptr_t)0x20;
  *out = 1;
  return EGL_TRUE;
}
EGLContext eglCreateContext(EGLDisplay d, EGLConfig c, EGLContext s, const EGLint *a) {
  (void)d; (void)c; (void)s; (void)a;
  mock.ctx_creates++;
  return (EGLContext)(uintptr_t)(0x100 + mock.ctx_creates);
}
EGLBoolean eglDestroyContext(EGLDisplay d, EGLContext c) {
  (void)d; (void)c;
  mock.ctx_destroys++;
  return EGL_TRUE;
}
EGLSurface eglCreateWindowSurface(EGLDisplay d, EGLConfig c, EGLNativeWindowType w, const EGLint *a) {
  (void)d; (void)c; (void)w; (void)a;
  mock.win_surf_creates++;
  return (EGLSurface)(uintptr_t)(0x200 + mock.win_surf_creates);
}
EGLSurface eglCreatePbufferSurface(EGLDisplay d, EGLConfig c, const EGLint *a) {
  (void)d; (void)c; (void)a;
  mock.pbuf_creates++;
  return (EGLSurface)(uintptr_t)(0x300 + mock.pbuf_creates);
}
EGLBoolean eglDestroySurface(EGLDisplay d, EGLSurface s) {
  (void)d;
  uintptr_t v = (uintptr_t)s;
  if (v >= 0x300) mock.pbuf_destroys++;
  else mock.win_surf_destroys++;
  if (mock.current_surf == s) mock.current_surf = EGL_NO_SURFACE;
  return EGL_TRUE;
}
EGLBoolean eglMakeCurrent(EGLDisplay d, EGLSurface draw, EGLSurface read, EGLContext ctx) {
  (void)d; (void)read;
  mock.current_surf = draw;
  mock.current_ctx = ctx;
  return EGL_TRUE;
}
EGLContext eglGetCurrentContext(void) { return mock.current_ctx; }
EGLBoolean eglQuerySurface(EGLDisplay d, EGLSurface s, EGLint attr, EGLint *val) {
  (void)d; (void)s;
  if (attr == EGL_WIDTH) *val = mock.surf_w;
  else if (attr == EGL_HEIGHT) *val = mock.surf_h;
  else *val = 0;
  return EGL_TRUE;
}
EGLBoolean eglSwapInterval(EGLDisplay d, EGLint i) { (void)d; (void)i; return EGL_TRUE; }
EGLBoolean eglSwapBuffers(EGLDisplay d, EGLSurface s) {
  (void)d; (void)s;
  mock.swaps++;
  if (mock.swap_fail_err) {
    mock.last_err = mock.swap_fail_err;
    mock.swap_fail_err = 0;
    return EGL_FALSE;
  }
  mock.last_err = EGL_SUCCESS;
  return EGL_TRUE;
}

void glActiveTexture(GLenum t) { (void)t; }
void glAttachShader(GLuint p, GLuint s) { (void)p; (void)s; }
void glBindBuffer(GLenum t, GLuint b) { (void)t; (void)b; }
void glBindFramebuffer(GLenum t, GLuint f) { (void)t; (void)f; }
void glBindTexture(GLenum t, GLuint tx) { (void)t; (void)tx; }
void glBindVertexArray(GLuint a) { (void)a; }
void glBlendEquation(GLenum m) { (void)m; }
void glBlendFuncSeparate(GLenum a, GLenum b, GLenum c, GLenum d) {
  (void)a; (void)b; (void)c; (void)d;
}
void glBufferData(GLenum t, GLsizeiptr n, const void *d, GLenum u) {
  (void)t; (void)n; (void)d; (void)u;
}
void glBufferSubData(GLenum t, GLintptr o, GLsizeiptr n, const void *d) {
  (void)t; (void)o; (void)n; (void)d;
}
GLenum glCheckFramebufferStatus(GLenum t) { (void)t; return GL_FRAMEBUFFER_COMPLETE; }
void glClear(GLbitfield m) { (void)m; mock.clear_calls++; }
void glClearColor(GLfloat r, GLfloat g, GLfloat b, GLfloat a) {
  (void)r; (void)g; (void)b; (void)a;
}
void glCompileShader(GLuint s) { (void)s; }
GLuint glCreateProgram(void) { return mock.next_id++; }
GLuint glCreateShader(GLenum t) { (void)t; return mock.next_id++; }
void glDeleteBuffers(GLsizei n, const GLuint *b) { (void)n; (void)b; }
void glDeleteFramebuffers(GLsizei n, const GLuint *f) { (void)n; (void)f; }
void glDeleteProgram(GLuint p) { (void)p; }
void glDeleteShader(GLuint s) { (void)s; }
void glDeleteTextures(GLsizei n, const GLuint *t) { (void)t; mock.tex_deletes += (unsigned)n; }
void glDeleteVertexArrays(GLsizei n, const GLuint *a) { (void)n; (void)a; }
void glDisable(GLenum c) { (void)c; }
void glDrawArrays(GLenum m, GLint f, GLsizei c) { (void)m; (void)f; (void)c; mock.draw_calls++; }
void glEnable(GLenum c) { (void)c; }
void glEnableVertexAttribArray(GLuint i) { (void)i; }
void glFramebufferTexture2D(GLenum a, GLenum b, GLenum c, GLuint d, GLint e) {
  (void)a; (void)b; (void)c; (void)d; (void)e;
}
void glGenBuffers(GLsizei n, GLuint *b) {
  for (GLsizei i = 0; i < n; i++) b[i] = mock.next_id++;
}
void glGenFramebuffers(GLsizei n, GLuint *f) {
  for (GLsizei i = 0; i < n; i++) f[i] = mock.next_id++;
}
void glGenTextures(GLsizei n, GLuint *t) {
  for (GLsizei i = 0; i < n; i++) { t[i] = mock.next_id++; mock.tex_creates++; }
}
void glGenVertexArrays(GLsizei n, GLuint *a) {
  for (GLsizei i = 0; i < n; i++) a[i] = mock.next_id++;
}
void glGetIntegerv(GLenum p, GLint *v) {
  if (p == GL_MAX_TEXTURE_SIZE) *v = mock.max_tex_size;
  else *v = 0;
}
void glGetProgramInfoLog(GLuint p, GLsizei m, GLsizei *l, GLchar *b) {
  (void)p; (void)m; if (l) *l = 0; if (b && m > 0) b[0] = 0;
}
void glGetProgramiv(GLuint p, GLenum n, GLint *v) { (void)p; (void)n; *v = GL_TRUE; }
void glGetShaderInfoLog(GLuint s, GLsizei m, GLsizei *l, GLchar *b) {
  (void)s; (void)m; if (l) *l = 0; if (b && m > 0) b[0] = 0;
}
void glGetShaderiv(GLuint s, GLenum n, GLint *v) { (void)s; (void)n; *v = GL_TRUE; }
GLint glGetUniformLocation(GLuint p, const GLchar *n) { (void)p; (void)n; return 1; }
void glLinkProgram(GLuint p) { (void)p; }
void glPixelStorei(GLenum p, GLint v) {
  if (p == GL_UNPACK_ROW_LENGTH) mock.unpack_row_length = v;
  else if (p == GL_PACK_ROW_LENGTH) mock.pack_row_length = v;
}
void glReadPixels(GLint x, GLint y, GLsizei w, GLsizei h, GLenum f, GLenum t, void *p) {
  (void)x; (void)y; (void)w; (void)h; (void)f; (void)t; (void)p;
}
void glScissor(GLint x, GLint y, GLsizei w, GLsizei h) {
  (void)x; (void)y; (void)w; (void)h;
}
void glShaderSource(GLuint s, GLsizei c, const GLchar *const *src, const GLint *l) {
  (void)s; (void)c; (void)src; (void)l;
}
void glTexImage2D(GLenum t, GLint lv, GLint inf, GLsizei w, GLsizei h, GLint b,
                  GLenum f, GLenum ty, const void *p) {
  (void)t; (void)lv; (void)inf; (void)w; (void)h; (void)b; (void)f; (void)ty; (void)p;
  mock.tex_image_uploads++;
}
void glTexParameteri(GLenum t, GLenum p, GLint v) { (void)t; (void)p; (void)v; }
void glTexSubImage2D(GLenum t, GLint lv, GLint x, GLint y, GLsizei w, GLsizei h,
                     GLenum f, GLenum ty, const void *p) {
  (void)t; (void)lv; (void)f; (void)ty; (void)p;
  mock.tex_sub_uploads++;
  mock.last_sub_x = x; mock.last_sub_y = y; mock.last_sub_w = w; mock.last_sub_h = h;
}
void glUniform1i(GLint l, GLint v) { (void)l; (void)v; }
void glUniform1ui(GLint l, GLuint v) { (void)l; (void)v; }
void glUniform2f(GLint l, GLfloat x, GLfloat y) { (void)l; (void)x; (void)y; }
void glUniform2fv(GLint l, GLsizei c, const GLfloat *v) { (void)l; (void)c; (void)v; }
void glUniform2i(GLint l, GLint x, GLint y) { (void)l; (void)x; (void)y; }
void glUniform4i(GLint l, GLint x, GLint y, GLint z, GLint w) { (void)l; (void)x; (void)y; (void)z; (void)w; }
void glUniform3ui(GLint l, GLuint a, GLuint b, GLuint c) { (void)l; (void)a; (void)b; (void)c; }
void glUseProgram(GLuint p) { (void)p; }
void glVertexAttribPointer(GLuint i, GLint s, GLenum t, GLboolean n, GLsizei st, const void *p) {
  (void)i; (void)s; (void)t; (void)n; (void)st; (void)p;
}
void glViewport(GLint x, GLint y, GLsizei w, GLsizei h) {
  (void)x; (void)y; (void)w; (void)h;
}

// ---- GL renderer lifecycle & VRAM cache tests ----

static void test_gl_lifecycle_and_cache(void) {
  mock_reset();
  struct ANativeWindow win1 = {.refs = 1}, win2 = {.refs = 1};
  // Budget for 4 16x16 RGBA textures (4 * 1024 = 4096 bytes).
  d64_gl_t *gl = d64_gl_create(4096);
  assert(gl);
  wc_gpu_t gpu = d64_gl_gpu(gl);

  // Attach first surface.
  assert(d64_gl_prepare(gl, &win1, 1, 800, 600));
  assert(d64_gl_ready(gl));
  assert(win1.refs == 2);
  assert(mock.ctx_creates == 1 && mock.win_surf_creates == 1);

  // Draw cached bitmap twice: second draw must reuse VRAM texture (0 new uploads).
  uint32_t tex_pixels[16 * 16];
  memset(tex_pixels, 0xff, sizeof(tex_pixels));
  assert(gpu.begin_scene(gpu.ctx, 800, 600));
  gpu.clear_rect(gpu.ctx, 0, 0, 800, 600, 0xff102030u);
  wc_gpu_bitmap_t cmd = {
      .tex_id = 10, .pixels = tex_pixels, .width = 16, .height = 16, .stride = 16,
      .source_width = 16, .source_height = 16, .dst_r = 16, .dst_b = 16,
      .clip_r = 800, .clip_b = 600, .opacity = 100, .back_rgb = 0xffffffu,
  };
  unsigned uploads_before = mock.tex_image_uploads;
  assert(gpu.draw_bitmap(gpu.ctx, &cmd));
  assert(mock.tex_image_uploads == uploads_before + 1);
  assert(gpu.draw_bitmap(gpu.ctx, &cmd));
  assert(mock.tex_image_uploads == uploads_before + 1);

  // Oversized texture exceeding GL_MAX_TEXTURE_SIZE must reject cleanly for CPU fallback.
  wc_gpu_bitmap_t huge = cmd;
  huge.width = 4096;
  assert(!gpu.draw_bitmap(gpu.ctx, &huge));

  // Transient texture (tex_id == 0) reuses single GL texture via sub-image on same size.
  wc_gpu_bitmap_t video = cmd;
  video.tex_id = 0;
  unsigned creates_before = mock.tex_creates;
  unsigned subs_before = mock.tex_sub_uploads;
  assert(gpu.draw_bitmap(gpu.ctx, &video));
  assert(mock.tex_creates == creates_before + 1);
  assert(gpu.draw_bitmap(gpu.ctx, &video));
  assert(mock.tex_creates == creates_before + 1);
  assert(mock.tex_sub_uploads == subs_before + 1);

  // Push 8 cached textures through a 4-texture budget: LRU eviction keeps tex_bytes <= budget.
  for (uint32_t id = 1; id <= 8; id++) {
    cmd.tex_id = id;
    assert(gpu.draw_bitmap(gpu.ctx, &cmd));
  }
  assert(gl->tex_bytes <= 4096);

  // GPU YUV420 video upload: uploads 3 R8 planes once per revision, skips upload on same revision!
  uint8_t y_plane[16 * 16], u_plane[8 * 8], v_plane[8 * 8];
  memset(y_plane, 128, sizeof(y_plane));
  memset(u_plane, 128, sizeof(u_plane));
  memset(v_plane, 128, sizeof(v_plane));
  wc_gpu_video_yuv_t yuv = {
      .y = y_plane, .u = u_plane, .v = v_plane,
      .width = 16, .height = 16, .y_stride = 16, .u_stride = 8, .v_stride = 8,
      .revision = 1, .dst_r = 32, .dst_b = 32, .clip_r = 800, .clip_b = 600,
      .opacity = 100,
  };
  unsigned img_up = mock.tex_image_uploads, sub_up = mock.tex_sub_uploads;
  assert(gpu.draw_video_yuv(gpu.ctx, &yuv));
  assert(mock.tex_image_uploads == img_up + 3);
  assert(gpu.draw_video_yuv(gpu.ctx, &yuv));
  assert(mock.tex_image_uploads == img_up + 3 && mock.tex_sub_uploads == sub_up);
  yuv.revision = 2;
  assert(gpu.draw_video_yuv(gpu.ctx, &yuv));
  assert(mock.tex_sub_uploads == sub_up + 3);
  gpu.end_scene(gpu.ctx);

  // Present GPU scene with cursor overlay; second frame with same cursor key skips re-upload.
  wc_gpu_cursor_t cur = {.active = true, .x = 100, .y = 100, .width = 16, .height = 16, .key = 77};
  unsigned cur_uploads = mock.tex_image_uploads + mock.tex_sub_uploads;
  assert(d64_gl_present(gl, true, NULL, NULL, &cur));
  assert(mock.tex_image_uploads + mock.tex_sub_uploads == cur_uploads + 1);
  cur.x = 120;
  assert(d64_gl_present(gl, true, NULL, NULL, &cur));
  assert(mock.tex_image_uploads + mock.tex_sub_uploads == cur_uploads + 1);

  // CPU-mode present: first frame uploads full stage, second frame uploads only dirty_rect.
  static uint32_t cpu_stage[800 * 600];
  int dirty[4] = {40, 50, 90, 110};
  assert(d64_gl_present(gl, false, cpu_stage, dirty, NULL));
  assert(mock.last_sub_x == 0 && mock.last_sub_y == 0 &&
         mock.last_sub_w == 800 && mock.last_sub_h == 600);
  assert(d64_gl_present(gl, false, cpu_stage, dirty, NULL));
  assert(mock.last_sub_x == 40 && mock.last_sub_y == 50 &&
         mock.last_sub_w == 50 && mock.last_sub_h == 60);
  assert(mock.unpack_row_length == 0);

  // Replace surface: must release win1 ref, acquire win2 ref, and keep EGLContext alive!
  assert(d64_gl_prepare(gl, &win2, 2, 800, 600));
  assert(win1.refs == 1 && win2.refs == 2);
  assert(mock.ctx_creates == 1 && mock.win_surf_creates == 2 && mock.win_surf_destroys == 1);

  // Evicting while detached queues pending_deletes and flushes on next begin_scene.
  d64_gl_detach(gl);
  assert(win2.refs == 1 && !d64_gl_ready(gl));
  mock.current_ctx = EGL_NO_CONTEXT;
  unsigned del_before = mock.tex_deletes;
  gpu.evict_texture(gpu.ctx, 8);
  assert(mock.tex_deletes == del_before && gl->pending_delete_count == 1);
  assert(d64_gl_prepare(gl, &win2, 3, 800, 600));
  assert(gpu.begin_scene(gpu.ctx, 800, 600));
  assert(mock.tex_deletes == del_before + 1 && gl->pending_delete_count == 0);
  gpu.end_scene(gpu.ctx);

  // EGL_BAD_SURFACE detaches surface without destroying EGLContext.
  mock.swap_fail_err = EGL_BAD_SURFACE;
  assert(!d64_gl_present(gl, true, NULL, NULL, NULL));
  assert(!d64_gl_ready(gl) && win2.refs == 1 && mock.ctx_destroys == 0);

  // EGL_CONTEXT_LOST tears down EGL cleanly so caller can recover or fall back.
  assert(d64_gl_prepare(gl, &win2, 4, 800, 600));
  mock.swap_fail_err = EGL_CONTEXT_LOST;
  assert(!d64_gl_present(gl, true, NULL, NULL, NULL));
  assert(!d64_gl_ready(gl) && win2.refs == 1 && mock.ctx_destroys == 1);

  d64_gl_destroy(gl);
  assert(win1.refs == 1 && win2.refs == 1);
}

static void test_gl_init_failure_fallback(void) {
  mock_reset();
  mock.init_fail = 1;
  struct ANativeWindow win = {.refs = 1};
  d64_gl_t *gl = d64_gl_create(4096);
  assert(gl);
  assert(!d64_gl_prepare(gl, &win, 1, 640, 480));
  assert(!d64_gl_ready(gl));
  assert(win.refs == 1);
  assert(!d64_gl_present(gl, false, NULL, NULL, NULL));
  d64_gl_destroy(gl);
  assert(win.refs == 1);
}

// ---- Compositor hybrid GPU/CPU equivalence test ----

typedef struct {
  uint32_t fbo[WC_MAX_WIDTH * WC_MAX_HEIGHT];
  unsigned w, h;
  unsigned begin_calls, clear_calls, bitmap_calls, upload_calls, readback_calls, evict_calls;
} sw_gpu_t;

static bool sw_begin(void *ctx, unsigned w, unsigned h) {
  sw_gpu_t *g = (sw_gpu_t *)ctx;
  g->w = w; g->h = h;
  g->begin_calls++;
  return true;
}
static void sw_clear(void *ctx, int l, int t, int r, int b, uint32_t rgba) {
  sw_gpu_t *g = (sw_gpu_t *)ctx;
  g->clear_calls++;
  for (int y = t; y < b; y++)
    for (int x = l; x < r; x++)
      g->fbo[(size_t)y * g->w + (size_t)x] = rgba;
}
static bool sw_draw_bitmap(void *ctx, const wc_gpu_bitmap_t *cmd) {
  sw_gpu_t *g = (sw_gpu_t *)ctx;
  if (cmd->has_quad) return false; // exercise CPU fallback when transformed
  g->bitmap_calls++;
  for (int y = cmd->clip_t; y < cmd->clip_b; y++) {
    unsigned sy = (unsigned)(((int64_t)(y - cmd->dst_t) * 2 + 1) * cmd->source_height /
                             ((int64_t)(cmd->dst_b - cmd->dst_t) * 2));
    if (sy >= cmd->source_height) sy = cmd->source_height - 1;
    int ty = (int)sy - cmd->source_y;
    if (ty < 0 || ty >= (int)cmd->height) continue;
    for (int x = cmd->clip_l; x < cmd->clip_r; x++) {
      unsigned sx = (unsigned)(((int64_t)(x - cmd->dst_l) * 2 + 1) * cmd->source_width /
                               ((int64_t)(cmd->dst_r - cmd->dst_l) * 2));
      if (sx >= cmd->source_width) sx = cmd->source_width - 1;
      int tx = (int)sx - cmd->source_x;
      if (tx < 0 || tx >= (int)cmd->width) continue;
      uint32_t px = cmd->pixels[(size_t)ty * cmd->stride + (size_t)tx];
      unsigned cov = cmd->force_opaque ? 255u : (px >> 24);
      if (!cov) continue;
      if (cmd->is_ink36 && (px & 0xffffffu) == cmd->ink36_key_rgb) continue;
      uint32_t *dst = &g->fbo[(size_t)y * g->w + (size_t)x];
      if (cmd->d85 && (cmd->ink == 9 || cmd->opacity < 100u || cmd->colorize)) {
        *dst = dg_rgba_ink_v(true, *dst, px, cmd->ink, cov, cmd->opacity,
                             cmd->colorize ? cmd->fore_rgb : 0u,
                             cmd->colorize ? cmd->back_rgb : 0xffffffu);
      } else {
        unsigned a = cmd->opacity >= 100u ? cov : (cov * cmd->opacity / 100u);
        *dst = dg_rgba_blend(*dst, px & 0xffffffu, a);
      }
    }
  }
  return true;
}
static void sw_upload(void *ctx, const uint32_t *px, unsigned sw, int l, int t, int r, int b) {
  sw_gpu_t *g = (sw_gpu_t *)ctx;
  g->upload_calls++;
  for (int y = t; y < b; y++)
    memcpy(&g->fbo[(size_t)y * g->w + (size_t)l],
           &px[(size_t)y * sw + (size_t)l], (size_t)(r - l) * sizeof(uint32_t));
}
static bool sw_readback(void *ctx, uint32_t *px, unsigned sw, int l, int t, int r, int b) {
  sw_gpu_t *g = (sw_gpu_t *)ctx;
  g->readback_calls++;
  for (int y = t; y < b; y++)
    memcpy(&px[(size_t)y * sw + (size_t)l],
           &g->fbo[(size_t)y * g->w + (size_t)l], (size_t)(r - l) * sizeof(uint32_t));
  return true;
}
static void sw_evict(void *ctx, uint32_t id) { (void)id; ((sw_gpu_t *)ctx)->evict_calls++; }
static void sw_end(void *ctx) { (void)ctx; }

static uint32_t hybrid_asset(void *ctx, const char *name, uint8_t *out, uint32_t cap) {
  (void)ctx;
  unsigned w = 16, h = 12;
  uint32_t bytes = 32 + w * h * 4;
  if (!out) return bytes;
  assert(cap >= bytes);
  memset(out, 0, bytes);
  memcpy(out, "FDI2", 4);
  out[4] = (uint8_t)(bytes >> 24); out[5] = (uint8_t)(bytes >> 16);
  out[6] = (uint8_t)(bytes >> 8);  out[7] = (uint8_t)bytes;
  out[8] = (uint8_t)(w >> 8);      out[9] = (uint8_t)w;
  out[10] = (uint8_t)(h >> 8);     out[11] = (uint8_t)h;
  out[16] = 1; out[19] = 32;
  bool alt = !strcmp(name, "fg.fdi");
  for (unsigned y = 0; y < h; y++)
    for (unsigned x = 0; x < w; x++) {
      uint8_t *p = out + 32 + (y * w + x) * 4;
      p[0] = alt ? 220 : 40;
      p[1] = alt ? 60 : 120;
      p[2] = alt ? 30 : 200;
      p[3] = (alt && x == 0) ? 0 : (alt && x == 1) ? 128 : 255;
    }
  return bytes;
}

static void test_compositor_hybrid_equivalence(void) {
  static wc_t gpu_wc, cpu_wc;
  static sw_gpu_t sw_gpu;
  static dg_runtime_t dir;
  static lv_runtime_t vals;
  static uint32_t pal[256] = {0xffffff, 0x000000, 0x208040};
  static const lv_movie_t code = {.name = "GLTEST.DXR"};
  static const dg_cast_t cast = {.name = "Internal", .file = 1, .cast = 1};
  static const dg_frame_t score[] = {{0, 0}};
  static dg_member_t members[] = {
      {.id = DG_ID(1, 1, 1), .number = 1, .cast = 1, .type = 1, .width = 16, .height = 12, .asset = "bg.fdi"},
      {.id = DG_ID(1, 1, 2), .number = 2, .cast = 1, .type = 8, .shape = 2, .filled = 1, .pattern = 1},
      {.id = DG_ID(1, 1, 3), .number = 3, .cast = 1, .type = 1, .width = 16, .height = 12, .asset = "fg.fdi"},
  };
  static const dg_movie_t movie = {
      .id = 1, .code = &code, .casts = &cast, .cast_count = 1,
      .members = members, .member_count = 3,
      .frames = score, .frame_count = 1, .palette = pal,
      .stage_color = 0x174c9a,
  };

  memset(&sw_gpu, 0, sizeof(sw_gpu));
  lv_init(&vals, (lv_services_t){0}, NULL, NULL, 0, 1);
  dg_init(&dir, &vals, (dg_platform_t){0}, NULL, NULL, 0, 1);
  assert(dg_enter(&dir, &movie, 1, NULL, 0));

  wc_init_stage(&gpu_wc, (wc_host_t){.read = hybrid_asset}, 4u * 1024u * 1024u, 64, 48);
  wc_init_stage(&cpu_wc, (wc_host_t){.read = hybrid_asset}, 4u * 1024u * 1024u, 64, 48);
  wc_set_gpu(&gpu_wc, (wc_gpu_t){
      .ctx = &sw_gpu, .begin_scene = sw_begin, .clear_rect = sw_clear,
      .draw_bitmap = sw_draw_bitmap, .upload_rect = sw_upload,
      .readback_rect = sw_readback, .evict_texture = sw_evict, .end_scene = sw_end,
  });

  // Scene with bitmap (GPU) -> oval shape (CPU sync) -> bitmap (GPU) in exact z-order!
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 12, .y = 10, .width = 16, .height = 12,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 18, .y = 14, .width = 14, .height = 10,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 2, .back = 0},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 3), .type = 16, .x = 20, .y = 12, .width = 16, .height = 12,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  dg_sprite_changed(&dir, 1);
  dg_sprite_changed(&dir, 2);
  dg_sprite_changed(&dir, 3);

  assert(wc_render(&gpu_wc, &dir, 0, 0, false, 0));
  assert(wc_render(&cpu_wc, &dir, 0, 0, false, 0));
  assert(wc_gpu_rendered(&gpu_wc));
  assert(sw_gpu.bitmap_calls == 2 && sw_gpu.readback_calls == 1 && sw_gpu.upload_calls == 1);
  assert(memcmp(sw_gpu.fbo, cpu_wc.scene, 64u * 48u * sizeof(uint32_t)) == 0);

  // Move bitmap sprite 3: exercises GPU incremental damage-rect path!
  dir.sprites[3].value.x += 6;
  dg_sprite_changed(&dir, 3);
  assert(wc_render(&gpu_wc, &dir, 0, 0, false, 0));
  assert(wc_render(&cpu_wc, &dir, 0, 0, false, 0));
  assert(memcmp(sw_gpu.fbo, cpu_wc.scene, 64u * 48u * sizeof(uint32_t)) == 0);

  // Cursor-only frame: zero scene renders, GPU cursor descriptor updated.
  unsigned begins = sw_gpu.begin_calls;
  assert(wc_render(&gpu_wc, &dir, 30, 20, true, 0));
  assert(sw_gpu.begin_calls == begins);
  assert(gpu_wc.gpu_cursor.active && gpu_wc.gpu_cursor.width == 16 && gpu_wc.gpu_cursor.height == 16);

  // wc_capture_stage() must materialize GPU scene on demand and match CPU scene bit-for-bit.
  unsigned reads_before = sw_gpu.readback_calls;
  wc_capture_stage(&gpu_wc, DG_ID(1, 1, 1));
  assert(sw_gpu.readback_calls == reads_before + 1);
  assert(memcmp(gpu_wc.stage_snapshot.pixels, cpu_wc.scene, 64u * 48u * sizeof(uint32_t)) == 0);

  wc_release(&gpu_wc);
  assert(sw_gpu.evict_calls >= 2);
  wc_release(&cpu_wc);
  dg_films_dispose(&dir);
  dg_images_dispose(&dir);
}

static bool mock_text_raster(void *ctx, const char *text, int w, int h,
                             const wc_text_style_t *style, uint8_t *cov) {
  (void)ctx; (void)text; (void)style;
  memset(cov, 0, (size_t)w * (size_t)h);
  for (int y = 1; y + 1 < h; y++)
    for (int x = 1; x + 1 < w; x++)
      cov[(size_t)y * (size_t)w + (size_t)x] = (x & 1) ? 255u : 128u;
  return true;
}

static void test_gpu_shapes_and_text_zero_readback(void) {
  static wc_t gpu_wc, cpu_wc;
  static sw_gpu_t sw_gpu;
  static dg_runtime_t dir;
  static lv_runtime_t vals;
  static uint32_t pal[256] = {0xffffff, 0x000000, 0x208040, 0xc03010};
  static const lv_movie_t code = {.name = "RECTTEST.DXR"};
  static const dg_cast_t cast = {.name = "Internal", .file = 1, .cast = 1};
  static const dg_frame_t score[] = {{0, 0}};
  static dg_member_t members[] = {
      {.id = DG_ID(1, 1, 1), .number = 1, .cast = 1, .type = 8, .shape = 1, .filled = 1, .pattern = 1},
      {.id = DG_ID(1, 1, 2), .number = 2, .cast = 1, .type = 8, .shape = 1, .filled = 0, .pattern = 1},
      {.id = DG_ID(1, 1, 3), .number = 3, .cast = 1, .type = 3, .width = 24, .height = 10, .text = "HI"},
  };
  static const dg_movie_t movie = {
      .id = 1, .code = &code, .casts = &cast, .cast_count = 1,
      .members = members, .member_count = 3,
      .frames = score, .frame_count = 1, .palette = pal,
      .stage_color = 0x174c9a,
  };

  memset(&sw_gpu, 0, sizeof(sw_gpu));
  lv_init(&vals, (lv_services_t){0}, NULL, NULL, 0, 1);
  dg_init(&dir, &vals, (dg_platform_t){0}, NULL, NULL, 0, 1);
  assert(dg_enter(&dir, &movie, 1, NULL, 0));

  wc_host_t host = {.text = mock_text_raster};
  wc_init_stage(&gpu_wc, host, 4u * 1024u * 1024u, 64, 48);
  wc_init_stage(&cpu_wc, host, 4u * 1024u * 1024u, 64, 48);
  wc_set_gpu(&gpu_wc, (wc_gpu_t){
      .ctx = &sw_gpu, .begin_scene = sw_begin, .clear_rect = sw_clear,
      .draw_bitmap = sw_draw_bitmap, .upload_rect = sw_upload,
      .readback_rect = sw_readback, .evict_texture = sw_evict, .end_scene = sw_end,
  });

  // Filled rect with default line=1 (thickness=2), translucent filled rect,
  // unfilled 2px outline rect, and text member: ALL must execute on GPU with 0 readbacks!
  dir.sprites[1] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 16, .y = 12, .width = 20, .height = 14,
                .stretch = 1, .blend = 100, .ink = 0, .fore = 2, .back = 0, .thickness = 2},
      .visible = true, .stretch = true};
  dir.sprites[2] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 1), .type = 16, .x = 28, .y = 20, .width = 24, .height = 16,
                .stretch = 1, .blend = 40, .ink = 0, .fore = 3, .back = 0, .thickness = 2},
      .visible = true, .stretch = true};
  dir.sprites[3] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 2), .type = 16, .x = 32, .y = 24, .width = 20, .height = 16,
                .stretch = 1, .blend = 50, .ink = 0, .fore = 1, .back = 0, .thickness = 3},
      .visible = true, .stretch = true};
  dir.sprites[4] = (dg_sprite_t){
      .value = {.member = DG_ID(1, 1, 3), .type = 16, .x = 20, .y = 32, .width = 24, .height = 10,
                .stretch = 1, .blend = 100, .ink = 8, .fore = 1, .back = 0},
      .visible = true, .stretch = true};
  for (unsigned i = 1; i <= 4; i++)
    dg_sprite_changed(&dir, i);

  assert(wc_render(&gpu_wc, &dir, 0, 0, false, 0));
  assert(wc_render(&cpu_wc, &dir, 0, 0, false, 0));
  assert(wc_gpu_rendered(&gpu_wc));
  assert(sw_gpu.readback_calls == 0 && sw_gpu.upload_calls == 0);
  assert(memcmp(sw_gpu.fbo, cpu_wc.scene, 64u * 48u * sizeof(uint32_t)) == 0);

  wc_release(&gpu_wc);
  wc_release(&cpu_wc);
  dg_films_dispose(&dir);
  dg_images_dispose(&dir);
}

int main(void) {
  test_gl_lifecycle_and_cache();
  test_gl_init_failure_fallback();
  test_compositor_hybrid_equivalence();
  test_gpu_shapes_and_text_zero_readback();
  puts("Android OpenGL ES 3.0 renderer, cache, fallback and hybrid compositor passed");
  return 0;
}
