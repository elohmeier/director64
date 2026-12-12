// Execute a compiled synthetic Lingo oracle package against the unified
// Director runtime and export the FileIO result written by the probe.
//
// Usage: oracle_runner <package.d64p> <result_filename> <output_path>

#include "director.h"
#include "lingo_runtime.h"
#include "package.h"
#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define VFS_SLOTS 16
#define VFS_NAME_LEN 128

typedef struct {
  bool used;
  char name[VFS_NAME_LEN];
  char *data;
  unsigned length;
} vfs_file_t;

typedef struct {
  vfs_file_t files[VFS_SLOTS];
  bool channel_busy[8];
  char channel_stream[8][VFS_NAME_LEN];
} oracle_ctx_t;

static const char *base_name(const char *path) {
  if (!path)
    return "";
  const char *last = path;
  for (const char *p = path; *p; p++)
    if (*p == '\\' || *p == '/' || *p == ':')
      last = p + 1;
  return last;
}

static bool name_eq(const char *a, const char *b) {
  while (*a && *b) {
    if (tolower((unsigned char)*a) != tolower((unsigned char)*b))
      return false;
    a++;
    b++;
  }
  return *a == 0 && *b == 0;
}

static vfs_file_t *vfs_find(oracle_ctx_t *ctx, const char *name) {
  const char *key = base_name(name);
  for (unsigned i = 0; i < VFS_SLOTS; i++)
    if (ctx->files[i].used && name_eq(ctx->files[i].name, key))
      return &ctx->files[i];
  return NULL;
}

static bool vfs_write(void *raw, const char *name, const char *data, unsigned len) {
  oracle_ctx_t *ctx = (oracle_ctx_t *)raw;
  const char *key = base_name(name);
  if (!*key || strlen(key) >= VFS_NAME_LEN)
    return false;
  vfs_file_t *slot = vfs_find(ctx, key);
  if (!slot) {
    for (unsigned i = 0; i < VFS_SLOTS; i++)
      if (!ctx->files[i].used) {
        slot = &ctx->files[i];
        slot->used = true;
        snprintf(slot->name, sizeof(slot->name), "%s", key);
        break;
      }
  }
  if (!slot)
    return false;
  char *copy = len ? (char *)malloc(len) : NULL;
  if (len && !copy)
    return false;
  if (len)
    memcpy(copy, data, len);
  free(slot->data);
  slot->data = copy;
  slot->length = len;
  return true;
}

static bool vfs_read(void *raw, const char *name, char *out, unsigned cap, unsigned *len) {
  oracle_ctx_t *ctx = (oracle_ctx_t *)raw;
  vfs_file_t *slot = vfs_find(ctx, name);
  if (!slot)
    return false;
  unsigned n = slot->length < cap ? slot->length : cap;
  if (n && slot->data)
    memcpy(out, slot->data, n);
  if (len)
    *len = n;
  return true;
}

static bool vfs_exists(void *raw, const char *name) {
  return vfs_find((oracle_ctx_t *)raw, name) != NULL;
}

static bool vfs_remove(void *raw, const char *name) {
  vfs_file_t *slot = vfs_find((oracle_ctx_t *)raw, name);
  if (!slot)
    return false;
  free(slot->data);
  memset(slot, 0, sizeof(*slot));
  return true;
}

static bool oracle_sound_busy(void *raw, unsigned channel) {
  oracle_ctx_t *ctx = (oracle_ctx_t *)raw;
  return channel >= 1 && channel <= 8 ? ctx->channel_busy[channel - 1] : false;
}

static void oracle_sound(void *raw, unsigned channel, const dg_member_t *member) {
  oracle_ctx_t *ctx = (oracle_ctx_t *)raw;
  if (channel >= 1 && channel <= 8)
    ctx->channel_busy[channel - 1] = member != NULL;
}

static void oracle_play_file(void *raw, unsigned channel, const char *stream) {
  oracle_ctx_t *ctx = (oracle_ctx_t *)raw;
  if (channel < 1 || channel > 8)
    return;
  if (!stream || !*stream) {
    ctx->channel_busy[channel - 1] = false;
    ctx->channel_stream[channel - 1][0] = 0;
    return;
  }
  ctx->channel_busy[channel - 1] = true;
  snprintf(ctx->channel_stream[channel - 1], sizeof(ctx->channel_stream[channel - 1]), "%s", stream);
}

static const char *oracle_stream_name(void *raw, const char *path) {
  oracle_ctx_t *ctx = (oracle_ctx_t *)raw;
  vfs_file_t *slot = vfs_find(ctx, path);
  return slot ? slot->name : NULL;
}

static void oracle_free(oracle_ctx_t *ctx) {
  for (unsigned i = 0; i < VFS_SLOTS; i++)
    free(ctx->files[i].data);
}

int main(int argc, char **argv) {
  if (argc != 4) {
    fprintf(stderr, "usage: %s <package.d64p> <result_filename> <output_path>\n", argv[0]);
    return 2;
  }
  FILE *pkg_file = fopen(argv[1], "rb");
  if (!pkg_file || fseek(pkg_file, 0, SEEK_END) != 0) {
    fprintf(stderr, "cannot open package: %s\n", argv[1]);
    return 2;
  }
  long length = ftell(pkg_file);
  if (length <= 32 || fseek(pkg_file, 0, SEEK_SET) != 0) {
    fprintf(stderr, "invalid package length\n");
    fclose(pkg_file);
    return 2;
  }
  uint8_t *bytes = (uint8_t *)malloc((size_t)length);
  if (!bytes || fread(bytes, 1, (size_t)length, pkg_file) != (size_t)length) {
    fprintf(stderr, "failed to read package\n");
    free(bytes);
    fclose(pkg_file);
    return 2;
  }
  fclose(pkg_file);

  static dg_package_t package;
  char error[256];
  if (!dg_package_load(&package, bytes, (size_t)length, bytes + 12, error, sizeof(error))) {
    fprintf(stderr, "package load failed: %s\n", error);
    free(bytes);
    return 1;
  }
  lv_use_symbols(package.symbols);

  static dg_runtime_t director;
  static lv_runtime_t values;
  oracle_ctx_t ctx;
  memset(&ctx, 0, sizeof(ctx));
  dg_platform_t platform = {
      .read_file = vfs_read,
      .write_file = vfs_write,
      .file_exists = vfs_exists,
      .remove_file = vfs_remove,
      .sound_busy = oracle_sound_busy,
      .sound = oracle_sound,
      .play_file = oracle_play_file,
      .stream_name = oracle_stream_name,
  };
  dg_init_profile(&director, &values, package.profile, platform, &ctx, package.globals,
                  package.global_count, 1);
  if (!dg_enter(&director, package.registry[0], 1, NULL, 0)) {
    fprintf(stderr, "dg_enter failed: %s\n", values.error[0] ? values.error : "unknown");
    oracle_free(&ctx);
    free(bytes);
    return 1;
  }
  const lv_movie_t *code = package.registry[0]->code;
  bool started = lv_start(&values, code, "startup", 0, 0, NULL);
  if (!started)
    started = lv_start(&values, code, "startmovie", 0, 0, NULL);
  if (!started) {
    fprintf(stderr, "probe has no startup or startmovie handler\n");
    oracle_free(&ctx);
    free(bytes);
    return 1;
  }
  for (unsigned tick = 0; tick < 10000; tick++) {
    if (!dg_tick(&director, 0, 0, false, 1000000)) {
      fprintf(stderr, "runtime error: %s\n", values.error[0] ? values.error : "tick failed");
      oracle_free(&ctx);
      free(bytes);
      return 1;
    }
    if (values.failed) {
      fprintf(stderr, "lingo error: %s\n", values.error);
      oracle_free(&ctx);
      free(bytes);
      return 1;
    }
    if (!values.depth && !values.yielded)
      break;
  }
  if (values.depth) {
    fprintf(stderr, "probe did not finish within tick budget\n");
    oracle_free(&ctx);
    free(bytes);
    return 1;
  }
  vfs_file_t *result = vfs_find(&ctx, argv[2]);
  if (!result) {
    fprintf(stderr, "probe did not write result file: %s\n", argv[2]);
    oracle_free(&ctx);
    free(bytes);
    return 2;
  }
  FILE *out = fopen(argv[3], "wb");
  if (!out) {
    fprintf(stderr, "cannot open output file: %s\n", argv[3]);
    oracle_free(&ctx);
    free(bytes);
    return 2;
  }
  if (result->length && fwrite(result->data, 1, result->length, out) != result->length) {
    fprintf(stderr, "failed writing output\n");
    fclose(out);
    oracle_free(&ctx);
    free(bytes);
    return 2;
  }
  fclose(out);
  oracle_free(&ctx);
  free(bytes);
  return 0;
}
