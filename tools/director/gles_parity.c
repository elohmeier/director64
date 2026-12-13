// Native headless Mesa OpenGL ES 3.0 vs CPU parity runner for any built game.
// Loads a built web site directory (game.d64p + assets/{images,streams,audio})
// directly with the real Android GLES3 compositor (gl_renderer.c) running on
// headless Mesa EGL and compares rendered frames pixel-for-pixel against a
// pure-CPU reference compositor driven by the exact same live engine state.
#define DIRECTOR64_GL_HEADLESS 1
#include "../../runtime/session/web_runtime.c"
#include "gl_renderer.h"
#include "json.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern uint32_t d64_unpack_asset(const uint8_t *data, uint32_t size,
                                 uint8_t *out, uint32_t cap);

typedef struct {
  const char *name;
  uint32_t offset;
  uint32_t length;
  uint32_t extra;
} host_pack_entry_t;

typedef struct {
  host_pack_entry_t *entries;
  unsigned count;
  char *names;
  uint8_t *blob;
  size_t blob_bytes;
} host_pack_t;

typedef struct {
  char site_dir[512];
  host_pack_t images;
  host_pack_t streams;
  host_pack_t audio;
} parity_host_t;

static int entry_cmp(const void *a, const void *b) {
  return strcmp(((const host_pack_entry_t *)a)->name,
                ((const host_pack_entry_t *)b)->name);
}

static uint8_t *slurp_file(const char *path, size_t *out_len) {
  FILE *f = fopen(path, "rb");
  if (!f)
    return NULL;
  uint8_t *buf = NULL;
  if (fseek(f, 0, SEEK_END) == 0) {
    long sz = ftell(f);
    if (sz >= 0 && fseek(f, 0, SEEK_SET) == 0) {
      buf = malloc((size_t)sz + 1u);
      if (buf) {
        if ((size_t)sz > 0 && fread(buf, 1, (size_t)sz, f) != (size_t)sz) {
          free(buf);
          buf = NULL;
        } else {
          buf[sz] = 0;
          if (out_len)
            *out_len = (size_t)sz;
        }
      }
    }
  }
  fclose(f);
  return buf;
}

static bool parse_uint32_tok(const json_t *j, unsigned tok, uint32_t *out) {
  if (!tok || tok >= j->count || j->tokens[tok].type != JSON_PRIMITIVE)
    return false;
  const json_token_t *t = &j->tokens[tok];
  if (t->start >= t->end)
    return false;
  uint64_t v = 0;
  for (size_t i = t->start; i < t->end; i++) {
    unsigned d = (unsigned char)j->text[i] - '0';
    if (d > 9u || (v = v * 10u + d) > UINT32_MAX)
      return false;
  }
  *out = (uint32_t)v;
  return true;
}

static bool host_pack_open(host_pack_t *pack, const char *site_dir,
                           const char *kind, bool load_blob) {
  memset(pack, 0, sizeof(*pack));
  char path[640];
  snprintf(path, sizeof(path), "%s/assets/%s.json", site_dir, kind);
  size_t json_len = 0;
  uint8_t *raw = slurp_file(path, &json_len);
  if (!raw)
    return false;

  json_t j;
  bool ok = json_parse(&j, (const char *)raw, json_len) &&
            j.count > 0 && j.tokens[0].type == JSON_OBJECT;
  unsigned obj = 0;
  if (ok) {
    unsigned entries_tok = json_get(&j, 0, "entries");
    if (entries_tok && j.tokens[entries_tok].type == JSON_OBJECT)
      obj = entries_tok;
  }
  if (ok) {
    unsigned end = json_next(&j, obj);
    unsigned pairs = j.tokens[obj].size / 2u;
    pack->entries = calloc(pairs ? pairs : 1u, sizeof(host_pack_entry_t));
    size_t name_bytes = 0;
    for (unsigned i = obj + 1u; i < end; i = json_next(&j, i + 1u))
      name_bytes += j.tokens[i].end - j.tokens[i].start + 1u;
    pack->names = malloc(name_bytes + 1u);
    ok = pack->entries && pack->names;
    char *dst = pack->names;
    for (unsigned i = obj + 1u; ok && i < end; i = json_next(&j, i + 1u)) {
      unsigned val = i + 1u;
      if (j.tokens[i].type != JSON_STRING || val >= end ||
          j.tokens[val].type != JSON_ARRAY ||
          j.tokens[val].size < 2u || j.tokens[val].size > 3u) {
        ok = false;
        break;
      }
      host_pack_entry_t *e = &pack->entries[pack->count++];
      size_t n = json_string(&j, i, dst, j.tokens[i].end - j.tokens[i].start + 1u);
      e->name = dst;
      dst += n + 1u;
      ok = parse_uint32_tok(&j, json_item(&j, val, 0), &e->offset) &&
           parse_uint32_tok(&j, json_item(&j, val, 1), &e->length) &&
           (j.tokens[val].size == 2u ||
            parse_uint32_tok(&j, json_item(&j, val, 2), &e->extra));
    }
  }
  json_free(&j);
  free(raw);
  if (!ok)
    return false;
  qsort(pack->entries, pack->count, sizeof(host_pack_entry_t), entry_cmp);
  if (load_blob) {
    snprintf(path, sizeof(path), "%s/assets/%s.bin", site_dir, kind);
    pack->blob = slurp_file(path, &pack->blob_bytes);
    if (!pack->blob)
      return false;
  }
  return true;
}

static void host_pack_close(host_pack_t *pack) {
  free(pack->entries);
  free(pack->names);
  free(pack->blob);
  memset(pack, 0, sizeof(*pack));
}

static const host_pack_entry_t *host_pack_find(const host_pack_t *pack,
                                               const char *name) {
  if (!name || !pack->count)
    return NULL;
  host_pack_entry_t key = {.name = name};
  return bsearch(&key, pack->entries, pack->count, sizeof(host_pack_entry_t),
                 entry_cmp);
}

static const uint8_t *parity_asset_view(void *ctx, const char *name,
                                        uint32_t *length) {
  const parity_host_t *h = (const parity_host_t *)ctx;
  const host_pack_entry_t *e = host_pack_find(&h->images, name);
  if (!e || !h->images.blob || e->offset + e->length > h->images.blob_bytes)
    return NULL;
  const uint8_t *data = h->images.blob + e->offset;
  if (e->length >= 8u && !memcmp(data, "D64Z", 4))
    return NULL;
  if (length)
    *length = e->length;
  return data;
}

static uint32_t parity_asset_read(void *ctx, const char *name, uint8_t *out,
                                  uint32_t cap) {
  const parity_host_t *h = (const parity_host_t *)ctx;
  const host_pack_entry_t *e = host_pack_find(&h->images, name);
  if (!e || !h->images.blob || e->offset + e->length > h->images.blob_bytes)
    return 0;
  const uint8_t *data = h->images.blob + e->offset;
  if (e->length < 8u || memcmp(data, "D64Z", 4)) {
    if (out && cap >= e->length)
      memcpy(out, data, e->length);
    return e->length;
  }
  uint32_t length = (uint32_t)data[4] << 24 | (uint32_t)data[5] << 16 |
                    (uint32_t)data[6] << 8 | data[7];
  if (!out)
    return length;
  return d64_unpack_asset(data, e->length, out, cap);
}

static uint32_t parity_stream(void *ctx, unsigned channel, const char *name) {
  (void)channel;
  if (!name)
    return 0;
  const parity_host_t *h = (const parity_host_t *)ctx;
  const host_pack_entry_t *e = host_pack_find(&h->streams, name);
  if (!e)
    e = host_pack_find(&h->audio, name);
  if (!e)
    return 0;
  // Match probe.mjs's nominal 1-second stream length so authored journeys replay identically.
  return 1000u;
}

static bool parity_text(void *ctx, const char *utf8, int width, int height,
                        const wc_text_style_t *style, uint8_t *cov) {
  (void)ctx;
  if (!cov || width <= 0 || height <= 0)
    return false;
  memset(cov, 0, (size_t)width * (size_t)height);
  if (!utf8)
    return true;
  int adv = (style && style->size > 4) ? (int)(style->size * 3u / 5u) : 8;
  int lh = (style && style->line_height > 4) ? (int)style->line_height : (adv + 4);
  if (adv < 4) adv = 4;
  if (lh < 6) lh = 6;
  int cx = 1, cy = 1;
  for (const unsigned char *p = (const unsigned char *)utf8; *p; p++) {
    if (*p == '\r' || *p == '\n') {
      cx = 1;
      cy += lh;
      continue;
    }
    if (*p > 32) {
      int gw = adv - 1;
      int gh = lh - 2;
      if (cx + gw > width) {
        cx = 1;
        cy += lh;
      }
      if (cy >= height)
        break;
      unsigned hval = (unsigned)(*p) * 2654435761u;
      for (int gy = 0; gy < gh && cy + gy < height; gy++) {
        for (int gx = 0; gx < gw && cx + gx < width; gx++) {
          bool edge = gx == 0 || gy == 0 || gx + 1 == gw || gy + 1 == gh;
          bool bit = ((hval >> ((unsigned)(gx + gy * 3) & 31u)) & 1u) != 0u;
          if (edge || bit) {
            cov[(size_t)(cy + gy) * (size_t)width + (size_t)(cx + gx)] =
                edge ? 180u : 255u;
          }
        }
      }
    }
    cx += adv;
  }
  return true;
}

static int parity_layout(void *ctx, const char *utf8, int width, int height,
                         const wc_text_style_t *style, int16_t *boxes, int max_chars) {
  (void)ctx;
  (void)height;
  if (!utf8 || !boxes || max_chars <= 0)
    return 0;
  int adv = (style && style->size > 4) ? (int)(style->size * 3u / 5u) : 8;
  int lh = (style && style->line_height > 4) ? (int)style->line_height : (adv + 4);
  if (adv < 4) adv = 4;
  if (lh < 6) lh = 6;
  int cx = 1, cy = 1, count = 0;
  for (const unsigned char *p = (const unsigned char *)utf8; *p && count < max_chars; p++) {
    if (*p == '\r' || *p == '\n') {
      boxes[count * 4 + 0] = (int16_t)cx;
      boxes[count * 4 + 1] = (int16_t)cy;
      boxes[count * 4 + 2] = (int16_t)(cx + 2);
      boxes[count * 4 + 3] = (int16_t)(cy + lh);
      cx = 1;
      cy += lh;
      count++;
      continue;
    }
    if (cx + adv > width && width > adv) {
      cx = 1;
      cy += lh;
    }
    boxes[count * 4 + 0] = (int16_t)cx;
    boxes[count * 4 + 1] = (int16_t)cy;
    boxes[count * 4 + 2] = (int16_t)(cx + adv);
    boxes[count * 4 + 3] = (int16_t)(cy + lh);
    cx += adv;
    count++;
  }
  return count;
}

static bool parity_rich_text(void *ctx, const char *utf8, int width, int height,
                             const dg_text_format_t *formats, unsigned count,
                             uint32_t *rgba) {
  (void)ctx;
  if (!rgba || width <= 0 || height <= 0)
    return false;
  memset(rgba, 0, (size_t)width * (size_t)height * sizeof(uint32_t));
  if (!utf8)
    return true;
  uint32_t rgb = (formats && count > 0) ? formats[0].rgb : 0x000000u;
  uint8_t r = (uint8_t)((rgb >> 16) & 255u);
  uint8_t g = (uint8_t)((rgb >> 8) & 255u);
  uint8_t b = (uint8_t)(rgb & 255u);
  wc_text_style_t st = {
      .size = (formats && count > 0 && formats[0].size) ? formats[0].size : 12u,
      .line_height = (formats && count > 0 && formats[0].line_height > 0)
                         ? (uint16_t)formats[0].line_height
                         : 14u,
  };
  uint8_t *cov = malloc((size_t)width * (size_t)height);
  if (!cov)
    return false;
  bool ok = parity_text(ctx, utf8, width, height, &st, cov);
  if (ok) {
    for (size_t i = 0; i < (size_t)width * (size_t)height; i++) {
      uint8_t a = cov[i];
      rgba[i] = a ? ((uint32_t)r | ((uint32_t)g << 8) | ((uint32_t)b << 16) |
                     ((uint32_t)a << 24))
                  : 0u;
    }
  }
  free(cov);
  return ok;
}

static int parity_rich_layout(void *ctx, const char *utf8, int width, int height,
                              const dg_text_format_t *formats, unsigned count,
                              int16_t *boxes, int max_chars) {
  wc_text_style_t st = {
      .size = (formats && count > 0 && formats[0].size) ? formats[0].size : 12u,
      .line_height = (formats && count > 0 && formats[0].line_height > 0)
                         ? (uint16_t)formats[0].line_height
                         : 14u,
  };
  return parity_layout(ctx, utf8, width, height, &st, boxes, max_chars);
}

static int32_t parity_data(void *ctx, const char *name, uint8_t *out,
                           uint32_t cap) {
  const parity_host_t *h = (const parity_host_t *)ctx;
  if (!name)
    return -1;
  char path[640];
  snprintf(path, sizeof(path), "%s/assets/data/%s", h->site_dir, name);
  size_t len = 0;
  uint8_t *raw = slurp_file(path, &len);
  if (!raw)
    return -1;
  if (out && cap >= len)
    memcpy(out, raw, len);
  free(raw);
  return (int32_t)len;
}

static void parity_trace(void *ctx, const char *text) {
  (void)ctx;
  if (text)
    fprintf(stderr, "NATIVE_TRACE %s\n", text);
}

typedef struct {
  unsigned mismatched;
  unsigned max_diff;
  int min_x, min_y, max_x, max_y;
  unsigned first_x, first_y;
  uint32_t first_cpu, first_gpu;
} diff_stats_t;

static diff_stats_t compare_rgba(const uint32_t *cpu, const uint32_t *gpu,
                                 unsigned w, unsigned h, unsigned tol) {
  diff_stats_t s = {.min_x = (int)w, .min_y = (int)h, .max_x = -1, .max_y = -1};
  for (unsigned y = 0; y < h; y++) {
    for (unsigned x = 0; x < w; x++) {
      uint32_t cp = cpu[(size_t)y * w + x];
      uint32_t gp = gpu[(size_t)y * w + x];
      unsigned dr = (unsigned)abs((int)(cp & 255u) - (int)(gp & 255u));
      unsigned dg = (unsigned)abs((int)((cp >> 8) & 255u) - (int)((gp >> 8) & 255u));
      unsigned db = (unsigned)abs((int)((cp >> 16) & 255u) - (int)((gp >> 16) & 255u));
      unsigned mx = dr > dg ? dr : dg;
      if (db > mx)
        mx = db;
      if (mx > s.max_diff)
        s.max_diff = mx;
      if (mx > tol) {
        if (!s.mismatched) {
          s.first_x = x;
          s.first_y = y;
          s.first_cpu = cp;
          s.first_gpu = gp;
        }
        if ((int)x < s.min_x) s.min_x = (int)x;
        if ((int)y < s.min_y) s.min_y = (int)y;
        if ((int)x > s.max_x) s.max_x = (int)x;
        if ((int)y > s.max_y) s.max_y = (int)y;
        s.mismatched++;
      }
    }
  }
  if (!s.mismatched)
    s.min_x = s.min_y = s.max_x = s.max_y = 0;
  else {
    s.max_x++;
    s.max_y++;
  }
  return s;
}

static void write_rgba_file(const char *path, const uint32_t *pixels,
                            unsigned w, unsigned h) {
  FILE *f = fopen(path, "wb");
  if (!f)
    return;
  fwrite(pixels, sizeof(uint32_t), (size_t)w * (size_t)h, f);
  fclose(f);
}

int main(int argc, char **argv) {
  if (argc < 2) {
    fprintf(stderr, "usage: gles_parity <web_site_dir> [seed]\n");
    return 2;
  }
  const char *site_dir = argv[1];
  unsigned boot_seed = argc >= 3 ? (unsigned)strtoul(argv[2], NULL, 10) : 1u;

  static parity_host_t ph;
  memset(&ph, 0, sizeof(ph));
  snprintf(ph.site_dir, sizeof(ph.site_dir), "%s", site_dir);
  if (!host_pack_open(&ph.images, site_dir, "images", true)) {
    fprintf(stderr, "failed to load %s/assets/images.{json,bin}\n", site_dir);
    return 1;
  }
  host_pack_open(&ph.streams, site_dir, "streams", false);
  host_pack_open(&ph.audio, site_dir, "audio", false);

  char pkg_path[640];
  snprintf(pkg_path, sizeof(pkg_path), "%s/game.d64p", site_dir);
  size_t pkg_len = 0;
  uint8_t *pkg_data = slurp_file(pkg_path, &pkg_len);
  if (!pkg_data) {
    fprintf(stderr, "failed to read %s\n", pkg_path);
    return 1;
  }
  if (!d64_load_package(pkg_data, pkg_len)) {
    fprintf(stderr, "d64_load_package failed: %s\n", d64_package_error());
    free(pkg_data);
    return 1;
  }

  web_runtime_host((web_host_t){
      .asset = parity_asset_read,
      .asset_view = parity_asset_view,
      .text = parity_text,
      .layout = parity_layout,
      .rich_text = parity_rich_text,
      .rich_layout = parity_rich_layout,
      .stream = parity_stream,
      .data = parity_data,
      .trace = parity_trace,
      .ctx = &ph,
  });

  unsigned sw = stage_width(), sh = stage_height();
  d64_gl_t *gl = d64_gl_create(64u * 1024u * 1024u);
  if (!gl || !d64_gl_prepare_headless(gl, sw, sh)) {
    fprintf(stderr, "headless Mesa EGL/GLES3 init failed\n");
    free(pkg_data);
    return 1;
  }
  d64_set_gpu(d64_gl_gpu(gl));
  d64_probe_render(1);

  const char *boot_out = d64_boot_rpc(boot_seed);
  static wc_t cpu_ref;
  wc_init_stage(&cpu_ref, compositor.host, (size_t)WEB_IMAGE_BUDGET, sw, sh);

  uint32_t *gpu_scene = malloc((size_t)sw * (size_t)sh * sizeof(uint32_t));
  uint32_t *gpu_present = malloc((size_t)sw * (size_t)sh * sizeof(uint32_t));
  if (!gpu_scene || !gpu_present) {
    fprintf(stderr, "out of memory\n");
    return 1;
  }

  fputs(boot_out, stdout);
  fflush(stdout);

  char line[1024];
  while (fgets(line, sizeof(line), stdin)) {
    size_t n = strlen(line);
    while (n && (line[n - 1] == '\n' || line[n - 1] == '\r'))
      line[--n] = 0;
    if (!n)
      continue;
    if (!strcmp(line, "quit"))
      break;
    if (!strncmp(line, "parity", 6) && (line[6] == 0 || line[6] == ' ')) {
      unsigned tol = 1u;
      int px = 0, py = 0, shown = 0;
      char out_prefix[512] = {0};
      sscanf(line + 6, "%u %d %d %d %511s", &tol, &px, &py, &shown, out_prefix);

      bool modern = dg_p_modern(&director.profile);
      bool hold_prepare = modern && director.phase == 0 && compositor.drawn &&
          compositor.owner == &director && !director.transition_active &&
          !director.values->failed &&
          (director.transition_pending || director.event_cursor > 0 ||
           director.values->depth > 0);
      if (hold_prepare || director.transition_active) {
        // compositor renders every tick during step while cpu_ref only renders
        // on parity commands; when holding a previous frame or mid-transition,
        // cpu_ref's cached previous scene would be from an earlier parity point.
        printf("{\"movie\":\"%s\",\"frame\":%u,\"tick\":%u,\"gpu_rendered\":%s,"
               "\"skipped_reason\":\"%s\","
               "\"scene_mismatched\":0,\"scene_max_diff\":0,"
               "\"scene_rect\":[0,0,0,0],"
               "\"first_xy\":[0,0],\"first_cpu\":\"0x00000000\",\"first_gpu\":\"0x00000000\","
               "\"present_mismatched\":0,\"present_max_diff\":0}\n",
               d64_movie(), d64_frame(), d64_ticks(),
               wc_gpu_rendered(&compositor) ? "true" : "false",
               director.transition_active ? "transition_active" : "hold_prepare");
        fflush(stdout);
        continue;
      }

      wc_render(&compositor, &director, px, py, shown != 0, 0);
      wc_render(&cpu_ref, &director, px, py, shown != 0, 0);
      bool gpu_ren = wc_gpu_rendered(&compositor);
      wc_gpu_t g = d64_gl_gpu(gl);
      if (gpu_ren) {
        g.readback_rect(g.ctx, gpu_scene, sw, 0, 0, (int)sw, (int)sh);
      } else {
        memcpy(gpu_scene, compositor.scene, (size_t)sw * (size_t)sh * sizeof(uint32_t));
      }
      const wc_gpu_cursor_t *cur =
          (shown && compositor.gpu_cursor.active) ? &compositor.gpu_cursor : NULL;
      d64_gl_present_readback(gl, gpu_ren, compositor.pixels, NULL, cur, gpu_present);

      diff_stats_t sd = compare_rgba(cpu_ref.scene, gpu_scene, sw, sh, tol);
      diff_stats_t pd = compare_rgba(cpu_ref.pixels, gpu_present, sw, sh, tol);
      if (out_prefix[0] && (sd.mismatched || pd.mismatched)) {
        char pbuf[600];
        snprintf(pbuf, sizeof(pbuf), "%s_cpu.rgba", out_prefix);
        write_rgba_file(pbuf, sd.mismatched ? cpu_ref.scene : cpu_ref.pixels, sw, sh);
        snprintf(pbuf, sizeof(pbuf), "%s_gpu.rgba", out_prefix);
        write_rgba_file(pbuf, sd.mismatched ? gpu_scene : gpu_present, sw, sh);
      }
      printf("{\"movie\":\"%s\",\"frame\":%u,\"tick\":%u,\"gpu_rendered\":%s,"
             "\"scene_mismatched\":%u,\"scene_max_diff\":%u,"
             "\"scene_rect\":[%d,%d,%d,%d],"
             "\"first_xy\":[%u,%u],\"first_cpu\":\"0x%08x\",\"first_gpu\":\"0x%08x\","
             "\"present_mismatched\":%u,\"present_max_diff\":%u}\n",
             d64_movie(), d64_frame(), d64_ticks(),
             gpu_ren ? "true" : "false",
             sd.mismatched, sd.max_diff,
             sd.min_x, sd.min_y, sd.max_x, sd.max_y,
             sd.first_x, sd.first_y, sd.first_cpu, sd.first_gpu,
             pd.mismatched, pd.max_diff);
      fflush(stdout);
      continue;
    }
    const char *resp = d64_rpc(line);
    if (!resp) {
      printf("{\"error\":\"unknown command\"}\n");
    } else {
      fputs(resp, stdout);
    }
    fflush(stdout);
  }

  free(gpu_scene);
  free(gpu_present);
  wc_release(&cpu_ref);
  d64_shutdown();
  d64_gl_destroy(gl);
  host_pack_close(&ph.images);
  host_pack_close(&ph.streams);
  host_pack_close(&ph.audio);
  free(pkg_data);
  return 0;
}
