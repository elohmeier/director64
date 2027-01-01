// Isolated Lingo unit probes against the production package loader and VM.
// The parent loads one verified game. Each case inherits the same empty
// Director and private globals. Host file, network and UI services are absent.
#define _POSIX_C_SOURCE 200809L
#include "package.h"

#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

static dg_package_t pkg;
static dg_runtime_t director;
static lv_runtime_t vm;
extern bool probe_set_clock(void);

static void fail(const char *reason) {
    fprintf(stderr, "handler-probe: %s\n", reason);
    exit(2);
}

// Match the player registry lookup without mounting host files or media.
static const dg_movie_t *registered(void *ctx, const char *stem, unsigned file) {
    (void)ctx;
    for (unsigned i = 0; i < pkg.movie_count; ++i) {
        const dg_movie_t *m = pkg.registry[i];
        const char *name = m->code->name;
        if (stem ? strlen(stem) == strcspn(name, ".") &&
                   !strncasecmp(name, stem, strlen(stem)) : file == m->id)
            return m;
    }
    return NULL;
}

static void load(const char *path, const char *digest) {
    uint8_t abi[DG_PACKAGE_ABI_BYTES];
    if (strlen(digest) != 2 * sizeof(abi)) fail("bad ABI length");
    for (size_t i = 0; i < sizeof(abi); ++i) {
        if (sscanf(digest + 2 * i, "%2hhx", &abi[i]) != 1) fail("bad ABI");
    }
    FILE *f = fopen(path, "rb");
    if (!f || fseek(f, 0, SEEK_END)) fail("cannot open package");
    long length = ftell(f);
    if (length <= 0 || fseek(f, 0, SEEK_SET)) fail("empty package");
    uint8_t *bytes = malloc((size_t)length);
    if (!bytes || fread(bytes, 1, (size_t)length, f) != (size_t)length) fail("short read");
    fclose(f);
    char error[256] = {0};
    if (!dg_package_load(&pkg, bytes, (size_t)length, abi, error, sizeof(error))) fail(error);
    free(bytes);
    lv_use_symbols(pkg.symbols);
    dg_init_profile(&director, &vm, pkg.profile, (dg_platform_t){0}, NULL,
                    pkg.globals, pkg.global_count, 42);
}

// A cast library needs a score as its host. Use the first score that
// references it, retaining all other casts attached to that score.
static const dg_movie_t *host(const dg_movie_t *owner) {
    if (owner->frame_count) return owner;
    for (unsigned i = 0; i < pkg.movie_count; ++i) {
        const dg_movie_t *m = pkg.registry[i];
        if (!m->frame_count) continue;
        for (unsigned j = 0; j < m->cast_count; ++j)
            if (m->casts[j].file == owner->id) return m;
    }
    return NULL;
}

// Prefer the first authored placement to an arbitrary sprite. Score channels
// 1..5 are reserved, channel 0 carries the frame script.
static unsigned placement(const dg_movie_t *m, const dg_movie_t *owner,
                          const lv_handler_t *h, unsigned *sprite) {
    if (strcmp(h->kind, "BehaviorScript")) return 1;
    unsigned cast = 0;
    while (cast < owner->cast_count && strcmp(owner->casts[cast].name, h->cast)) ++cast;
    uint32_t id = DG_ID(owner->id, cast + 1, h->member);
    for (unsigned f = 0; f < m->frame_count; ++f) {
        const dg_frame_t *frame = &m->frames[f];
        for (unsigned j = 0; j < frame->count; ++j) {
            const dg_delta_t *delta = &m->deltas[frame->first + j];
            unsigned ch = delta->channel;
            if (ch && ch < 6) continue;
            const dg_spec_t *v = &delta->value;
            bool found = v->script == id;
            for (unsigned k = 0; !found && k < v->behavior_count; ++k)
                found = v->behaviors[k].script == id;
            if (found) {
                *sprite = ch ? ch - 5 : 0;
                return f + 1;
            }
        }
    }
    return 1;
}

static bool enter(const dg_movie_t *owner, const lv_handler_t *h,
                  const char *mode, unsigned *sprite) {
    const dg_movie_t *m = host(owner);
    if (!m) {
        // An unreferenced external library has no score. Bind it as the
        // only code scope for a unit call, without inventing a host movie.
        director.movie = director.loaded[0] = owner;
        director.loaded_count = 1;
        vm.current = owner->code;
        return true;
    }
    const dg_movie_t *shared[LV_SHARED];
    unsigned count = 0;
    for (unsigned i = 0; i < m->cast_count; ++i) {
        for (unsigned j = 0; j < pkg.movie_count; ++j) {
            const dg_movie_t *cast = pkg.registry[j];
            if (cast == m || cast->id != m->casts[i].file) continue;
            unsigned n = 0;
            while (n < count && shared[n] != cast) ++n;
            if (n == count) {
                if (count == LV_SHARED) return false;
                shared[count++] = cast;
            }
        }
    }
    unsigned frame = (!strcmp(mode, "placement") || !strncmp(mode, "entry:", 6))
        ? placement(m, owner, h, sprite) : 1;
    if (*sprite >= DG_SPRITES || !dg_enter(&director, m, frame, shared, count)) return false;
    if (!strcmp(mode, "startup")) {
        dg_tick(&director, 0, 0, false, 50000);
        return !vm.failed && !vm.depth && !vm.script_error_count;
    }
    // dg_enter enqueues the movie lifecycle event. For an isolated unit
    // case the requested callback is the first event instead. Never clear
    // an error or interrupt a partially executed script.
    if (vm.depth == 1 && vm.frames[0].pc == vm.frames[0].handler->entry)
        vm.depth = 0;
    return !vm.failed && !vm.depth;
}

static lv_t argument(const char *s, const dg_movie_t *owner) {
    if (!s[0] || s[1] != ':') fail("bad argument");
    const char *v = s + 2;
    double a, b, c, d;
    switch (*s) {
    case 'n': return strpbrk(v, ".eE") ? lv_float(strtod(v, NULL)) : lv_num(strtod(v, NULL));
    case 'z': return 0;
    case 's': return lv_text(&vm, v, false);
    case 'y': return lv_symbol(&vm, v);
    case 'l': case 'p': return lv_list(&vm, 0, NULL, *s == 'p');
    case 'm': return lv_make(LV_MEMBER, DG_ID(owner->id, 1, atoi(v)));
    case 'c': return lv_make(LV_SPRITE, atoi(v));
    case 't':
        if (sscanf(v, "%lf,%lf", &a, &b) == 2) return lv_point(&vm, a, b);
        break;
    case 'r':
        if (sscanf(v, "%lf,%lf,%lf,%lf", &a, &b, &c, &d) == 4)
            return lv_rect(&vm, a, b, c, d);
        break;
    }
    fail("invalid argument type or coordinates");
    return 0;
}

static void report(const char *status, unsigned steps) {
    // Hex keeps string values and diagnostics (including control characters)
    // unambiguous. Never stringify a Lingo object: that may execute more code.
    const char *message = vm.error[0] ? vm.error : vm.last_script_error;
    unsigned type = lv_type(vm.result);
    printf("%s\t%u\t%u\t", status, steps, type);
    if (!strcmp(status, "returned")) {
        if (type == LV_NUMBER) printf("%.17g", lv_numeric(vm.result));
        if (type == LV_LIST || type == LV_PROPLIST) printf("%u", lv_count(&vm, vm.result));
        if (type == LV_STRING || type == LV_SYMBOL) {
            const char *s = lv_cstr(&vm, vm.result);
            for (; *s; ++s) printf("%02x", (unsigned char)*s);
        }
    }
    putchar('\t');
    for (; *message; ++message) printf("%02x", (unsigned char)*message);
    putchar('\n');
    fflush(stdout);
    _exit(0);
}

static void invoke(const dg_movie_t *owner, const lv_handler_t *h, bool receiver,
                   const char *mode, char **args, unsigned argc) {
    // Bound actual CPU consumption independently of parallel scheduling.
    struct rlimit cpu = {2, 3};
    if (setrlimit(RLIMIT_CPU, &cpu)) fail("cannot bound CPU time");
    alarm(15);
    unsigned sprite = 1;
    if (!strncmp(mode, "entry:", 6)) {
        const dg_movie_t *entry = registered(NULL, mode + 6, 0);
        director.platform.find_movie = registered;
        if (!entry || !enter(entry, h, "startup", &sprite) || director.quit)
            report("setup", 0);
    }
    if (!enter(owner, h, mode, &sprite)) report("setup", 0);
    lv_t values[LV_LOCALS];
    for (unsigned i = 0; i < argc; ++i) values[i] = argument(args[i], owner);
    const lv_movie_t *movie = owner->code;
    bool started;
    if (receiver) {
        lv_t script = vm.services.script(&vm, movie, h);
        lv_t me = 0;
        bool behavior = !strcmp(h->kind, "BehaviorScript");
        if (behavior) {
            director.current_event_sprite = (uint16_t)sprite;
            lv_t list = vm.roots[DG_BEHAVIOR_ROOT + sprite];
            if (lv_type(list) == LV_LIST) {
                for (unsigned i = 1; i <= lv_count(&vm, list); ++i) {
                    lv_t candidate = lv_at(&vm, list, i);
                    if (lv_type(candidate) == LV_INSTANCE &&
                        vm.objects[lv_id(candidate)].script == lv_id(script)) {
                        me = candidate;
                        break;
                    }
                }
            }
        }
        if (!me) {
            me = lv_instance(&vm, script);
            if (behavior) lv_set(&vm, NULL, "spritenum", me, lv_num(sprite));
        }
        started = lv_start_method(&vm, me, h->name, argc, values);
    } else if (lv_find(&vm, movie, h->name, h->member) == h) {
        started = lv_start(&vm, movie, h->name, h->member, argc, values);
    } else {
        started = lv_start_cast_args(&vm, movie, h->name, h->member, h->cast, argc, values);
    }
    if (!started || vm.failed || vm.depth != 1 || vm.frames[0].movie != movie ||
        vm.frames[0].handler != h || !h->code || !h->code_size) report("dispatch", 0);
    uint32_t before = vm.steps;
    unsigned errors = vm.script_error_count;
    lv_run(&vm, 50000);
    unsigned steps = vm.steps - before;
    if (!steps) report("no_step", 0);
    if (vm.failed || vm.script_error_count != errors)
        report(vm.script_error || vm.script_error_count != errors ? "script_error" : "error", steps);
    if (vm.aborted) report("aborted", steps);
    if (vm.depth) report(vm.yielded ? "yielded" : "budget", steps);
    report("returned", steps);
}

// Plain D6 dispatches exitFrame to score scripts, without behavior lists.
// Retain every reference in every delta, even on an inactive channel. Merge
// casts within a file to avoid excluding a possible match through an alias.
static void dispatch_profile(void) {
    bool plain = dg_p_d6_plain(&pkg.profile) && !pkg.profile.full_engine;
    for (unsigned i = 0; plain && i < pkg.movie_count; ++i) {
        const dg_movie_t *m = pkg.registry[i];
        for (unsigned j = 0; j < m->member_count; ++j)
            if (m->members[j].linked_movie || m->members[j].flash_version) plain = false;
    }
    puts(plain ? "plain" : dg_p_extended(&pkg.profile) ? "extended" : "other");
    for (unsigned i = 0; plain && i < pkg.movie_count; ++i) {
        const dg_movie_t *m = pkg.registry[i];
        for (unsigned j = 0; j < m->frame_count; ++j) {
            const dg_frame_t *frame = &m->frames[j];
            for (unsigned k = 0; k < frame->count; ++k) {
                uint32_t id = m->deltas[frame->first + k].value.script;
                if (id) printf("%u\t%u\n", DG_ID_FILE(id), id & 65535u);
            }
        }
    }
    puts("");
}

int main(int argc, char **argv) {
    bool inventory = argc == 4 && !strcmp(argv[3], "--inventory");
    bool dispatch = argc == 4 && !strcmp(argv[3], "--dispatch-inventory");
    if (argc != 3 && !inventory && !dispatch) fail("expected package and ABI");
    if (!probe_set_clock()) fail("cannot set replay date");
    load(argv[1], argv[2]);
    if (inventory || dispatch) {
        if (dispatch) dispatch_profile();
        for (unsigned i = 0; i < pkg.movie_count; ++i) {
            const lv_movie_t *code = pkg.registry[i]->code;
            for (unsigned j = 0; j < code->count; ++j) {
                const lv_handler_t *h = &code->handlers[j];
                if (lv_scan(code, h->name, h->member, h->cast) != h)
                    fail("ambiguous packaged handler");
                if (dispatch) printf("%u\t", pkg.registry[i]->id);
                printf("%s/%s/%u/%s/%s\n", code->name, h->cast, h->member, h->kind, h->name);
            }
        }
        dg_package_free(&pkg);
        return 0;
    }
    struct rlimit no_core = {0, 0};
    if (setrlimit(RLIMIT_CORE, &no_core)) fail("cannot disable core dumps");
    char *line = NULL;
    size_t size = 0;
    while (getline(&line, &size, stdin) >= 0) {
        char *fields[7 + LV_LOCALS], *save = NULL;
        unsigned n = 0;
        for (char *s = strtok_r(line, "\t\n", &save); s; s = strtok_r(NULL, "\t\n", &save)) {
            if (n == sizeof(fields)/sizeof(fields[0])) fail("too many arguments");
            fields[n++] = s;
        }
        if (n < 7 || (strcmp(fields[6], "first") && strcmp(fields[6], "placement") &&
                      strcmp(fields[6], "startup") && strncmp(fields[6], "entry:", 6)))
            fail("invalid row");
        const dg_movie_t *owner = NULL;
        for (unsigned i = 0; i < pkg.movie_count; ++i)
            if (!strcmp(fields[0], pkg.registry[i]->code->name)) owner = pkg.registry[i];
        const lv_handler_t *h = owner ? lv_scan(owner->code, fields[4], (unsigned)atoi(fields[2]), fields[1]) : NULL;
        if (!h || strcmp(h->kind, fields[3]) || strcmp(h->name, fields[4]) ||
            strcmp(h->cast, fields[1])) {
            puts("missing\t0\t0\t\t");
            continue;
        }
        fflush(stdout);
        pid_t pid = fork();
        if (pid == -1) fail("fork failed");
        if (!pid) invoke(owner, h, atoi(fields[5]) != 0, fields[6], fields + 7, n - 7);
        int status;
        while (waitpid(pid, &status, 0) < 0)
            if (errno != EINTR) fail("waitpid failed");
        if (WIFSIGNALED(status))
            printf("signal\t0\t0\t%d\t\n", WTERMSIG(status));
        else if (!WIFEXITED(status) || WEXITSTATUS(status)) fail("child failed");
    }
    if (ferror(stdin)) fail("input error");
    free(line);
    dg_package_free(&pkg);
    return 0;
}
