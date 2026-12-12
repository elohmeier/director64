// OpenGL ES 3.0 compositor and presenter for Android TV.
#include "gl_renderer.h"
#include <EGL/egl.h>
#include <GLES3/gl3.h>
#ifdef DIRECTOR64_GL_HEADLESS
#include <EGL/eglext.h>
#include <stdio.h>
#define GL_LOG(...)                                                            \
  do {                                                                         \
    fprintf(stderr, "director64-gl: " __VA_ARGS__);                            \
    fputc('\n', stderr);                                                       \
  } while (0)
#else
#include <android/log.h>
#define GL_LOG(...)                                                            \
  __android_log_print(ANDROID_LOG_INFO, "director64", __VA_ARGS__)
#endif
#include <stdlib.h>
#include <string.h>

enum {
  GL_TEX_HASH_SLOTS = 1024,
  GL_TEX_MAX_ENTRIES = 512,
  GL_PENDING_DELETES = 256,
};

typedef struct {
  uint32_t id;
  GLuint tex;
  unsigned width, height;
  size_t bytes;
  uint64_t last_use;
} gl_tex_entry_t;

struct d64_gl {
  EGLDisplay display;
  EGLConfig config;
  EGLContext context;
  EGLSurface surface;
  EGLSurface pbuffer;
#ifndef DIRECTOR64_GL_HEADLESS
  ANativeWindow *attached_window;
  unsigned attached_generation;
#endif
  int surface_w, surface_h;
  unsigned stage_w, stage_h;
  bool context_ready;
  bool surface_ready;
  bool failed;
  bool scene_bound;
  bool cpu_stage_valid;

  GLint max_tex_size;
  GLuint vao;
  GLuint scene_fbo;
  GLuint scene_tex;
  GLuint stage_tex;
  GLuint transient_tex;
  unsigned transient_w, transient_h;
  GLuint video_y_tex, video_u_tex, video_v_tex;
  unsigned video_w, video_h, video_rev;
  GLuint cursor_tex;
  uint64_t cursor_key;
  unsigned cursor_w, cursor_h;

  GLuint sprite_prog;
  GLint loc_inv_stage;
  GLint loc_quad;
  GLint loc_tex;
  GLint loc_src_size;
  GLint loc_src_origin;
  GLint loc_tex_size;
  GLint loc_dst_rect;
  GLint loc_flip;
  GLint loc_ink;
  GLint loc_opacity;
  GLint loc_depth;
  GLint loc_flags;
  GLint loc_fore;
  GLint loc_back;
  GLint loc_ink36_key;
  GLint loc_ink36_fore;

  GLuint yuv_prog;
  GLint loc_yuv_inv_stage;
  GLint loc_yuv_quad;
  GLint loc_yuv_y;
  GLint loc_yuv_u;
  GLint loc_yuv_v;
  GLint loc_yuv_size;
  GLint loc_yuv_uv_size;
  GLint loc_yuv_flip;
  GLint loc_yuv_opacity;

  GLuint present_prog;
  GLint loc_present_tex;

  GLuint cursor_prog;
  GLint loc_cursor_inv_stage;
  GLint loc_cursor_quad;
  GLint loc_cursor_tex;
  GLint loc_cursor_scene;
  GLint loc_cursor_size;
  GLint loc_cursor_stage_size;

  gl_tex_entry_t entries[GL_TEX_MAX_ENTRIES];
  uint16_t hash[GL_TEX_HASH_SLOTS]; // 0 = empty, else slot + 1
  size_t tex_bytes, tex_budget;
  uint64_t serial;

  GLuint pending_deletes[GL_PENDING_DELETES];
  unsigned pending_delete_count;
};

// ---- Shaders (GLSL ES 3.00) ----

static const char SPRITE_VS[] =
    "#version 300 es\n"
    "uniform vec2 u_inv_stage;\n"
    "uniform vec2 u_quad[4];\n"
    "out vec2 v_uv;\n"
    "void main() {\n"
    "  const int idx[6] = int[6](0, 1, 2, 0, 2, 3);\n"
    "  const vec2 uvs[4] = vec2[4](vec2(0.0, 0.0), vec2(1.0, 0.0),\n"
    "                              vec2(1.0, 1.0), vec2(0.0, 1.0));\n"
    "  int i = idx[gl_VertexID];\n"
    "  gl_Position = vec4(u_quad[i] * u_inv_stage - 1.0, 0.0, 1.0);\n"
    "  v_uv = uvs[i];\n"
    "}\n";

static const char SPRITE_FS[] =
    "#version 300 es\n"
    "precision highp float;\n"
    "precision highp int;\n"
    "in vec2 v_uv;\n"
    "uniform sampler2D u_tex;\n"
    "uniform ivec2 u_src_size;\n"
    "uniform ivec2 u_src_origin;\n"
    "uniform ivec2 u_tex_size;\n"
    "uniform ivec4 u_dst_rect;\n"
    "uniform vec2 u_quad[4];\n"
    "uniform ivec2 u_flip;\n"
    "uniform uint u_ink;\n"
    "uniform uint u_opacity;\n"
    "uniform uint u_depth;\n"
    "uniform uint u_flags;\n"
    "uniform uvec3 u_fore;\n"
    "uniform uvec3 u_back;\n"
    "uniform uvec3 u_ink36_key;\n"
    "uniform uvec3 u_ink36_fore;\n"
    "out vec4 frag_color;\n"
    "void main() {\n"
    "  int sx;\n"
    "  int sy;\n"
    "  if ((u_flags & 16u) == 0u && u_dst_rect.z > 0 && u_dst_rect.w > 0) {\n"
    "    int dx = int(floor(gl_FragCoord.x)) - u_dst_rect.x;\n"
    "    int dy = int(floor(gl_FragCoord.y)) - u_dst_rect.y;\n"
    "    sx = clamp(((dx * 2 + 1) * u_src_size.x) / (u_dst_rect.z * 2), 0, u_src_size.x - 1);\n"
    "    sy = clamp(((dy * 2 + 1) * u_src_size.y) / (u_dst_rect.w * 2), 0, u_src_size.y - 1);\n"
    "    if (u_flip.x != 0) sx = u_src_size.x - 1 - sx;\n"
    "    if (u_flip.y != 0) sy = u_src_size.y - 1 - sy;\n"
    "    sx -= u_src_origin.x;\n"
    "    sy -= u_src_origin.y;\n"
    "  } else {\n"
    "    vec2 b = u_quad[1] - u_quad[0];\n"
    "    vec2 c = u_quad[3] - u_quad[0];\n"
    "    float det = b.x * c.y - b.y * c.x;\n"
    "    vec2 uv;\n"
    "    if (abs(det) >= 0.0001) {\n"
    "      vec2 rel = gl_FragCoord.xy - u_quad[0];\n"
    "      uv = vec2((rel.x * c.y - rel.y * c.x) / det,\n"
    "                (b.x * rel.y - b.y * rel.x) / det);\n"
    "    } else {\n"
    "      uv = v_uv;\n"
    "    }\n"
    "    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) discard;\n"
    "    if (u_flip.x != 0) uv.x = 1.0 - uv.x;\n"
    "    if (u_flip.y != 0) uv.y = 1.0 - uv.y;\n"
    "    sx = clamp(int(floor(uv.x * float(u_src_size.x))), 0, u_src_size.x - 1) - u_src_origin.x;\n"
    "    sy = clamp(int(floor(uv.y * float(u_src_size.y))), 0, u_src_size.y - 1) - u_src_origin.y;\n"
    "  }\n"
    "  if (sx < 0 || sy < 0 || sx >= u_tex_size.x || sy >= u_tex_size.y) discard;\n"
    "  uvec4 s = uvec4(round(texelFetch(u_tex, ivec2(sx, sy), 0) * 255.0));\n"
    "  uint cov = ((u_flags & 2u) != 0u) ? 255u : s.a;\n"
    "  if (cov == 0u) discard;\n"
    "  if ((u_flags & 4u) != 0u) {\n"
    "    if (u_depth == 1u) {\n"
    "      if ((s.r | s.g | s.b) != 0u) discard;\n"
    "      s.rgb = u_ink36_fore;\n"
    "    } else if (s.rgb == u_ink36_key) {\n"
    "      discard;\n"
    "    }\n"
    "  }\n"
    "  bool d85 = (u_flags & 1u) != 0u;\n"
    "  bool colorize = (u_flags & 8u) != 0u;\n"
    "  if (u_opacity >= 100u && u_ink == 40u) {\n"
    "    uvec3 sc = u_back + uvec3(equal(u_back, uvec3(255u)));\n"
    "    s.rgb = min(u_fore + ((s.rgb * sc) >> 8u) + 255u - ((255u * sc) >> 8u), uvec3(255u));\n"
    "  } else if (u_opacity >= 100u && u_ink == 41u) {\n"
    "    uvec3 sc = u_back + uvec3(equal(u_back, uvec3(255u)));\n"
    "    s.rgb = min(u_fore + ((s.rgb * sc) >> 8u), uvec3(255u));\n"
    "  } else if (colorize && !(u_opacity < 100u && (u_ink == 40u || u_ink == 41u))) {\n"
    "    s.rgb = (s.rgb & u_back) | ((255u - s.rgb) & u_fore);\n"
    "  }\n"
    "  float alpha;\n"
    "  if (d85) {\n"
    "    float cw = (u_ink == 9u) ? ((cov == 255u) ? 1.0 : float(cov) / 256.0)\n"
    "                             : (float(cov) / 255.0);\n"
    "    float ow = (u_opacity < 100u) ? (float((u_opacity * 255u + 49u) / 100u) / 256.0) : 1.0;\n"
    "    alpha = cw * ow;\n"
    "  } else {\n"
    "    uint a = (u_opacity >= 100u) ? cov : ((cov * u_opacity) / 100u);\n"
    "    if (a == 0u) discard;\n"
    "    alpha = float(a) / 255.0;\n"
    "  }\n"
    "  frag_color = vec4(vec3(s.rgb) / 255.0, alpha);\n"
    "}\n";

static const char VIDEO_YUV_FS[] =
    "#version 300 es\n"
    "precision highp float;\n"
    "precision highp int;\n"
    "in vec2 v_uv;\n"
    "uniform sampler2D u_tex_y;\n"
    "uniform sampler2D u_tex_u;\n"
    "uniform sampler2D u_tex_v;\n"
    "uniform ivec2 u_vid_size;\n"
    "uniform ivec2 u_uv_size;\n"
    "uniform ivec2 u_flip;\n"
    "uniform uint u_opacity;\n"
    "out vec4 frag_color;\n"
    "void main() {\n"
    "  vec2 uv = v_uv;\n"
    "  if (u_flip.x != 0) uv.x = 1.0 - uv.x;\n"
    "  if (u_flip.y != 0) uv.y = 1.0 - uv.y;\n"
    "  int sx = clamp(int(floor(uv.x * float(u_vid_size.x))), 0, u_vid_size.x - 1);\n"
    "  int sy = clamp(int(floor(uv.y * float(u_vid_size.y))), 0, u_vid_size.y - 1);\n"
    "  int cx = clamp(sx >> 1, 0, u_uv_size.x - 1);\n"
    "  int cy = clamp(sy >> 1, 0, u_uv_size.y - 1);\n"
    "  int yv = int(round(texelFetch(u_tex_y, ivec2(sx, sy), 0).r * 255.0));\n"
    "  int d = int(round(texelFetch(u_tex_u, ivec2(cx, cy), 0).r * 255.0)) - 128;\n"
    "  int e = int(round(texelFetch(u_tex_v, ivec2(cx, cy), 0).r * 255.0)) - 128;\n"
    "  int c = (yv - 16) * 298;\n"
    "  int r = clamp((c + 409 * e + 128) >> 8, 0, 255);\n"
    "  int g = clamp((c - 100 * d - 208 * e + 128) >> 8, 0, 255);\n"
    "  int b = clamp((c + 516 * d + 128) >> 8, 0, 255);\n"
    "  float alpha = (u_opacity >= 100u) ? 1.0 : (float((255u * u_opacity) / 100u) / 255.0);\n"
    "  frag_color = vec4(float(r) / 255.0, float(g) / 255.0, float(b) / 255.0, alpha);\n"
    "}\n";

static const char PRESENT_VS[] =
    "#version 300 es\n"
    "out vec2 v_uv;\n"
    "void main() {\n"
    "  vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0,\n"
    "                  (gl_VertexID == 2) ? 3.0 : -1.0);\n"
    "  gl_Position = vec4(pos, 0.0, 1.0);\n"
    "  vec2 uv = pos * 0.5 + 0.5;\n"
    "  v_uv = vec2(uv.x, 1.0 - uv.y);\n"
    "}\n";

static const char PRESENT_FS[] =
    "#version 300 es\n"
    "precision mediump float;\n"
    "in vec2 v_uv;\n"
    "uniform sampler2D u_tex;\n"
    "out vec4 frag_color;\n"
    "void main() {\n"
    "  frag_color = vec4(texture(u_tex, v_uv).rgb, 1.0);\n"
    "}\n";

static const char CURSOR_VS[] =
    "#version 300 es\n"
    "uniform vec2 u_inv_stage;\n"
    "uniform vec2 u_quad[4];\n"
    "out vec2 v_cuv;\n"
    "out vec2 v_suv;\n"
    "void main() {\n"
    "  const int idx[6] = int[6](0, 1, 2, 0, 2, 3);\n"
    "  const vec2 uvs[4] = vec2[4](vec2(0.0, 0.0), vec2(1.0, 0.0),\n"
    "                              vec2(1.0, 1.0), vec2(0.0, 1.0));\n"
    "  int i = idx[gl_VertexID];\n"
    "  vec2 pos = u_quad[i];\n"
    "  vec2 ndc = pos * u_inv_stage - 1.0;\n"
    "  gl_Position = vec4(ndc.x, -ndc.y, 0.0, 1.0);\n"
    "  v_cuv = uvs[i];\n"
    "  v_suv = pos * (u_inv_stage * 0.5);\n"
    "}\n";

static const char CURSOR_FS[] =
    "#version 300 es\n"
    "precision highp float;\n"
    "precision highp int;\n"
    "in vec2 v_cuv;\n"
    "in vec2 v_suv;\n"
    "uniform sampler2D u_cursor;\n"
    "uniform sampler2D u_scene;\n"
    "uniform ivec2 u_cursor_size;\n"
    "uniform ivec2 u_stage_size;\n"
    "out vec4 frag_color;\n"
    "void main() {\n"
    "  ivec2 cxy = clamp(ivec2(floor(v_cuv * vec2(u_cursor_size))), ivec2(0), u_cursor_size - 1);\n"
    "  uvec4 c = uvec4(round(texelFetch(u_cursor, cxy, 0) * 255.0));\n"
    "  if (c.a == 0u) discard;\n"
    "  if (c.a == 128u) {\n"
    "    ivec2 sxy = clamp(ivec2(floor(v_suv * vec2(u_stage_size))), ivec2(0), u_stage_size - 1);\n"
    "    vec3 bg = texelFetch(u_scene, sxy, 0).rgb;\n"
    "    frag_color = vec4(1.0 - bg, 1.0);\n"
    "  } else {\n"
    "    frag_color = vec4(vec3(c.rgb) / 255.0, 1.0);\n"
    "  }\n"
    "}\n";

// ---- Shader compilation helpers ----

static GLuint compile_shader(GLenum type, const char *source) {
  GLuint s = glCreateShader(type);
  if (!s)
    return 0;
  glShaderSource(s, 1, &source, NULL);
  glCompileShader(s);
  GLint ok = 0;
  glGetShaderiv(s, GL_COMPILE_STATUS, &ok);
  if (!ok) {
    char log[512];
    glGetShaderInfoLog(s, (GLsizei)sizeof(log), NULL, log);
    GL_LOG("GLES shader compile failed: %s", log);
    glDeleteShader(s);
    return 0;
  }
  return s;
}

static GLuint link_program(const char *vs_src, const char *fs_src) {
  GLuint vs = compile_shader(GL_VERTEX_SHADER, vs_src);
  if (!vs)
    return 0;
  GLuint fs = compile_shader(GL_FRAGMENT_SHADER, fs_src);
  if (!fs) {
    glDeleteShader(vs);
    return 0;
  }
  GLuint prog = glCreateProgram();
  if (!prog) {
    glDeleteShader(vs);
    glDeleteShader(fs);
    return 0;
  }
  glAttachShader(prog, vs);
  glAttachShader(prog, fs);
  glLinkProgram(prog);
  glDeleteShader(vs);
  glDeleteShader(fs);
  GLint ok = 0;
  glGetProgramiv(prog, GL_LINK_STATUS, &ok);
  if (!ok) {
    char log[512];
    glGetProgramInfoLog(prog, (GLsizei)sizeof(log), NULL, log);
    GL_LOG("GLES program link failed: %s", log);
    glDeleteProgram(prog);
    return 0;
  }
  return prog;
}

// ---- Texture cache (open addressing with backward-shift deletion) ----

static unsigned tex_hash_slot(uint32_t id) {
  uint32_t h = id * 2654435761u;
  return (h >> 22) & (GL_TEX_HASH_SLOTS - 1u);
}

static gl_tex_entry_t *tex_find(d64_gl_t *gl, uint32_t id) {
  unsigned mask = GL_TEX_HASH_SLOTS - 1u;
  unsigned idx = tex_hash_slot(id);
  while (gl->hash[idx]) {
    gl_tex_entry_t *e = &gl->entries[gl->hash[idx] - 1u];
    if (e->id == id)
      return e;
    idx = (idx + 1u) & mask;
  }
  return NULL;
}

static void tex_hash_insert(d64_gl_t *gl, unsigned slot) {
  unsigned mask = GL_TEX_HASH_SLOTS - 1u;
  unsigned idx = tex_hash_slot(gl->entries[slot].id);
  while (gl->hash[idx])
    idx = (idx + 1u) & mask;
  gl->hash[idx] = (uint16_t)(slot + 1u);
}

static void tex_hash_remove(d64_gl_t *gl, unsigned slot) {
  unsigned mask = GL_TEX_HASH_SLOTS - 1u;
  unsigned idx = tex_hash_slot(gl->entries[slot].id);
  while (gl->hash[idx]) {
    if (gl->hash[idx] == (uint16_t)(slot + 1u)) {
      unsigned hole = idx;
      for (unsigned next = (hole + 1u) & mask; gl->hash[next];
           next = (next + 1u) & mask) {
        unsigned s = gl->hash[next] - 1u;
        unsigned home = tex_hash_slot(gl->entries[s].id);
        if (((next - home) & mask) >= ((next - hole) & mask)) {
          gl->hash[hole] = gl->hash[next];
          hole = next;
        }
      }
      gl->hash[hole] = 0;
      return;
    }
    idx = (idx + 1u) & mask;
  }
}

static void flush_pending_deletes(d64_gl_t *gl) {
  if (!gl->pending_delete_count)
    return;
  glDeleteTextures((GLsizei)gl->pending_delete_count, gl->pending_deletes);
  gl->pending_delete_count = 0;
}

static void tex_evict_slot(d64_gl_t *gl, unsigned slot, bool context_current) {
  gl_tex_entry_t *e = &gl->entries[slot];
  if (!e->tex)
    return;
  tex_hash_remove(gl, slot);
  if (context_current) {
    glDeleteTextures(1, &e->tex);
  } else if (gl->pending_delete_count < GL_PENDING_DELETES) {
    gl->pending_deletes[gl->pending_delete_count++] = e->tex;
  }
  gl->tex_bytes -= e->bytes;
  memset(e, 0, sizeof(*e));
}

static bool tex_evict_oldest(d64_gl_t *gl) {
  unsigned oldest = GL_TEX_MAX_ENTRIES;
  uint64_t best = UINT64_MAX;
  for (unsigned i = 0; i < GL_TEX_MAX_ENTRIES; i++) {
    if (gl->entries[i].tex && gl->entries[i].last_use < best) {
      best = gl->entries[i].last_use;
      oldest = i;
    }
  }
  if (oldest >= GL_TEX_MAX_ENTRIES)
    return false;
  tex_evict_slot(gl, oldest, true);
  return true;
}

static void upload_texture_pixels(GLuint tex, unsigned w, unsigned h,
                                  unsigned stride, const uint32_t *pixels,
                                  bool alloc) {
  glBindTexture(GL_TEXTURE_2D, tex);
  glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
  glPixelStorei(GL_UNPACK_ROW_LENGTH,
                stride && stride != w ? (GLint)stride : 0);
  if (alloc) {
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, (GLsizei)w, (GLsizei)h, 0,
                 GL_RGBA, GL_UNSIGNED_BYTE, pixels);
  } else {
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, (GLsizei)w, (GLsizei)h, GL_RGBA,
                    GL_UNSIGNED_BYTE, pixels);
  }
  glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
}

static GLuint tex_acquire(d64_gl_t *gl, uint32_t id, const uint32_t *pixels,
                          unsigned w, unsigned h, unsigned stride) {
  if (!id) {
    if (!gl->transient_tex)
      glGenTextures(1, &gl->transient_tex);
    if (!gl->transient_tex)
      return 0;
    bool realloc_tex = gl->transient_w != w || gl->transient_h != h;
    upload_texture_pixels(gl->transient_tex, w, h, stride, pixels, realloc_tex);
    gl->transient_w = w;
    gl->transient_h = h;
    return gl->transient_tex;
  }
  gl_tex_entry_t *hit = tex_find(gl, id);
  if (hit) {
    hit->last_use = ++gl->serial;
    return hit->tex;
  }
  size_t bytes = (size_t)w * (size_t)h * 4u;
  if (bytes <= gl->tex_budget) {
    while (gl->tex_bytes + bytes > gl->tex_budget && tex_evict_oldest(gl)) {
    }
  }
  unsigned slot = GL_TEX_MAX_ENTRIES;
  for (unsigned i = 0; i < GL_TEX_MAX_ENTRIES; i++) {
    if (!gl->entries[i].tex) {
      slot = i;
      break;
    }
  }
  if (slot >= GL_TEX_MAX_ENTRIES) {
    if (!tex_evict_oldest(gl))
      return 0;
    for (unsigned i = 0; i < GL_TEX_MAX_ENTRIES; i++) {
      if (!gl->entries[i].tex) {
        slot = i;
        break;
      }
    }
  }
  if (slot >= GL_TEX_MAX_ENTRIES)
    return 0;
  GLuint tex = 0;
  glGenTextures(1, &tex);
  if (!tex)
    return 0;
  upload_texture_pixels(tex, w, h, stride, pixels, true);
  gl->entries[slot] = (gl_tex_entry_t){
      .id = id,
      .tex = tex,
      .width = w,
      .height = h,
      .bytes = bytes,
      .last_use = ++gl->serial,
  };
  tex_hash_insert(gl, slot);
  gl->tex_bytes += bytes;
  return tex;
}

// ---- Stage FBO & resources ----

static void destroy_stage_resources(d64_gl_t *gl) {
  if (gl->scene_fbo) {
    glDeleteFramebuffers(1, &gl->scene_fbo);
    gl->scene_fbo = 0;
  }
  if (gl->scene_tex) {
    glDeleteTextures(1, &gl->scene_tex);
    gl->scene_tex = 0;
  }
  if (gl->stage_tex) {
    glDeleteTextures(1, &gl->stage_tex);
    gl->stage_tex = 0;
  }
  gl->stage_w = gl->stage_h = 0;
  gl->cpu_stage_valid = false;
}

static bool ensure_stage_resources(d64_gl_t *gl, unsigned w, unsigned h) {
  if (gl->stage_w == w && gl->stage_h == h && gl->scene_fbo && gl->scene_tex &&
      gl->stage_tex)
    return true;
  destroy_stage_resources(gl);
  glGenTextures(1, &gl->scene_tex);
  glGenTextures(1, &gl->stage_tex);
  glGenFramebuffers(1, &gl->scene_fbo);
  if (!gl->scene_tex || !gl->stage_tex || !gl->scene_fbo) {
    destroy_stage_resources(gl);
    return false;
  }
  GLuint textures[2] = {gl->scene_tex, gl->stage_tex};
  for (int i = 0; i < 2; i++) {
    glBindTexture(GL_TEXTURE_2D, textures[i]);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, (GLsizei)w, (GLsizei)h, 0,
                 GL_RGBA, GL_UNSIGNED_BYTE, NULL);
  }
  glBindFramebuffer(GL_FRAMEBUFFER, gl->scene_fbo);
  glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D,
                         gl->scene_tex, 0);
  GLenum status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
  glBindFramebuffer(GL_FRAMEBUFFER, 0);
  if (status != GL_FRAMEBUFFER_COMPLETE) {
    GL_LOG("GLES scene FBO incomplete (0x%x)", status);
    destroy_stage_resources(gl);
    return false;
  }
  gl->stage_w = w;
  gl->stage_h = h;
  gl->cpu_stage_valid = false;
  return true;
}

static bool init_gl_programs(d64_gl_t *gl) {
  glGetIntegerv(GL_MAX_TEXTURE_SIZE, &gl->max_tex_size);
  if (gl->max_tex_size < 1024)
    gl->max_tex_size = 2048;

  gl->sprite_prog = link_program(SPRITE_VS, SPRITE_FS);
  gl->yuv_prog = link_program(SPRITE_VS, VIDEO_YUV_FS);
  gl->present_prog = link_program(PRESENT_VS, PRESENT_FS);
  gl->cursor_prog = link_program(CURSOR_VS, CURSOR_FS);
  if (!gl->sprite_prog || !gl->yuv_prog || !gl->present_prog || !gl->cursor_prog)
    return false;

  gl->loc_inv_stage = glGetUniformLocation(gl->sprite_prog, "u_inv_stage");
  gl->loc_quad = glGetUniformLocation(gl->sprite_prog, "u_quad");
  gl->loc_tex = glGetUniformLocation(gl->sprite_prog, "u_tex");
  gl->loc_src_size = glGetUniformLocation(gl->sprite_prog, "u_src_size");
  gl->loc_src_origin = glGetUniformLocation(gl->sprite_prog, "u_src_origin");
  gl->loc_tex_size = glGetUniformLocation(gl->sprite_prog, "u_tex_size");
  gl->loc_dst_rect = glGetUniformLocation(gl->sprite_prog, "u_dst_rect");
  gl->loc_flip = glGetUniformLocation(gl->sprite_prog, "u_flip");
  gl->loc_ink = glGetUniformLocation(gl->sprite_prog, "u_ink");
  gl->loc_opacity = glGetUniformLocation(gl->sprite_prog, "u_opacity");
  gl->loc_depth = glGetUniformLocation(gl->sprite_prog, "u_depth");
  gl->loc_flags = glGetUniformLocation(gl->sprite_prog, "u_flags");
  gl->loc_fore = glGetUniformLocation(gl->sprite_prog, "u_fore");
  gl->loc_back = glGetUniformLocation(gl->sprite_prog, "u_back");
  gl->loc_ink36_key = glGetUniformLocation(gl->sprite_prog, "u_ink36_key");
  gl->loc_ink36_fore = glGetUniformLocation(gl->sprite_prog, "u_ink36_fore");

  gl->loc_yuv_inv_stage = glGetUniformLocation(gl->yuv_prog, "u_inv_stage");
  gl->loc_yuv_quad = glGetUniformLocation(gl->yuv_prog, "u_quad");
  gl->loc_yuv_y = glGetUniformLocation(gl->yuv_prog, "u_tex_y");
  gl->loc_yuv_u = glGetUniformLocation(gl->yuv_prog, "u_tex_u");
  gl->loc_yuv_v = glGetUniformLocation(gl->yuv_prog, "u_tex_v");
  gl->loc_yuv_size = glGetUniformLocation(gl->yuv_prog, "u_vid_size");
  gl->loc_yuv_uv_size = glGetUniformLocation(gl->yuv_prog, "u_uv_size");
  gl->loc_yuv_flip = glGetUniformLocation(gl->yuv_prog, "u_flip");
  gl->loc_yuv_opacity = glGetUniformLocation(gl->yuv_prog, "u_opacity");

  gl->loc_present_tex = glGetUniformLocation(gl->present_prog, "u_tex");

  gl->loc_cursor_inv_stage = glGetUniformLocation(gl->cursor_prog, "u_inv_stage");
  gl->loc_cursor_quad = glGetUniformLocation(gl->cursor_prog, "u_quad");
  gl->loc_cursor_tex = glGetUniformLocation(gl->cursor_prog, "u_cursor");
  gl->loc_cursor_scene = glGetUniformLocation(gl->cursor_prog, "u_scene");
  gl->loc_cursor_size = glGetUniformLocation(gl->cursor_prog, "u_cursor_size");
  gl->loc_cursor_stage_size = glGetUniformLocation(gl->cursor_prog, "u_stage_size");

  glGenVertexArrays(1, &gl->vao);
  return gl->vao != 0;
}

static void destroy_gl_objects(d64_gl_t *gl) {
  flush_pending_deletes(gl);
  for (unsigned i = 0; i < GL_TEX_MAX_ENTRIES; i++) {
    if (gl->entries[i].tex)
      glDeleteTextures(1, &gl->entries[i].tex);
  }
  memset(gl->entries, 0, sizeof(gl->entries));
  memset(gl->hash, 0, sizeof(gl->hash));
  gl->tex_bytes = 0;
  if (gl->transient_tex) {
    glDeleteTextures(1, &gl->transient_tex);
    gl->transient_tex = 0;
    gl->transient_w = gl->transient_h = 0;
  }
  GLuint vtex[3] = {gl->video_y_tex, gl->video_u_tex, gl->video_v_tex};
  for (int i = 0; i < 3; i++)
    if (vtex[i]) glDeleteTextures(1, &vtex[i]);
  gl->video_y_tex = gl->video_u_tex = gl->video_v_tex = 0;
  gl->video_w = gl->video_h = gl->video_rev = 0;
  if (gl->cursor_tex) {
    glDeleteTextures(1, &gl->cursor_tex);
    gl->cursor_tex = 0;
    gl->cursor_key = 0;
    gl->cursor_w = gl->cursor_h = 0;
  }
  destroy_stage_resources(gl);
  if (gl->vao) {
    glDeleteVertexArrays(1, &gl->vao);
    gl->vao = 0;
  }
  if (gl->sprite_prog) {
    glDeleteProgram(gl->sprite_prog);
    gl->sprite_prog = 0;
  }
  if (gl->yuv_prog) {
    glDeleteProgram(gl->yuv_prog);
    gl->yuv_prog = 0;
  }
  if (gl->present_prog) {
    glDeleteProgram(gl->present_prog);
    gl->present_prog = 0;
  }
  if (gl->cursor_prog) {
    glDeleteProgram(gl->cursor_prog);
    gl->cursor_prog = 0;
  }
}

static void teardown_egl(d64_gl_t *gl) {
  if (gl->display != EGL_NO_DISPLAY) {
    if (gl->context != EGL_NO_CONTEXT) {
      EGLSurface cur = gl->surface != EGL_NO_SURFACE ? gl->surface : gl->pbuffer;
      if (cur != EGL_NO_SURFACE &&
          eglMakeCurrent(gl->display, cur, cur, gl->context) == EGL_TRUE) {
        destroy_gl_objects(gl);
      }
      eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    }
    if (gl->surface != EGL_NO_SURFACE)
      eglDestroySurface(gl->display, gl->surface);
    if (gl->pbuffer != EGL_NO_SURFACE)
      eglDestroySurface(gl->display, gl->pbuffer);
    if (gl->context != EGL_NO_CONTEXT)
      eglDestroyContext(gl->display, gl->context);
    eglTerminate(gl->display);
  }
  gl->display = EGL_NO_DISPLAY;
  gl->context = EGL_NO_CONTEXT;
  gl->surface = EGL_NO_SURFACE;
  gl->pbuffer = EGL_NO_SURFACE;
#ifndef DIRECTOR64_GL_HEADLESS
  if (gl->attached_window) {
    ANativeWindow_release(gl->attached_window);
    gl->attached_window = NULL;
  }
  gl->attached_generation = 0;
#endif
  gl->context_ready = false;
  gl->surface_ready = false;
  gl->scene_bound = false;
  gl->cpu_stage_valid = false;
  gl->pending_delete_count = 0;
  memset(gl->entries, 0, sizeof(gl->entries));
  memset(gl->hash, 0, sizeof(gl->hash));
  gl->tex_bytes = 0;
}

#ifndef DIRECTOR64_GL_HEADLESS
static bool init_egl_context(d64_gl_t *gl) {
  if (gl->context_ready)
    return true;
  if (gl->failed)
    return false;
  gl->display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
  if (gl->display == EGL_NO_DISPLAY ||
      eglInitialize(gl->display, NULL, NULL) != EGL_TRUE) {
    GL_LOG("EGL display init failed; falling back to CPU presentation");
    gl->failed = true;
    teardown_egl(gl);
    return false;
  }
  static const EGLint attribs_pbuf[] = {
      EGL_SURFACE_TYPE, EGL_WINDOW_BIT | EGL_PBUFFER_BIT,
      EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
      EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
      EGL_NONE,
  };
  static const EGLint attribs_win[] = {
      EGL_SURFACE_TYPE, EGL_WINDOW_BIT,
      EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
      EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
      EGL_NONE,
  };
  EGLint count = 0;
  bool have_pbuf = true;
  if (eglChooseConfig(gl->display, attribs_pbuf, &gl->config, 1, &count) != EGL_TRUE ||
      count < 1) {
    have_pbuf = false;
    if (eglChooseConfig(gl->display, attribs_win, &gl->config, 1, &count) != EGL_TRUE ||
        count < 1) {
      GL_LOG("EGL ES3 config unavailable; falling back to CPU presentation");
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
  }
  static const EGLint ctx_attribs[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
  gl->context = eglCreateContext(gl->display, gl->config, EGL_NO_CONTEXT, ctx_attribs);
  if (gl->context == EGL_NO_CONTEXT) {
    GL_LOG("EGL ES3 context creation failed; falling back to CPU presentation");
    gl->failed = true;
    teardown_egl(gl);
    return false;
  }
  if (have_pbuf) {
    static const EGLint pb_attribs[] = {EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE};
    gl->pbuffer = eglCreatePbufferSurface(gl->display, gl->config, pb_attribs);
  }
  gl->context_ready = true;
  return true;
}
#endif

// ---- wc_gpu_t callbacks ----

static bool gl_begin_scene(void *ctx, unsigned width, unsigned height) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->surface_ready || !gl->context_ready)
    return false;
  if (!ensure_stage_resources(gl, width, height))
    return false;
  flush_pending_deletes(gl);
  glBindFramebuffer(GL_FRAMEBUFFER, gl->scene_fbo);
  glViewport(0, 0, (GLsizei)width, (GLsizei)height);
  glEnable(GL_SCISSOR_TEST);
  glDisable(GL_DEPTH_TEST);
  glDisable(GL_CULL_FACE);
  glEnable(GL_BLEND);
  glBlendEquation(GL_FUNC_ADD);
  glBlendFuncSeparate(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ZERO, GL_ONE);
  gl->scene_bound = true;
  return true;
}

static void gl_clear_rect(void *ctx, int l, int t, int r, int b, uint32_t color) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->scene_bound || r <= l || b <= t)
    return;
  glScissor(l, t, r - l, b - t);
  glClearColor((float)(color & 255u) / 255.0f,
               (float)((color >> 8) & 255u) / 255.0f,
               (float)((color >> 16) & 255u) / 255.0f, 1.0f);
  glClear(GL_COLOR_BUFFER_BIT);
}

static bool gl_draw_bitmap(void *ctx, const wc_gpu_bitmap_t *cmd) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->scene_bound || !cmd || !cmd->pixels || !cmd->width || !cmd->height)
    return false;
  if ((GLint)cmd->width > gl->max_tex_size || (GLint)cmd->height > gl->max_tex_size)
    return false;
  GLuint tex = tex_acquire(gl, cmd->tex_id, cmd->pixels, cmd->width, cmd->height,
                           cmd->stride);
  if (!tex)
    return false;
  glScissor(cmd->clip_l, cmd->clip_t, cmd->clip_r - cmd->clip_l,
            cmd->clip_b - cmd->clip_t);
  glUseProgram(gl->sprite_prog);
  glUniform2f(gl->loc_inv_stage, 2.0f / (float)gl->stage_w,
              2.0f / (float)gl->stage_h);
  glActiveTexture(GL_TEXTURE0);
  glBindTexture(GL_TEXTURE_2D, tex);
  glUniform1i(gl->loc_tex, 0);
  glUniform2i(gl->loc_src_size, (GLint)cmd->source_width, (GLint)cmd->source_height);
  glUniform2i(gl->loc_src_origin, cmd->source_x, cmd->source_y);
  glUniform2i(gl->loc_tex_size, (GLint)cmd->width, (GLint)cmd->height);
  glUniform4i(gl->loc_dst_rect, cmd->dst_l, cmd->dst_t, cmd->dst_r - cmd->dst_l,
              cmd->dst_b - cmd->dst_t);
  glUniform2i(gl->loc_flip, cmd->flip_h ? 1 : 0, cmd->flip_v ? 1 : 0);
  glUniform1ui(gl->loc_ink, cmd->ink);
  glUniform1ui(gl->loc_opacity, cmd->opacity);
  glUniform1ui(gl->loc_depth, cmd->depth);
  GLuint flags = (cmd->d85 ? 1u : 0u) | (cmd->force_opaque ? 2u : 0u) |
                 (cmd->is_ink36 ? 4u : 0u) | (cmd->colorize ? 8u : 0u) |
                 (cmd->has_quad ? 16u : 0u);
  glUniform1ui(gl->loc_flags, flags);
  glUniform3ui(gl->loc_fore, cmd->fore_rgb & 255u, (cmd->fore_rgb >> 8) & 255u,
               (cmd->fore_rgb >> 16) & 255u);
  glUniform3ui(gl->loc_back, cmd->back_rgb & 255u, (cmd->back_rgb >> 8) & 255u,
               (cmd->back_rgb >> 16) & 255u);
  glUniform3ui(gl->loc_ink36_key, cmd->ink36_key_rgb & 255u,
               (cmd->ink36_key_rgb >> 8) & 255u,
               (cmd->ink36_key_rgb >> 16) & 255u);
  glUniform3ui(gl->loc_ink36_fore, cmd->ink36_fore_rgb & 255u,
               (cmd->ink36_fore_rgb >> 8) & 255u,
               (cmd->ink36_fore_rgb >> 16) & 255u);

  float quad[8];
  if (cmd->has_quad) {
    memcpy(quad, cmd->quad, sizeof(quad));
  } else {
    quad[0] = (float)cmd->dst_l; quad[1] = (float)cmd->dst_t;
    quad[2] = (float)cmd->dst_r; quad[3] = (float)cmd->dst_t;
    quad[4] = (float)cmd->dst_r; quad[5] = (float)cmd->dst_b;
    quad[6] = (float)cmd->dst_l; quad[7] = (float)cmd->dst_b;
  }
  glUniform2fv(gl->loc_quad, 4, quad);
  glBindVertexArray(gl->vao);
  glDrawArrays(GL_TRIANGLES, 0, 6);
  glBindVertexArray(0);
  return true;
}

static void upload_r8_plane(GLuint tex, unsigned w, unsigned h,
                            unsigned stride, const uint8_t *plane, bool alloc) {
  glBindTexture(GL_TEXTURE_2D, tex);
  glPixelStorei(GL_UNPACK_ALIGNMENT, 1);
  glPixelStorei(GL_UNPACK_ROW_LENGTH, stride && stride != w ? (GLint)stride : 0);
  if (alloc) {
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(GL_TEXTURE_2D, 0, GL_R8, (GLsizei)w, (GLsizei)h, 0,
                 GL_RED, GL_UNSIGNED_BYTE, plane);
  } else {
    glTexSubImage2D(GL_TEXTURE_2D, 0, 0, 0, (GLsizei)w, (GLsizei)h,
                    GL_RED, GL_UNSIGNED_BYTE, plane);
  }
  glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
  glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
}

static bool gl_draw_video_yuv(void *ctx, const wc_gpu_video_yuv_t *cmd) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->scene_bound || !cmd || !cmd->y || !cmd->u || !cmd->v ||
      !cmd->width || !cmd->height)
    return false;
  if ((GLint)cmd->width > gl->max_tex_size || (GLint)cmd->height > gl->max_tex_size)
    return false;
  unsigned uv_w = (cmd->width + 1u) / 2u;
  unsigned uv_h = (cmd->height + 1u) / 2u;
  if (!gl->video_y_tex) {
    GLuint t[3] = {0, 0, 0};
    glGenTextures(3, t);
    gl->video_y_tex = t[0];
    gl->video_u_tex = t[1];
    gl->video_v_tex = t[2];
    if (!gl->video_y_tex || !gl->video_u_tex || !gl->video_v_tex)
      return false;
  }
  bool realloc_tex = gl->video_w != cmd->width || gl->video_h != cmd->height;
  if (realloc_tex || gl->video_rev != cmd->revision || cmd->revision == 0) {
    upload_r8_plane(gl->video_y_tex, cmd->width, cmd->height, cmd->y_stride,
                    cmd->y, realloc_tex);
    upload_r8_plane(gl->video_u_tex, uv_w, uv_h, cmd->u_stride, cmd->u,
                    realloc_tex);
    upload_r8_plane(gl->video_v_tex, uv_w, uv_h, cmd->v_stride, cmd->v,
                    realloc_tex);
    gl->video_w = cmd->width;
    gl->video_h = cmd->height;
    gl->video_rev = cmd->revision;
  }
  glScissor(cmd->clip_l, cmd->clip_t, cmd->clip_r - cmd->clip_l,
            cmd->clip_b - cmd->clip_t);
  glUseProgram(gl->yuv_prog);
  glUniform2f(gl->loc_yuv_inv_stage, 2.0f / (float)gl->stage_w,
              2.0f / (float)gl->stage_h);
  float quad[8];
  if (cmd->has_quad) {
    memcpy(quad, cmd->quad, sizeof(quad));
  } else {
    quad[0] = (float)cmd->dst_l; quad[1] = (float)cmd->dst_t;
    quad[2] = (float)cmd->dst_r; quad[3] = (float)cmd->dst_t;
    quad[4] = (float)cmd->dst_r; quad[5] = (float)cmd->dst_b;
    quad[6] = (float)cmd->dst_l; quad[7] = (float)cmd->dst_b;
  }
  glUniform2fv(gl->loc_yuv_quad, 4, quad);
  glActiveTexture(GL_TEXTURE0);
  glBindTexture(GL_TEXTURE_2D, gl->video_y_tex);
  glUniform1i(gl->loc_yuv_y, 0);
  glActiveTexture(GL_TEXTURE1);
  glBindTexture(GL_TEXTURE_2D, gl->video_u_tex);
  glUniform1i(gl->loc_yuv_u, 1);
  glActiveTexture(GL_TEXTURE2);
  glBindTexture(GL_TEXTURE_2D, gl->video_v_tex);
  glUniform1i(gl->loc_yuv_v, 2);
  glUniform2i(gl->loc_yuv_size, (GLint)cmd->width, (GLint)cmd->height);
  glUniform2i(gl->loc_yuv_uv_size, (GLint)uv_w, (GLint)uv_h);
  glUniform2i(gl->loc_yuv_flip, cmd->flip_h ? 1 : 0, cmd->flip_v ? 1 : 0);
  glUniform1ui(gl->loc_yuv_opacity, cmd->opacity);
  glBindVertexArray(gl->vao);
  glDrawArrays(GL_TRIANGLES, 0, 6);
  glBindVertexArray(0);
  glActiveTexture(GL_TEXTURE0);
  return true;
}

static void gl_upload_rect(void *ctx, const uint32_t *stage_pixels,
                           unsigned stage_w, int l, int t, int r, int b) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->scene_tex || r <= l || b <= t)
    return;
  glBindTexture(GL_TEXTURE_2D, gl->scene_tex);
  glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
  glPixelStorei(GL_UNPACK_ROW_LENGTH, (GLint)stage_w);
  glTexSubImage2D(GL_TEXTURE_2D, 0, l, t, r - l, b - t, GL_RGBA,
                  GL_UNSIGNED_BYTE,
                  stage_pixels + (size_t)t * (size_t)stage_w + (size_t)l);
  glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
}

static bool gl_readback_rect(void *ctx, uint32_t *stage_pixels, unsigned stage_w,
                             int l, int t, int r, int b) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->scene_fbo || !gl->context_ready || r <= l || b <= t)
    return false;
  bool was_bound = gl->scene_bound;
  if (!was_bound)
    glBindFramebuffer(GL_FRAMEBUFFER, gl->scene_fbo);
  glPixelStorei(GL_PACK_ALIGNMENT, 4);
  glPixelStorei(GL_PACK_ROW_LENGTH, (GLint)stage_w);
  glReadPixels(l, t, r - l, b - t, GL_RGBA, GL_UNSIGNED_BYTE,
               stage_pixels + (size_t)t * (size_t)stage_w + (size_t)l);
  glPixelStorei(GL_PACK_ROW_LENGTH, 0);
  if (!was_bound)
    glBindFramebuffer(GL_FRAMEBUFFER, 0);
  return true;
}

static void gl_evict_texture(void *ctx, uint32_t tex_id) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !tex_id)
    return;
  gl_tex_entry_t *e = tex_find(gl, tex_id);
  if (!e)
    return;
  unsigned slot = (unsigned)(e - gl->entries);
  bool current = gl->context_ready &&
                 (gl->surface_ready || gl->pbuffer != EGL_NO_SURFACE) &&
                 eglGetCurrentContext() == gl->context;
  tex_evict_slot(gl, slot, current);
}

static void gl_end_scene(void *ctx) {
  d64_gl_t *gl = (d64_gl_t *)ctx;
  if (!gl || !gl->scene_bound)
    return;
  glDisable(GL_SCISSOR_TEST);
  glBindFramebuffer(GL_FRAMEBUFFER, 0);
  gl->scene_bound = false;
}

// ---- Public API ----

d64_gl_t *d64_gl_create(size_t texture_budget) {
  d64_gl_t *gl = calloc(1, sizeof(*gl));
  if (!gl)
    return NULL;
  gl->display = EGL_NO_DISPLAY;
  gl->context = EGL_NO_CONTEXT;
  gl->surface = EGL_NO_SURFACE;
  gl->pbuffer = EGL_NO_SURFACE;
  gl->tex_budget = texture_budget ? texture_budget : (64u * 1024u * 1024u);
  return gl;
}

void d64_gl_destroy(d64_gl_t *gl) {
  if (!gl)
    return;
  teardown_egl(gl);
  free(gl);
}

wc_gpu_t d64_gl_gpu(d64_gl_t *gl) {
  if (!gl)
    return (wc_gpu_t){0};
  return (wc_gpu_t){
      .ctx = gl,
      .begin_scene = gl_begin_scene,
      .clear_rect = gl_clear_rect,
      .draw_bitmap = gl_draw_bitmap,
      .draw_video_yuv = gl_draw_video_yuv,
      .upload_rect = gl_upload_rect,
      .readback_rect = gl_readback_rect,
      .evict_texture = gl_evict_texture,
      .end_scene = gl_end_scene,
  };
}

void d64_gl_detach(d64_gl_t *gl) {
  if (!gl)
    return;
  if (gl->display != EGL_NO_DISPLAY && gl->surface != EGL_NO_SURFACE) {
    if (gl->pbuffer != EGL_NO_SURFACE && gl->context != EGL_NO_CONTEXT) {
      eglMakeCurrent(gl->display, gl->pbuffer, gl->pbuffer, gl->context);
    } else {
      eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    }
    eglDestroySurface(gl->display, gl->surface);
    gl->surface = EGL_NO_SURFACE;
  }
#ifndef DIRECTOR64_GL_HEADLESS
  if (gl->attached_window) {
    ANativeWindow_release(gl->attached_window);
    gl->attached_window = NULL;
  }
  gl->attached_generation = 0;
#endif
  gl->surface_ready = false;
  gl->surface_w = gl->surface_h = 0;
  gl->scene_bound = false;
}

bool d64_gl_ready(const d64_gl_t *gl) {
  return gl && gl->context_ready && gl->surface_ready;
}

#ifdef DIRECTOR64_GL_HEADLESS
bool d64_gl_prepare_headless(d64_gl_t *gl, unsigned stage_w, unsigned stage_h) {
  if (!gl || !stage_w || !stage_h || gl->failed)
    return false;
  if (!gl->context_ready) {
#ifdef EGL_PLATFORM_SURFACELESS_MESA
    gl->display =
        eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, EGL_DEFAULT_DISPLAY, NULL);
#endif
    if (gl->display == EGL_NO_DISPLAY)
      gl->display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (gl->display == EGL_NO_DISPLAY ||
        eglInitialize(gl->display, NULL, NULL) != EGL_TRUE) {
      GL_LOG("headless EGL display init failed (0x%x)", eglGetError());
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    static const EGLint attribs[] = {
        EGL_SURFACE_TYPE, EGL_PBUFFER_BIT,
        EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
        EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
        EGL_NONE,
    };
    EGLint count = 0;
    if (eglChooseConfig(gl->display, attribs, &gl->config, 1, &count) != EGL_TRUE ||
        count < 1) {
      GL_LOG("headless EGL ES3 pbuffer config unavailable");
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    static const EGLint ctx_attribs[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
    gl->context = eglCreateContext(gl->display, gl->config, EGL_NO_CONTEXT, ctx_attribs);
    if (gl->context == EGL_NO_CONTEXT) {
      GL_LOG("headless EGL ES3 context creation failed (0x%x)", eglGetError());
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    gl->context_ready = true;
  }
  if (!gl->surface_ready || gl->surface_w != (int)stage_w ||
      gl->surface_h != (int)stage_h) {
    if (gl->surface != EGL_NO_SURFACE) {
      eglMakeCurrent(gl->display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
      eglDestroySurface(gl->display, gl->surface);
      gl->surface = EGL_NO_SURFACE;
    }
    EGLint pb_attribs[] = {
        EGL_WIDTH, (EGLint)stage_w,
        EGL_HEIGHT, (EGLint)stage_h,
        EGL_NONE,
    };
    gl->surface = eglCreatePbufferSurface(gl->display, gl->config, pb_attribs);
    if (gl->surface == EGL_NO_SURFACE) {
      GL_LOG("headless EGL pbuffer creation failed (0x%x)", eglGetError());
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    if (eglMakeCurrent(gl->display, gl->surface, gl->surface, gl->context) != EGL_TRUE) {
      GL_LOG("headless eglMakeCurrent failed (0x%x)", eglGetError());
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    if (!gl->sprite_prog && !init_gl_programs(gl)) {
      GL_LOG("headless GLES program init failed");
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    gl->surface_w = (int)stage_w;
    gl->surface_h = (int)stage_h;
    gl->surface_ready = true;
    gl->cpu_stage_valid = false;
  }
  return ensure_stage_resources(gl, stage_w, stage_h);
}
#else
bool d64_gl_prepare(d64_gl_t *gl, ANativeWindow *window, unsigned generation,
                    unsigned stage_w, unsigned stage_h) {
  if (!gl || !window || gl->failed)
    return false;
  if (!init_egl_context(gl))
    return false;
  if (!gl->surface_ready || gl->attached_window != window ||
      gl->attached_generation != generation) {
    d64_gl_detach(gl);
    ANativeWindow_acquire(window);
    EGLSurface surf = eglCreateWindowSurface(gl->display, gl->config,
                                             (EGLNativeWindowType)(uintptr_t)window, NULL);
    if (surf == EGL_NO_SURFACE) {
      GL_LOG("EGL window surface creation failed (0x%x)", eglGetError());
      ANativeWindow_release(window);
      return false;
    }
    if (eglMakeCurrent(gl->display, surf, surf, gl->context) != EGL_TRUE) {
      EGLint err = eglGetError();
      GL_LOG("eglMakeCurrent failed (0x%x)", err);
      eglDestroySurface(gl->display, surf);
      ANativeWindow_release(window);
      if (err == EGL_CONTEXT_LOST)
        teardown_egl(gl);
      return false;
    }
    gl->surface = surf;
    gl->attached_window = window;
    gl->attached_generation = generation;
    eglSwapInterval(gl->display, 0);
    if (!gl->sprite_prog && !init_gl_programs(gl)) {
      GL_LOG("GLES program init failed; falling back to CPU presentation");
      gl->failed = true;
      teardown_egl(gl);
      return false;
    }
    gl->surface_ready = true;
    gl->cpu_stage_valid = false;
  }
  EGLint sw = 0, sh = 0;
  eglQuerySurface(gl->display, gl->surface, EGL_WIDTH, &sw);
  eglQuerySurface(gl->display, gl->surface, EGL_HEIGHT, &sh);
  if (sw > 0 && sh > 0) {
    gl->surface_w = (int)sw;
    gl->surface_h = (int)sh;
  } else {
    gl->surface_w = (int)stage_w;
    gl->surface_h = (int)stage_h;
  }
  if (!ensure_stage_resources(gl, stage_w, stage_h))
    return false;
  return true;
}
#endif

static void draw_cursor_overlay(d64_gl_t *gl, const wc_gpu_cursor_t *cursor) {
  if (!cursor || !cursor->active || !cursor->width || !cursor->height)
    return;
  if (!gl->cursor_tex)
    glGenTextures(1, &gl->cursor_tex);
  if (!gl->cursor_tex)
    return;
  if (gl->cursor_key != cursor->key || gl->cursor_w != cursor->width ||
      gl->cursor_h != cursor->height) {
    bool realloc_tex = gl->cursor_w != cursor->width || gl->cursor_h != cursor->height;
    upload_texture_pixels(gl->cursor_tex, cursor->width, cursor->height,
                          cursor->width, cursor->pixels, realloc_tex);
    gl->cursor_key = cursor->key;
    gl->cursor_w = cursor->width;
    gl->cursor_h = cursor->height;
  }
  glDisable(GL_BLEND);
  glUseProgram(gl->cursor_prog);
  glUniform2f(gl->loc_cursor_inv_stage, 2.0f / (float)gl->stage_w,
              2.0f / (float)gl->stage_h);
  glActiveTexture(GL_TEXTURE0);
  glBindTexture(GL_TEXTURE_2D, gl->cursor_tex);
  glUniform1i(gl->loc_cursor_tex, 0);
  glActiveTexture(GL_TEXTURE1);
  glBindTexture(GL_TEXTURE_2D, gl->scene_tex);
  glUniform1i(gl->loc_cursor_scene, 1);
  glUniform2i(gl->loc_cursor_size, (GLint)cursor->width, (GLint)cursor->height);
  glUniform2i(gl->loc_cursor_stage_size, (GLint)gl->stage_w, (GLint)gl->stage_h);

  float x0 = (float)cursor->x;
  float y0 = (float)cursor->y;
  float x1 = (float)(cursor->x + (int)cursor->width);
  float y1 = (float)(cursor->y + (int)cursor->height);
  const float quad[8] = {
      x0, y0,
      x1, y0,
      x1, y1,
      x0, y1,
  };
  glUniform2fv(gl->loc_cursor_quad, 4, quad);
  glBindVertexArray(gl->vao);
  glDrawArrays(GL_TRIANGLES, 0, 6);
  glBindVertexArray(0);
  glActiveTexture(GL_TEXTURE0);
}

static bool present_to_default_fb(d64_gl_t *gl, bool gpu_rendered,
                                  const uint32_t *cpu_pixels,
                                  const int *dirty_rect,
                                  const wc_gpu_cursor_t *cursor) {
  if (!gl || !gl->surface_ready || !gl->context_ready || !gl->stage_w || !gl->stage_h)
    return false;
  flush_pending_deletes(gl);
  GLuint source_tex = gl->scene_tex;
  if (!gpu_rendered) {
    if (!cpu_pixels)
      return false;
    int l = 0, t = 0, r = (int)gl->stage_w, b = (int)gl->stage_h;
    if (gl->cpu_stage_valid && dirty_rect) {
      l = dirty_rect[0] < 0 ? 0 : dirty_rect[0];
      t = dirty_rect[1] < 0 ? 0 : dirty_rect[1];
      r = dirty_rect[2] > (int)gl->stage_w ? (int)gl->stage_w : dirty_rect[2];
      b = dirty_rect[3] > (int)gl->stage_h ? (int)gl->stage_h : dirty_rect[3];
    }
    if (r > l && b > t) {
      glBindTexture(GL_TEXTURE_2D, gl->stage_tex);
      glPixelStorei(GL_UNPACK_ALIGNMENT, 4);
      glPixelStorei(GL_UNPACK_ROW_LENGTH, (GLint)gl->stage_w);
      glTexSubImage2D(GL_TEXTURE_2D, 0, l, t, r - l, b - t, GL_RGBA,
                      GL_UNSIGNED_BYTE,
                      cpu_pixels + (size_t)t * (size_t)gl->stage_w + (size_t)l);
      glPixelStorei(GL_UNPACK_ROW_LENGTH, 0);
    }
    gl->cpu_stage_valid = true;
    source_tex = gl->stage_tex;
  } else {
    gl->cpu_stage_valid = false;
  }
  glBindFramebuffer(GL_FRAMEBUFFER, 0);
  glDisable(GL_SCISSOR_TEST);
  glDisable(GL_DEPTH_TEST);
  glDisable(GL_CULL_FACE);
  glDisable(GL_BLEND);
  glViewport(0, 0, gl->surface_w, gl->surface_h);
  glUseProgram(gl->present_prog);
  glActiveTexture(GL_TEXTURE0);
  glBindTexture(GL_TEXTURE_2D, source_tex);
  GLenum filter = (gl->surface_w == (int)gl->stage_w &&
                   gl->surface_h == (int)gl->stage_h)
                      ? GL_NEAREST
                      : GL_LINEAR;
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, (GLint)filter);
  glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, (GLint)filter);
  glUniform1i(gl->loc_present_tex, 0);
  glBindVertexArray(gl->vao);
  glDrawArrays(GL_TRIANGLES, 0, 3);
  glBindVertexArray(0);

  if (gpu_rendered && cursor && cursor->active)
    draw_cursor_overlay(gl, cursor);
  return true;
}

bool d64_gl_present(d64_gl_t *gl, bool gpu_rendered, const uint32_t *cpu_pixels,
                    const int *dirty_rect, const wc_gpu_cursor_t *cursor) {
  if (!present_to_default_fb(gl, gpu_rendered, cpu_pixels, dirty_rect, cursor))
    return false;
  if (eglSwapBuffers(gl->display, gl->surface) != EGL_TRUE) {
    EGLint err = eglGetError();
    GL_LOG("eglSwapBuffers failed (0x%x)", err);
    if (err == EGL_CONTEXT_LOST)
      teardown_egl(gl);
    else
      d64_gl_detach(gl);
    return false;
  }
  return true;
}

#ifdef DIRECTOR64_GL_HEADLESS
bool d64_gl_present_readback(d64_gl_t *gl, bool gpu_rendered,
                             const uint32_t *cpu_pixels, const int *dirty_rect,
                             const wc_gpu_cursor_t *cursor, uint32_t *out_rgba) {
  if (!out_rgba ||
      !present_to_default_fb(gl, gpu_rendered, cpu_pixels, dirty_rect, cursor))
    return false;
  unsigned w = (unsigned)gl->surface_w, h = (unsigned)gl->surface_h;
  uint32_t *tmp = malloc((size_t)w * (size_t)h * sizeof(uint32_t));
  if (!tmp)
    return false;
  glPixelStorei(GL_PACK_ALIGNMENT, 4);
  glPixelStorei(GL_PACK_ROW_LENGTH, 0);
  glReadPixels(0, 0, (GLsizei)w, (GLsizei)h, GL_RGBA, GL_UNSIGNED_BYTE, tmp);
  for (unsigned y = 0; y < h; y++) {
    memcpy(out_rgba + (size_t)y * (size_t)w,
           tmp + (size_t)(h - 1u - y) * (size_t)w, (size_t)w * sizeof(uint32_t));
  }
  free(tmp);
  return true;
}
#endif
