#ifndef DIRECTOR64_ANDROID_GL_RENDERER_H
#define DIRECTOR64_ANDROID_GL_RENDERER_H
// OpenGL ES 3.0 compositor and presenter for Android TV (MIN_SDK = 28).
// Owns EGL/GLES3 state exclusively on the game worker thread, composites
// sprites into a top-down RGBA8 scene FBO, caches decoded sprite textures in
// VRAM, and presents with hardware scaling + GPU cursor overlay.
#include "compositor.h"
#ifndef DIRECTOR64_GL_HEADLESS
#include <android/native_window.h>
#endif
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct d64_gl d64_gl_t;

d64_gl_t *d64_gl_create(size_t texture_budget);
void d64_gl_destroy(d64_gl_t *gl);

// Returns the wc_gpu_t callback table bound to `gl` for wc_set_gpu / d64_set_gpu.
wc_gpu_t d64_gl_gpu(d64_gl_t *gl);

#ifdef DIRECTOR64_GL_HEADLESS
// Initializes a headless EGL/GLES3 pbuffer context (e.g. Mesa llvmpipe) sized
// to stage_w x stage_h for automated GPU-vs-CPU parity verification on host.
bool d64_gl_prepare_headless(d64_gl_t *gl, unsigned stage_w, unsigned stage_h);

// Presents like d64_gl_present and reads back the default framebuffer in
// top-down RGBA8 layout (stage_w * stage_h uint32_t pixels) before swap.
bool d64_gl_present_readback(d64_gl_t *gl, bool gpu_rendered,
                             const uint32_t *cpu_pixels, const int *dirty_rect,
                             const wc_gpu_cursor_t *cursor, uint32_t *out_rgba);
#else
// Ensures EGL/GLES3 is initialized and attached to `window` (`generation`),
// with stage FBO/textures sized to stage_w x stage_h. Preserves EGLContext and
// cached textures across surface replacement when a pbuffer is available.
// Returns false if EGL/GLES3 could not be initialized (caller falls back to CPU).
bool d64_gl_prepare(d64_gl_t *gl, ANativeWindow *window, unsigned generation,
                    unsigned stage_w, unsigned stage_h);
#endif

// Detaches the current EGL window surface (keeping context/textures alive).
void d64_gl_detach(d64_gl_t *gl);
bool d64_gl_ready(const d64_gl_t *gl);

// Presents either the GPU-composited scene FBO (`gpu_rendered == true`) with
// optional GPU cursor overlay, or uploads `dirty_rect` (or full stage if NULL)
// from `cpu_pixels` and presents via hardware-scaled quad + eglSwapBuffers.
bool d64_gl_present(d64_gl_t *gl, bool gpu_rendered, const uint32_t *cpu_pixels,
                    const int *dirty_rect, const wc_gpu_cursor_t *cursor);

#endif
