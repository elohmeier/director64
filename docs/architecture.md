# Architecture

Director64 converts a Director game from its original disc into a game
package plus asset packs, and plays that package on one C runtime. The
runtime runs on Android TV ([android.md](android.md)), the product, and in a
standalone per-game web app ([web.md](web.md)).

| Directory | Responsibility |
| --- | --- |
| `src/director64/` | CLI, game manifests, disc extraction, conversion (`convert.py`), shared C build metadata (`runtime_build.py`), platform builds (`android.py`, `web.py`), plus `repair/` and `validate/` subpackages |
| `compiler/` | The Rust converter `director64-aot`: ISO/ZIP reading, analysis and source audit, score recovery, media conversion, the Lingo compiler, the package writer, per-port corrections (`ports.rs`) |
| `tools/director/` | ProjectorRays dump driver (Node) and the package validator |
| `tools/convert/` | Host tools the converter builds: the WebP packer and the font measurer |
| `runtime/lingo/` | Values, heap, bytecode VM; `family.h` names each Director family's capabilities |
| `runtime/director/` | Score, sprites, events, and services (`director.c`), Lingo property/command bridge (`properties.c`), Director version extensions (`d5.c`, `d6.c`, `d10.c`), transitions and SWA audio (`media.c`), text/fields/buttons (`text_fields.c`), film-loop children (`film_children.c`), linked movies and MIAWs (`linked_windows.c`), imaging (`imaging.c`), user files (`user_files.c`), and shapes (`shape.c`) |
| `runtime/flash/` | Embedded Flash runtime (`flash_runtime.c`), AVM1 VM and natives (`avm1.c`, `avm1_native.c`), Lingo/AVM1 bridge (`flash_bridge.c`), Flash rendering and audio |
| `runtime/interaction/` | One logical controller and pointer |
| `runtime/storage/saves.c` | The game's files and save image, configured by `[player]` |
| `runtime/package/` | Package loader ([package-format.md](package-format.md)) and packed asset decompression |
| `runtime/compositor/` | Software compositor (`compositor.c`), image/Mask9/plane cache (`compositor_images.c`), text/rich-text/native buttons (`compositor_text.c`), cursor resources (`compositor_cursor.c`), and lossless WebP image decoding |
| `runtime/session/` | Platform-neutral engine session, audio/video/keyboard adapters, and JSON probe protocol |
| `platforms/web/` | Thin Emscripten glue (`web_main.c`, `library.js`), the web page (`site/`), and the Node probe (`node/`) |
| `platforms/android/` | Android host (`jni/`), activity and controllers (`java/`) |
| `games/<slug>/` | `game.toml`, source policy, journeys, tests |

## Conversion

`director64 convert`, `android build` and `web` all convert the same way
(`src/director64/convert.py`) into `build/<slug>/<source>/converted/`:

1. The disc image (cooked ISO, raw 2352-byte rip, or ZIP) is verified
   against its SHA-256 and extracted; the policy's system fonts are
   installed beside it.
2. ProjectorRays parses each Director file into a dump
   (`tools/director/dump.mjs` under Node).
3. `director64-aot` runs every later stage: analysis and source audit,
   score recovery, conversion of bitmaps, sounds, film loops, Flash, shapes,
   text and fonts (including embedded PFR1 fonts), the port's `[convert]`
   corrections, the Lingo compiler and packaging into `game.d64p`.
4. The driver packs assets: images as lossless WebP where smaller
   (`tools/convert/webp_tool.c`, vendored libwebp), every PCM sound as
   Ogg Opus and video as VP9 (FFmpeg). Already compressed MP3 streams retain
   their encoding. Images that compress better with deflate keep that form
   in both APKs and web builds. `tools/convert/font_metrics.c`
   (vendored FreeType) measures fonts where a port needs it.
5. The C package loader validates the package against the runtime ABI.

Opus uses 64 kbit/s VBR for mono and 96 kbit/s VBR for stereo. Converter tags
retain the original sample rate and frame count; players preserve authored
loop and Flash sample bounds when decoding. Short one-shot member cues start
from their beginning after first-use decoding, so codec startup cannot consume
the whole effect. Decoded sounds are cached within each player's memory budget.

Host tools build on first use under `build/tools/`. A conversion is reused
while the converter, runtime ABI, source image and game profile match;
`--force` (or `--reconvert` on `android build`/`web`) converts again.
Recovered Lingo, score records and the source audit stay under
`build/<slug>/<source>/conversion/analysis/`.

### Media repairs

A few discs carry damaged MPEG data that strict decoding rejects. Such an
edition lists a `[[sources.repairs]]` image in `game.toml` with a recipe in
`games/<slug>/host/media-repair.json`. `director64 repair-media --game <slug>
[--replacement FILE]` verifies the original image, applies the recipe's
same-length file changes (a file replaced from an independently recovered
copy, matched by SHA-256, or damaged pictures held and audio silenced), and
writes a separately pinned image plus receipt under `media/`. The original
is never modified; once present, the repaired image is selected
automatically. Reconstructed content is not original content.

## Runtime

Android and the web compile the same unified C runtime: the engine,
`runtime/session/` (`web_runtime.c`, `session_input.c`, `printing.c`), and the
software compositor (`runtime/compositor/`). The runtime only loads game
packages and per-game declarative `game_profile.h` settings; no game-specific C
code is compiled or generated. The score runs on a 60 Hz service clock (at
most four ticks per pass, twelve ticks of backlog) and presents a 640×480 stage,
or an 800×600 stage unscaled.

Profiles (`runtime/lingo/family.h`, `dg_profile_t`): D5, D6, extended D6, D7,
D8, D8.5 (`director_version = 850`), and D10. The D64P v10 package header
declares the Director version and engine profile at load time, and the runtime
dispatches version-specific behavior through `dg_p_*` predicates rather than
compile-time `#if` matrices. Handlers compile to resumable bytecode
(`runtime/lingo/lingo_bytecode.h`) bound to the runtime by an ABI digest over
`names.txt` and `lingo_bytecode.h`.

Script errors (type errors, missing handlers, bounds, division by zero)
reproduce the projector's alert-and-continue: the Lingo call is discarded,
the message is recorded (`script_errors`/`last_script_error` in the probe
state) and the score keeps running. Integrity failures halt.

The runtime has one logical controller and one pointer. Mouse, touch and
controller input all drive Director's single mouse. There are no player slots,
colored secondary cursors or ownership handoffs. Recorded `pad ticks x y buttons`
and `step ticks x y buttons` commands retain their single-player shape.

### Saves and files

`runtime/storage/saves.c` gives the game's Lingo its files: the saves it may
write and the read-only files an installed game would find beside it. Saves
live in one save image of two generations (64 KiB each by default); each generation is
a `D64S` header (version, generation, size, CRC-32, entry count) and named
entries, and a commit writes the slot not in use, so a failed write keeps
the previous generation. The host stores the whole image after every
commit. `player.save_slot_bytes` selects a larger generation for bitmap-cast
activities: Löwenzahn 6, 7 and Advent use 16 MiB per generation. The hosts
migrate CRC-valid legacy 128 KiB preference images without changing file bytes,
and replace the durable image only after the migrated game boots. Rename and
delete use the same generation commit; registered virtual names never resolve
to arbitrary host paths.

## `game.toml`

Top level: `schema_version`, `slug`, `title`, `status` (`supported`,
`experimental`, `catalogued`), `default_source`, and `[[sources]]` (`id` =
`sha256-` plus the first 12 hex digits, `file`, `sha256`, `bytes`, `kind` =
`iso9660` or `zip`, optional `[[sources.alternates]]` and
`[[sources.repairs]]` with `recipe`).

`[port]`: `director_version` (500, 600, 700, 800, 850, 1000),
`media_root`, `entry_movie`, `launcher_movie` (the embedded projector's
movie), `extended_d6`, `defer_video`, `host_package` (Python package of the
game's `host/` journeys).

`[player]` (generated into `game_profile.h`):

| Key | Meaning |
| --- | --- |
| `saves` | Files the game may write. Patterns: `?` any character, `#` a digit, `*` any run; `a\|b` aliases one file |
| `save_slot_bytes` | Bytes per save generation, 65536 by default; bitmap-cast activities use 16777216 |
| `files` | Read-only installation files, name to contents (`"a\|b"` aliases) |
| `folders` | Directory listings: `[folder, file...]`, `"*"` for any folder |
| `long_date` | Fixed `the long date` |
| `movie_path` | What `the moviePath` answers (D10) |
| `data_folder` | Shipped read-only folder FileIO reads (D10) |
| `key_field` | `{movie, member, frames}` or `{movie, sprite, global, value}`: a field that takes typed keys instead of a text dialog |
| `right_mouse_movie` | Movie name where `INPUT_B` drives `rightMouseDown` |
| `pad_arrows_movie` | Movie name where controller C-buttons drive Macintosh arrow keys |

`[convert]` (applied by `compiler/src/ports.rs`; every patch and fix is
pinned to the reviewed source and fails on anything else):

| Key | Meaning |
| --- | --- |
| `streams` | Disc folders played with `playFile`; `NAME=FOLDER` maps a folder into a namespace |
| `data` | Disc folders shipped as read-only data |
| `print` | Folder with print artwork (Löwenzahn 1) |
| `external_media` | `{root, extensions, bind}` with `bind` = `linked-movies` (QuickTime/AIFF, `sounds_movie`), `linked-sounds` or `directmedia` |
| `substitute_font` | `{asset, sizes, names, controller}`: Droid Sans for unembedded system fonts |
| `measure_fonts` | Measure every authored font size with FreeType for text layout |
| `[[convert.patch]]` | `movie`, `member`, `cast`, `handler` (or `all = true`), pinned by `source_sha256` or `calls`; then `body` (Lingo), `parameters`, or `rename_call = [from, to]` with `count` |
| `[[convert.text_fix]]` | `movie`, `member`, `text_sha256`, `trim` trailing characters |
| `[[convert.tempo_fix]]` | `movie`, `frame`, `from`, `to` |

`games/<slug>/host/source-policy.json` holds the audited source decisions:
which Director files belong to the game, aliases, palettes, system-font
resources, `native_stage` (800×600) and pinned `deferred_conversions`.
Each `system_font_resources` entry pins a media-relative `path`, `sha256` and
exact font `aliases`. An optional `disc_path` copies an original font from
elsewhere in the extracted disc into that media namespace before conversion;
both paths reject traversal. Without it, missing resources use the pinned
original installers in `src/director64/system_fonts.py`.

## Adding a port

Write `game.toml` and the source policy, run `director64 convert` until it
reports no problems, add `[player]` entries for the files and declarative input
settings the scripts touch, and `[convert]` corrections for source defects. Check it with a
journey, the fuzzer ([fuzzing.md](fuzzing.md)) and a device run. Use
[ScummVM](https://github.com/scummvm/scummvm) as a behavioral reference
only; never copy its code.

## Original-projector reference

`director64 reference --game findus-workshop` captures the workshop's
original projector in an isolated Wine container
(`mise run reference-toolchain` builds it). Options: `--replay`, `--output`,
`--iso`, `--windows-version`. Output goes under
`build/<game>/<source>/reference/`. `tools/reference/` generates synthetic
probe movies for engine experiments.
