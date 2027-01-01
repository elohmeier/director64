# Detecting port regressions

Use several independent checks. A clean script state does not establish a correct
picture or audible output; matching two port builds does not establish fidelity
to the original. Android emulator and physical-device results remain separate.

Game-dependent recordings, screenshots, PCM, original-engine outputs, corpora and
baselines stay under ignored `build/`. Commit the synthetic tests and authored
input plans, never retail assets or links to captures. None of these commands
publishes artifacts or connects a projector automatically.

## Source-free checks

```sh
mise run check
mise run test-sanitize
mise run test-mutations
mise run fuzz-native                 # bounded 15 seconds of generated image checks
FUZZ_SECONDS=120 mise run fuzz-native
npx playwright install chromium      # once, after npm ci
mise run test-browser
```

`test-sanitize` instruments native C contract callers with ASan/UBSan.
Hosted CI also runs the Rust library tests with Rust AddressSanitizer.
`fuzz-native` replays synthetic D6 and D8.5 fixtures, then generates valid
RGBA images and checks every decoded pixel in both profiles. Set
`FUZZ_SECONDS` to change the generation budget.

`test-mutations` compiles isolated source copies with deliberately broken stage
bounds, scene-cache invalidation, popup blend ownership, film clipping, idle
cadence, D8.5 cast numbering, behavior rebinding and cursor reset. It also
checks that the tests catch hidden inverse-mapping costs, mask fallbacks
and disabled damage tracking. The unmodified control must pass and each
faulty copy must fail. The working tree is
unchanged.

`test-browser` loads a real font in Chromium, captures moving glyph pixels and
checks the actual Web Audio mix against a deliberately muted signal. It uses
synthetic graphics and a generated oscillator, without game data. Public CI runs
these checks alongside the Python, Node, Rust and native contracts.

## Gameplay and exploration

```sh
mise run build-web-all                # local discs required; final source/artifact receipts
mise run build-android-all            # production APKs, all 3 ABIs; no device install
mise run test-journeys --verify-replay --output build/validation/journeys
uv run --locked director64 fuzz --game findus-birthday \
  --episodes 20 --seed 7 --strict-alerts
```

Builds record hashes of the actual runtime/player inputs and reject source changes
during compilation. Browser captures require a matching receipt, package, Wasm,
player and edition; a stale build is a failure. Conversions of the same edition
are serialized across the web, Android and convert entrypoints. The two full
build tasks create timestamped reports below ignored `build/validation/`;
`--output` chooses another ignored build directory. They recheck all completed
artifacts against the final tree, so a source edit during another port's build
cannot leave an older artifact marked passing.

With `--verify-replay`, the journey suite records ordinary playback and
repeats each launch with runtime coverage enabled. Each `verified-N.json`
contains the resolved commands, source, calendar date, seed, initial save
condition and expected state at each command boundary. Legacy scripts can
launch several sessions. Their metrics preserve movie, frame, tick and save
generation. Step-based plans also check recorded globals, saves and sounds.
The verification pass runs outside the timing measurements. Set
`DIRECTOR64_PROBE_DATE=YYYY-MM-DD` for calendar-sensitive scenarios.

The scanner and GLES parity checker import successful resolved inputs and
verify checkpoints. Sample windows end inside the original command's tick
budget. To check a specific route without extra exploration, run

```sh
uv run --locked director64 gpu-parity --game loewenzahn-7 --no-explore --strict
```

Check the GPU sample count and uncovered checkpoints alongside pixel errors.
A CPU fallback can still exercise GPU presentation. It leaves GPU scene
composition untested. Strict mode fails a required window with no GPU scene.
The report records the local date, sampling interval and fallback reasons.
A failed render or readback aborts the route. The native Mesa test also
checks that its synthetic 32-bit images decode and that the trail and
dialog actually change the expected pixels. It uses a one-level channel
tolerance. The game route checker defaults to three.

The D5 dialog test opens the same transition twice. Closing a dialog can
restore the parent movie's transition counter. The compositor must capture
new images when the first transition's buffers have been freed, even if the
next transition has the same number. The second opening of the Löwenzahn 1
settings dialog exercises this sequence.

During prepareFrame the player may hold its last complete display. A parity
probe cannot reconstruct that display from the partially updated sprites.
For example, all eight samples at four-tick spacing in the Findus Christmas
day-four interaction can land in a hold. Use a longer interval to include
completed scenes within the same input. Hold samples remain visible as
`skipped:hold_prepare`. This does not verify the held pixels.

```sh
uv run --locked director64 gpu-parity --game findus-christmas --no-explore --strict --sample-stride 60
```

The browser reads local calendar fields from one JavaScript Date per query.
The Node and native parity probes use local noon on the same recorded day.
To exercise both branches of the Advent startup, run the journey on two
dates and check the saved installation date as well as the first movie.

```sh
DIRECTOR64_PROBE_DATE=2026-10-11 uv run --locked director64 journey --game loewenzahn-advent --verify-replay
DIRECTOR64_PROBE_DATE=2026-12-15 uv run --locked director64 journey --game loewenzahn-advent --verify-replay
```

The October run reached COUNT and the December run reached BW_VORN.
Separate replays on 2027-01-01 and 2028-02-29 recorded the correct year
boundary and leap day. Explicit long-date strings in game profiles remain
in effect.

Use [local playtest recording](playtesting.md) for intermittent glitches.
The [fuzzer](fuzzing.md) can start from passing journeys or a marked recording.
It prioritizes executed code, transitions, reloads and drawn approximations.
Use journey expectations to test actual effects, such as a channel playing the
intended member or a paused movie clock remaining unchanged across an idle.

A longer Löwenzahn 8 replay found a pet reminder requesting the original Joliet
folder name after the player left the activity. The package only exposed its
shortened disc name. Both names are now packaged; source review found and fixed
the same mismatch for Löwenzahn 7 composer clips and Advent chimney cues.
Synthetic packing tests check all three folder pairs against the real manifests.

## Performance without a projector

```sh
mise run test-performance
mise run test-performance --no-build --output build/validation/performance/current
# Optional regression comparison: use a previous run on this same host.
mise run test-performance --baseline build/validation/performance/previous
```

This builds all 20 local ports and runs every registered rendered journey with
Android's 96 MiB image-cache budget. It rejects missing games, missing counters,
state-only runs, stale builds and changes to the harness or input plans during a
run. Reports retain the movie, frame, channel and member responsible for wasted
inverse mapping, plus the most expensive host-rendered frames. Local discs are
required; no device is contacted.

Deterministic work gates catch algorithmic regressions even when a desktop is
fast: over 16 stage equivalents of bitmap scans per redraw, over eight inverse
mapping equivalents, or an individual inverse draw scanning more than four times
its sampled pixels while wasting over a quarter of the stage. Cache churn fails
after three consecutive scene redraws with over 32 capacity evictions each.
Normal replacement and one-time cold-scene turnover remain visible in the report
without being mistaken for sustained cache thrashing. Host timings rank hotspots;
the optional baseline gate compares time and memory on the same host. Neither
predicts Android frame rates.

The work protocol retains the largest rejected area separately from the largest
rejected area among draws exceeding the scan-ratio limit. Otherwise a legitimate
large crop can hide a smaller, very inefficient draw. Protocol version 2 records
the runtime's ratio threshold; stale counters or a different evaluator policy
fail explicitly. A synthetic mixed-draw case and its faulty mutation check this
false-pass regression independently of host timing.

Ghosts' ordinary `rainy-opening` route waits through the publisher reel and then
sustains the login scene with rain and all four ghosts. The former renderer
inverse-mapped each small child over its large film container. Integer translation
stacks now restrict scanning to the translated child bounds, intersected with
every ancestor viewport, while preserving the original mask, ink and sampling
arithmetic. Other transforms retain the general path. Synthetic pixel tests
compare both paths across inks, masks, stage edges, nesting and transform
fallbacks; the film-clipping mutation must fail the work oracle even with correct
pixels. `--relation clip` below also compares both paths on real game inputs.

These checks cover the registered routes and renderer costs. Extend journeys to
reach newly discovered problem scenes. Node uses nominal glyphs and records audio
callbacks; browser visual/audio tests and eventual TV pacing checks provide
separate evidence.

## Idle scheduling

`idleHandlerPeriod` belongs to the movie runtime, including independent movie
windows. Positive values space idle dispatches in 60 Hz ticks; changing a period
does not restart a suspended handler. Zero and negative values consume available
idle time after ordinary frame/input work, bounded by the existing service budget.
The scheduler does not invent catch-up idle events after a long handler. Source-free
tests cover periods 1/2/6/60, within-tick polling, changes during playback,
wraparound, yielding, frame progress, fresh boots and window isolation.

Ghosts' scene/idle objects and Birthday's event manager explicitly request 30 idle
updates per second. Their setters previously only stored a process-global value,
so the scheduling path ignored it and movie windows shared it. The selected
original 8.5.1r104 engine under Wine confirms default 1, independent window
readback, positive-period throttling and unrestricted zero/negative periods.
Its launcher advertises 9.0r383; the observed DIRAPI/IML32 DLLs identify playback
as 8.5.1r104. Cold first-phase timing is affected by original-game startup, so
the measurements are behavioral evidence rather than an FPS benchmark.

```sh
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment idle-handler-values
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment idle-handler-period --replay REPLAY
```

For the cadence experiment use a host-monotonic replay of at least 22 seconds
with a checkpoint near the end. The authored probes contain the input cases and
expected behavior; capture reports retain engine module hashes and the Wine
environment. This is original-projector evidence under Wine, not native Windows
or Android TV qualification. Macromedia's
[Director MX 2004 Scripting Reference, idleHandlerPeriod](https://eclass.hmu.gr/modules/document/file.php/TP194/drmx2004_scripting_ref.pdf)
documents positive tick intervals, default 1 and unrestricted zero. The selected
D6 full-engine profile retains its older zero default; modern profiles use 1.
The `idle-handler-defaults` probe also confirms default 1 and integer readback
in the selected Director 7.0.2r85 playback DLLs under Wine. Newly allocated movie
windows and linked movie contexts initialize their own defaults too.
The clean ScummVM reference at `41ac2b31847622d0662d22c03fe6979e3b43cfbc`
provides keyword/event context, but its idle-period scheduling is itself
unfinished; no implementation was copied from it.

## Browser images, sequences and PCM

Five authored plans live in `games/<slug>/visual.json`: Birthday, Ghosts, Circus,
Löwenzahn 8 and Löwenzahn 4. They reuse reachable journey input. Birthday observes
typed-name rendering, Löwenzahn 8 observes the dog scene, and Löwenzahn 4 samples
the wagon transition inside its original settle interval. Entering Circus's yard
does not establish coverage of its imaging puzzle.

```sh
uv run --locked director64 visual --game findus-birthday capture \
  --output build/validation/browser/birthday-before
```

The default uses controlled 60 Hz service, real fonts and host video/audio
decoders. The production RAF loop is disabled explicitly for validation, and
each run uses an isolated browser/save context. `--fast` accelerates route
traversal; bounded observation windows still use real time. These are controlled
replays, not production-browser pacing qualification. A late service clock or a
late asynchronous decoder error is retained as evidence. Host decode failures
fail the recording; cold host timing failures have a separate `timing_status`
and cannot become a production-pacing pass. A timing backlog never triggers
unbounded catch-up.

`--checkpoint LABEL` stops after that reachable checkpoint. `--plan FILE` selects
another input-only plan. Observations can name image regions, motion/blank-frame
rules and audio signal requirements. An `observe` annotation samples inside an
existing input interval without adding ticks. Requested checkpoints, frame counts
and audio must actually be present. A frozen scene is an error only where the
plan requires motion.

Recordings contain stage images, optional RGBA, PCM, exact inputs, states and
source/build/environment provenance. Differences report affected regions and
generate highlighted images. Regional tolerances avoid letting a small missing
control disappear inside a whole-screen score. Audio checks cover silence,
duration, envelope and normalized frequency content, with explicit tolerances.
Ghosts' default plan treats its unanchored narration sample as exploratory:
the PCM remains available, but content comparison stays `unbaselined` while
the image/sequence comparison can pass. Content-sensitive audio remains the
default for the other configured cases. Artifact encoding/transport pauses
test service and its AudioContext together, outside the timed sample window.

A capture without an approved baseline is **unbaselined**, not a fidelity pass.
Inspect the images and sound before approving a new baseline:

```sh
uv run --locked director64 visual --game findus-birthday approve \
  --recording build/validation/browser/birthday-before \
  --baseline build/validation/baselines/birthday-v1 --reviewed-by NAME

uv run --locked director64 visual --game findus-birthday capture \
  --baseline build/validation/baselines/birthday-v1 \
  --output build/validation/browser/birthday-after
```

Baselines are immutable directories; choose a new name for a reviewed change.
A port recording cannot be relabelled as original-engine evidence. Comparing
two recordings of the same port catches regressions while preserving any
inaccuracies both share.

Image inspection exposed a white band beneath Löwenzahn 4's nighttime stars.
The recovered score selects Blend ink for an 8-bit bitmap whose stored exterior
matte correctly cuts out that area. The Director 7 decoder incorrectly made the
matte opaque. It now preserves multi-bit Blend coverage while keeping one-bit
Blend and full-opacity Copy rectangular. The source-free
[pixel regression](../tests/native/test_d7_blend_matte.c) also checks opaque white
interiors and partial blending; deliberately restoring the old decoder fails it.

This correction is corroborated by recovered bitmap/score facts and the clean
ScummVM revision `41ac2b31847622d0662d22c03fe6979e3b43cfbc` (`channel.cpp`,
`getMask`), consulted for behavior without copying code. The original Director 7
nighttime comparison remains unqualified behind the optical check described
below; agreement with this reference is separate evidence.

## Equivalent execution checks

```sh
uv run --locked director64 metamorphic --game findus-birthday \
  --replay build/validation/journeys/findus-birthday/player-registration/1/replay.json \
  --relation all --timeout 600 --output build/validation/equivalence/birthday
```

`cache` compares retained scene/derived-plane reuse with recomposition.
Immutable decoded assets remain cached in both runs. `chunks` compares a batched
held input with one service tick at a time, preserving key edges. `clip` compares
tight translated-film bounds with the original full-container traversal. All
compare state, ordered audio host callbacks, every serviced frame's 64-bit checksum and
the final RGBA SHA-256. They retain the first divergence and inputs even if later
shutdown fails. Instance identities are canonicalized at shared observation
boundaries so extra intermediate observations do not create false differences.

These are Node compositor checks: nominal glyphs and audio callbacks do not
establish actual font or audible-output equivalence. Sessions have finite total
timeouts and bounded input streams; a slow uncached reference can need a longer
timeout. A timeout is a failure, not an accepted comparison.

## Original-projector image comparison

`director64 compare` runs one timed input replay (the reference runner's
`host_monotonic_ms` format) through the original projector (under Wine or the
dedicated Lima Windows VM) and the port's web probe (or a real Chromium
`visual` capture), then reports where the port differs from the original:

```sh
uv run --locked director64 compare --game findus-ghosts --replay REPLAY --start 60
uv run --locked director64 compare --game findus-ghosts \
  --original build/findus-ghosts/<source>/reference/<capture> --start 60
uv run --locked director64 compare --game findus-birthday --journey all \
  --backend wine --align dtw
```

In addition to per-movie persistent 4×4 block differences and sprite attribution,
`compare` computes banded Dynamic Time Warping (`--align dtw`, reporting
`pacing_ratio`, `mean_drift_s` and `dtw_mean_cost`), temporal motion-energy
parity (`frozen-port` / `missing-motion`), text-vs-non-text region separation
(using sprite `member_type` for fields, buttons and rich text), save-file hash
diffs, and lossless audio parity (`--port-audio` or `--browser-capture`:
activity IoU, RMS ratio, envelope correlation and 8-band spectral cosine
similarity).

For half a second after each button or key edge, `input_response` also
checks both timelines at the global offset. It allows up to one sample
of jitter within the same input interval and movie visit. This catches a
response that normal alignment skips. The report counts skipped reference
samples and gives the strongest sustained region in each direction as a
fraction of stage blocks. Missing reference coverage raises a sync issue.
When offsets tie, the global fit prefers zero and movie fits prefer the
global offset.

The region must remain different for at least two consecutive samples
and at least 100 ms of samples. The comparison excludes topmost text
sprites and highlights the worst region at 1% or more. At 2% or more,
`assess` reports a difference and `ref-audit` warns by default
(adjustable with `--max-burst`). A warning calls for review of timing and
the two images. The thresholds come from synthetic tests at 5 and 30 fps.
Keep explicit journey checks for small icons, single-frame effects and
later feedback.

Before estimating offsets, continuous comparisons check for a stalled
reference. Three or more identical checkpoint hashes spanning ten seconds
and two inputs trigger a motion check. If at most 1% of the original
stage blocks change while the port changes movies and over 10% of its
blocks change, inspect the first named checkpoint. The check uses an
absolute brightness difference above ten relative to the first sample.
Returning to a hub after visible activity is allowed.

The Workshop Win16 projector under Wine displayed a memory error loading
the intro at all three hub checkpoints, including repeat captures with
the Windows 95 and Windows 3.1 profiles. The original stage stayed still
from 23.9 to 54.4 seconds. Discard timing offsets from those captures.
Boot checks with Wine reporting 16, 64 or 256 MiB also showed the same
error. The port's hub journey can still be tested independently.

## Automated differential Lingo oracles and assessment scorecard

`director64 oracle` compiles the synthetic `tools/reference/*.lingo` probes
through `director64-aot`. The Rust runner in `runtime/src/bin/oracle_runner.rs`
uses the game's Director version, extended D6 and full-engine settings.
It compares FileIO lines with the original projector and distinguishes exact
matches, formatting differences and semantic divergences. The cache stores
original outputs by probe digest, source, environment and backend. The current
runtime evaluates them again on every run, including the 448 ink observations.
Use `--refresh` for a new original capture.

```sh
uv run --locked director64 oracle --game findus-birthday --backend wine
uv run --locked director64 oracle --game all --port-only
```

### Reproducible projector observations

#### Fractional sprite positions

```sh
uv run --locked director64 oracle --game all --refresh \
  --probe rounding-seven --probe rounding-eight --probe coordinate-rounding
```

All three projectors ran under Debian Wine 8.0 with the Windows 7 setting.
The table lists the loaded DIRAPI and IML32 versions. The Birthday launcher
reported 9.0r383 and PROJ reported 9.0r371.

| Probe | Host | Playback DLLs |
| --- | --- | --- |
| `rounding-seven` | Löwenzahn 4, LOEWE4.EXE | 7.0.2r85 |
| `rounding-eight` | Löwenzahn 5, LWENZAHN.EXE | 8.0r187 |
| `coordinate-rounding` | Findus Birthday, PF3.EXE | 8.5.1r104 |

On puppet sprite 15, write x to locH and −x to locV, then assign
point(x, −x) to loc. For x in 18.25, 18.5, 18.75, 19.5, 127.9 and 254.8
both forms read back 18, 19, 19, 20, 128 and 255 horizontally and their
negatives vertically. Halfway cases round away from zero. These observations
cover axis and point assignments only. ScummVM at clean commit
`41ac2b31847622d0662d22c03fe6979e3b43cfbc` uses integer conversion for
the axes in `engines/director/lingo/lingo-the.cpp`. Its `lingo.cpp`
truncates floats for these versions. Director64 follows the projector results.
The source-free oracle test pins the readbacks. The native compositor test
also checks rendering, hit boundaries and invalid writes.

#### Director 8.5 color, window, score and sound contracts

The following synthetic probes use the Findus Birthday projector under
Debian Wine 8.0 with the Windows 7 setting. PF3.EXE reported 9.0r383,
PROJ reported 9.0r371 and both loaded playback DLLs reported 8.5.1r104.
The port-only checks use the same scripts, with the projector host setup
removed, and compare the results with the rows in `tests/test_oracle.py`.

```sh
uv run --locked director64 oracle --game all --refresh \
  --probe color-argument --probe color-alias --probe color-storage \
  --probe window-defaults --probe window-flags --probe window-reopen \
  --probe puppet-reentry --probe channel-fraction --probe idle-clock --probe stream-switch
```

* Starting with RGB (12, 34, 56), a red write of 91 reached the second
  variable, list, property and duplicated list. A separately constructed
  equal color retained 12. Writes through a list element and property
  produced 19 and 30 for green and blue. A handler changed its caller's
  color to (42, 34, 30). A 32-bit image retained the value written before
  the change. Mutating a color returned by getPixel left the image intact.
  The native test checks alias survival and slot reuse across collections.
* A fresh CONTROL window reported its name as title, titleVisible 1 and
  windowType −1. Only type −1 accepted both visibility values in the
  tested sequence. Types 0, 1, 2 and 4 retained the previous flag.
  Opening the private LOGFILE.DXR window for the first time yielded type
  4. Close and reopen retained the new title and assigned type 1.
  Forget and reacquisition restored defaults. The port uses its existing
  single secondary window. The probes check the properties visible to Lingo.
  They do not measure native window decoration or multiple live windows.
* `puppet-reentry` drives three cycles with go(1). A hidden puppet at
  (81, 91) kept its location through updateStage and release during the
  second enterFrame. The second exitFrame still saw (81, 91). The next
  prepareFrame saw (0, 0). Visibility remained false throughout.
* Channels 1, 2 and 8 kept distinct volume and pan across stop. Volume
  clamped to 255. Idle currentTime, elapsedTime and endTime passed floatP.
  For positive volume and negative pan, magnitudes 18.25, 18.5, 18.75,
  19.5 and 80.9 yielded 18, 19, 19, 20 and 81. These assertions check
  numeric behavior independently of float display precision.
* `stream-switch` creates a synthetic ten-second PCM file. Playing it on
  channel 1, passing an empty path and stopping yielded busy flags (1, 0),
  (1, 0), (0, 0). Repeating the operations on channel 2 gave (0, 1),
  (0, 1), (0, 0). With both channels playing the same file, stopping 2
  and then 1 yielded (1, 1), (1, 0), (0, 0). The observations use six
  ticks of delay between operations. The native oracle host models busy
  state and file lookup. Decoding, sub-delay timing and audible output
  require separate checks.

An exploratory shorter variant was inconsistent under Wine. After writing
the same PCM file, play it on 1, play it on 2, send an empty path to 1
immediately followed by sound(2).stop(), then stop 1. Sample both busy
flags after three ticks at each of those four steps. The first run yielded
(1, 0), (1, 0), (0, 0), (0, 0). A repeat matched the port's (1, 0), (1, 1),
(1, 0), (0, 0). Keep three-tick timing outside the deterministic contract.

ScummVM at clean commit `41ac2b31847622d0662d22c03fe6979e3b43cfbc`
provides context for window state in `engines/director/lingo/lingo-object.cpp`
and for score overrides and event dispatch in `engines/director/score.cpp`.
The expected values above come from the projector runs.

#### Other projector probes

The probe files supply the inputs. `tests/test_oracle.py` records the expected
values and event order. The D8.5 runs used the Birthday projector under
Wine with the Windows 7 profile and DIRAPI and IML32 version 8.5.1r104.
Probes requiring a score open a private window on the bundled test movie.
The Rust runner supplies its own isolated score. Sections marked
`-- begin projector host` and `-- end projector host` only run on the original.

* Two cycles starting at the first complete prepareFrame showed prepare,
  enter and exit in that order. The second cycle issued updateStage during
  prepare. This log establishes handler order. A presentation test still
  needs visible frame changes and a capture.
* Immediately after release, an empty puppet kept its point until the next
  score cycle in the reentry test. Geometry stringification
  preserved point and rect types even inside a list.
* Same-cast case collisions selected the first member until rename.
  The channel-release probe covers silent channels. Audible loop tails
  require the media and PCM checks.
* The Löwenzahn 5 D8.0r187 idle-defaults probe matched under Wine's Windows
  7 profile. The Mucklas D8 driver failed to open in this environment.
* The Löwenzahn 1 launcher identified as 5.0.1r26 under Wine's Windows 95
  profile. Its alias probe displayed `[3, 3]` followed by `[2, 2]`. This
  is a manual observation. The bundled 16-bit FileIO XObject cannot log
  automatically for the Win32 projector. Missing logs remain reference errors.

### D8.5 external casts and sprite cursors

These two manual probes use a private intro window in Löwenzahn 8.
They ran under Wine with the Windows 7 profile. Both loaded DIRAPI and
IML32 reported 8.5.1r104. The tests in `test_d85_cast_lookup.c` use a
synthetic score and three cast libraries.

```sh
uv run --locked director64 reference --game loewenzahn-8 --backend wine --windows-version win7 --experiment cursor-cast-lookup
uv run --locked director64 reference --game loewenzahn-8 --backend wine --windows-version win7 --experiment video-cast-slot
```

* The mixed-case name resolved to the first cast's shape in all three
  spellings. Assigning a shape or empty image to a sprite cursor changed
  resource 4 to -1, including after updateStage. The valid third-cast pair
  read back as `[196675, 196676]` with either numeric or member inputs.
  A one-element list stayed length one. Invalid mask references survived
  readback as 65542 or 131091. Their visual effect remains unverified.
  The runtime omits unusable planes when drawing. The Löwenzahn 7 piano
  replay exercises the shape fallback. Direct original proof is limited
  to the equivalent collision on the Löwenzahn 8 engine.
* Member numbers 4, 131098 and 196675 resolved back to their original
  libraries. Explicit 65540 also selected member 4 in cast 1. Assigning
  131098 to a cast-3 sprite's memberNum kept it in cast 3 at slot 26.
  Assigning the same value to castNum switched it to cast 2.
* Before and after changing the video library, slot 19 was empty, slot
  26 was DirectMedia and frame 2 exposed an empty scriptInstanceList on
  channel 0. A missing library or an out-of-range script still produces
  a diagnostic.

The 16-bit library field on D8.5 differs from the 17-bit shift in
`engines/director/types.h` at the ScummVM revision below. The change is
limited to D8.5. The reference was consulted for behavior only.

The local ScummVM checkout at
`41ac2b31847622d0662d22c03fe6979e3b43cfbc` was consulted for Director
score, frame and Lingo behavior. Its event scheduling informed the test
hypothesis. The observations above come from the original projectors under Wine.

For native Windows ground truth alongside Wine, `director64 reference --backend
windows` and `director64 windows-vm` drive a dedicated Lima QEMU Windows VM
defined by `tools/reference/windows-vm/lima.yaml.tmpl` and its interactive
Session 1 guest runner (`tools/reference/windows-vm/guest_runner.py`). The VM
backend emits the same `provenance.json` / `capture.json` / `original.mkv` /
`original.wav` contract with `runner.name = "lima-windows"`, supports QEMU QMP
warm snapshots (`savevm` / `loadvm clean-ready`) for clean resets between runs,
and is accepted by `director64 visual import-original` as an
`original-windows` baseline.

`director64 assess` aggregates the micro-oracle matrix and full-game journey
comparisons into a JSON + HTML scorecard under `build/validation/assessment/`,
classifying each journey into `pass`, `sync-error`, `wine-only`,
`unconfirmed-wine-divergence` or `confirmed-port-divergence`, and optionally
escalating Wine divergences to the Lima Windows VM (`--escalate-windows`):

```sh
uv run --locked director64 assess --game findus-birthday --backend wine
uv run --locked director64 assess --game all --backend wine --escalate-windows
```

`--journey NAME` runs a registered journey on the port, converts its recorded
input into the original runner's replay (pointer moves and button edges at
the same ticks; text entry typed as letters just before the TV dialog would
deliver it) and captures the original with it; `--journey all` does this for
every journey of the game. `--original CAPTURE` reuses a capture whose replay
is identical.

Both sides start without saves. A capture covers one launch. The runner
reports unsupported reboots, multiple launches and relative controller
input explicitly. Comparisons sample both timelines at `--fps` (default 5)
and estimate offsets for the recording and each individual visit. Each
port frame is scored against one intact reference frame within `--window`
(default 1.5 seconds). Matched time moves forward or stays fixed. Button and
key events bound the search. A 4×4 block that differs by more than
`--tolerance` (48) in at least `--persist` (80%) of a visit is persistent.
Short visits and unmatched samples remain in the coverage report.

`compare --dense` and `ref-audit --dense` sample the continuous recording at
its available rate up to 60 Hz. The comparison tightens the search around
button edges, keys, movie changes, rewinds and observed media changes.
Budget scratch space for the whole timeline. A single 800×600 RGB stream at
30 Hz uses about 2.6 GB per minute. `--start` skips analysis of early seconds
while retaining them for offset estimation.

`ref-audit --strict` fails on missing coverage, warnings, motion or pacing
differences, significant transient differences in dense windows and observed
audio or save divergences. A persistent non-text region of 256 pixels can
warn even at a low overall difference rate. Add `--require-audio` and
`--require-saves` when missing evidence should fail. Audio activity alone
can meet the audio gate. Use actual browser PCM for signal-level claims.

Output under `build/<game>/<source>/compare/`: `report.json` with the offset
and, per movie, the persistent regions with the port sprites drawn there (top
first: channel, member name, ink, blend, bounds, visibility), plus images:
port | closest original | persistent difference, for the whole stage and for
each region. The probe's `capture NAME` and `sprites` commands supply the
frames and attribution. Text uses the Node probe's nominal glyphs and is
expected to differ.

The recorder omits the host pointer (`-draw_mouse 0`); a capture that
still shows it reports the pointer as a small persistent region, which is a
convenient sensitivity check. Ghosts' opening and login scene match apart from
a 4-pixel edge sliver, and `player-yard` (publisher reel, login, typed name,
story, yard) shows no persistent difference (2026-11-01). A second launch with
a saved player is not comparable yet: the runner cannot restart the original
within one capture. Birthday's `player-registration` (typed name, both
bedroom scenes) shows none either. Source-free tests cover offset recovery,
phase jitter and a missing static object (`tests/test_compare.py`).

## Full-engine profiles and score rewinds

These probes ran with unmodified projectors in Debian Wine 8.0. Use the
Windows 7 compatibility setting except for the D6 experiment below.
The observations cover Wine only.

```sh
for probe in keyboard-focus quiz-rewind biotope-rewind quiz-missing-stream stream-empty-control; do
  uv run --locked director64 reference --game loewenzahn-4 \
    --unmodified --windows-version win7 --experiment "$probe"
done
uv run --locked director64 reference --game loewenzahn-5 \
  --unmodified --windows-version win7 --experiment keyboard-focus
uv run --locked director64 reference --game loewenzahn-7 \
  --unmodified --windows-version win7 --experiment stream-empty-control
uv run --locked director64 reference --game loewenzahn-2 \
  --unmodified --windows-version win95 --experiment keyboard-focus-dsix
```

* Löwenzahn 4 loaded LOEWE4.EXE with dirapi.dll and iml32.dll 7.0.2r85.
  Löwenzahn 5 loaded LWENZAHN.EXE with both DLLs at 8.0r187. Both returned
  `-1` for initial keyboard focus and after setting it to `-1`. The D6 probe
  on WIN95.EXE 6.0.2r32 did not complete. D6 full focus assignment, release
  and event delivery have synthetic port tests only.
* On D7, the quiz probe seeks sprite 23 through frames 412, 459 and 412.
  The biotope probe uses sprite 7 and frames 3, 21 and 3. Both start with
  one instance. After assigning location (37, 83) and blend 47 on the second
  frame, both values survive the rewind. Instance and member comparisons
  each return 1. This covers scripted sprites on the tested spans. The native
  contract also checks a gap and different spans sharing a script. ScummVM
  at clean revision `41ac2b31847622d0662d22c03fe6979e3b43cfbc` considers
  frame ranges and existing instances in `engines/director/lingo/lingo-events.cpp`.
  The projector probes establish the behavior used here.
* Both primary and Joliet directory inventories for Löwenzahn 4 start the
  numbered quiz voices at 01. The autumn answer uses a different spelling
  from its lookup list and can request 00. The D7 projector continued after
  that request and reported an idle channel. The positive controls also
  reported idle, so preservation of a busy channel on D7 remains unverified.
* Löwenzahn 7 loaded DIRAPI.DLL and IML32.DLL 8.5.1r104 despite its
  LOEWE_7.EXE reporting 8.0Gr187. For an absent file on the synthetic tone
  channel, the stopped, playing, post-request and stopped readings were
  0, 1, 1, 0. Both original and repaired disc inventories lack the numbered
  00a and 00b photo glossary cues. Exact names are scoped to the pinned
  source. An available packaged stream takes precedence and an unknown
  package lookup still fails.

## Original Director evidence

```sh
mise run reference-toolchain
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment ink-precision
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment list-relations
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment list-relations-extra
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment stream-empty
uv run --locked director64 reference --game findus-birthday \
  --windows-version win7 --experiment stream-empty-control
```

The runner installs a private copy, restores verified Joliet aliases and applies
the manifest's original-player settings using Windows-style case-insensitive
names. Normal captures use a bounded timestamped pointer/key replay. Synthetic
experiments run authored Lingo through `LINGO.INI` and are explicitly marked;
they cannot become normal gameplay image baselines.

`ink-precision` compares the exact 448-input synthetic grid with our arithmetic
implementation. Its comparator requires completed output and observed Director
8.5 playback DLLs. The list probes record scalar/list, property-list and nested
ordering; source-free native tests encode their independently measured results.
Other probes record output without claiming an automatic comparison unless a
comparator is registered.

Record the loaded playback DLL hashes/versions as well as the launcher. The
Birthday experiments load DIRAPI/IML32 **8.5.1r104** although PF3.EXE advertises
9.0r383 and PROJ.DLL 9.0r371. These are original-engine results **under Wine**,
not native Windows validation.

The list-ordering measurements disagreed with the previous implementation and
ScummVM's `compareArrays` at clean commit
`41ac2b31847622d0662d22c03fe6979e3b43cfbc`. Recovered Birthday bytecode required
`freeChannels > 0` to allocate a sound channel. Original-engine measurements
establish first-difference ordering and scalar broadcasting for this 8.5 profile;
the correction is deliberately version-scoped. No ScummVM code is copied.

The stream probes generate a synthetic ten-second PCM WAV and call `sound
playFile` with an empty string, existing/absent directory paths, and a missing
named file. The control probe observes `soundBusy(1)` after an explicit stop,
valid playback, the invalid request, and another stop: **0, 1, 1, 0** for every
case. Thus these invalid requests leave existing playback running in original
8.5.1r104 under Wine; they do not stop the channel as ScummVM's `playFile` does
at the revision above. The 8.5 runtime now ignores an empty filename or a path
ending in a directory separator, including LZ8's repeated-heading request
`"@:Sounds:" & EMPTY`. A source edition can also declare a named stream absent
from the disc. The Findus Ghosts ISO inventory contains `291.AIF` and `293.AIF`
in `DATA/SCHWARZE/SOUNDS`, with no cue 292 in either the primary or Joliet names.
Its edition declares `sounds/292` absent, so the 8.5 runtime preserves playback
and continues the script. Other missing named streams still report a package
error. Native tests cover active and idle channels, retained playback state,
and named-asset failures with both virtual and fallback path resolution
(`mise run test-native`).

Stream conversion also preserves the disc's verified Joliet filenames and
folder names alongside its primary ISO names, including mixed long/short names
at corresponding directory and filename components. Component choices are
deduplicated without case before expansion; more than 256 variants for one
selected stream fail conversion with a diagnostic. Aliases are admitted only for
the actual source files accepted by the selected stream folders and duplicate
preference; unrelated files cannot donate an alias. Conflicting targets fail
conversion. Alias index entries share the primary encoded byte range and
duration. Paths can mix verified short and long spellings at corresponding
components; expansion is bounded before generating variants. Synthetic
dual-namespace ISO tests exercise underscore spellings, mixed directories and
filenames, folder boundaries, duplicate preference, and shared pack ranges.

For original gameplay image comparison, `visual import-original` verifies the
original capture/source/replay/PNG/module hashes and requires a reviewed explicit
mapping to port checkpoints. See its CLI options. Only mapped regions and
checkpoints receive comparison evidence; successful media capture alone does
not establish equivalence or game completion.

Reference recipes can request a private optical drive with
`"optical_drive": {"letter": "D", "raw_image": false}`. Its Joliet aliases and
volume label come from the pinned disc. The serial is Wine 8's checksum of the
selected ISO descriptor, with the configured Windows version's byte order; it
is not a substituted copy-protection return value. The namespace is mounted
read-only, with Wine's optical type configured under
`HKLM\Software\Wine\Drives`. Optional `raw_image: true` exposes the unchanged
original cooked ISO read-only through `d::`; Wine 8 regular-file raw backing can
make volume-information queries fail, so Löwenzahn 4 uses the folder-backed drive.
These facilities follow [Wine 8's mount-manager behavior](https://github.com/wine-mirror/wine/blob/wine-8.0/dlls/mountmgr.sys/device.c).
The container uses an init process to reap Wine descendants rather than exhausting
its process budget with zombies.

Löwenzahn 4's disc discovery works with optical drive type 5, label `LOEWE4`,
serial `7b6951f9` and filesystem `CDFS`. Its separate `OPTGRAPH:initdisplay`
protection check still returns **5** through both a native probe and original
`GLU32`: Wine cannot satisfy `IOCTL_CDROM_READ_Q_CHANNEL` and reports
`MCI_MODE_NOT_READY`. This check reads the disc label, a `ZDAT` file and CD track
information; it does not read the volume serial. The selected cooked ISO has no
audio-track TOC from which to reproduce the physical-disc check.

The LZ4 reference recipe therefore applies a six-byte return stub only to
`initdisplay` in the private installed `OPTGRAPH.DLL`. It returns `13665984`, the
value required by the recovered `CHECKW` handler and the existing port patch.
The patch verifies the complete source DLL hash, locates the export through
the PE32 tables and checks executable file bounds before writing. Source media,
movies and playback DLLs remain unchanged. Every capture records its patch
offset and before/after hashes in `compatibility.json` and `capture.json`.

```sh
uv run --locked director64 reference --game loewenzahn-4 --windows-version win95
# Reproduce the original failing check without the private-copy workaround:
uv run --locked director64 reference --game loewenzahn-4 --windows-version win95 --unmodified
```

These runs are labelled `compatibility-reference-capture`, not unmodified
original-game evidence. `visual import-original` rejects modified captures,
including records relabelled as original while retaining modification markers.
The unchanged original comparison and native hardware qualification remain
separate from this compatibility run.

The reference image includes 32-bit GStreamer base/good/bad/libav plugins and
verifies them with a generated MPEG audio/video decode during its build.
Its entrypoint records and limits CPU affinity to four available CPUs, with
two llvmpipe workers; this prevents decoder worker pools from exhausting an
old 32-bit projector's address space. The capture container retains a bounded
512-task limit and an init process.

A fresh Löwenzahn 4 compatibility run displays the publisher MPEG and captures
nonzero audio without decoder, allocation or thread-creation errors. Its later
DirectMedia actor-video overlay remains absent over the drawn wagon background;
the complete intro therefore remains visually unqualified under Wine. The
gameplay check skips that intro before selecting a profile and entering the
wagon exterior.

The optional source-free Win32 drive probe records API results and raw-read
availability in `C:\director64-drive-probe.txt` inside a private Wine prefix.
It can be built without Windows SDK code using LLVM tools:

```sh
mkdir -p build/reference-drive-probe
llvm-dlltool -m i386 --kill-at -d tools/reference/drive-probe.def \
  -l build/reference-drive-probe/kernel32.lib
clang --target=i686-pc-windows-msvc -O1 -ffreestanding -fno-builtin -fno-stack-protector \
  -c tools/reference/drive-probe.c -o build/reference-drive-probe/drive-probe.obj
lld-link /entry:mainCRTStartup /subsystem:console /nodefaultlib /machine:x86 \
  /out:build/reference-drive-probe/drive-probe.exe \
  build/reference-drive-probe/drive-probe.obj build/reference-drive-probe/kernel32.lib
```

Run this generated executable only in the isolated reference environment. It
observes drive APIs and writes its own result file; it does not modify the game.

`tools/reference/optgraph-probe.c` directly observes the protection DLL. Build it
with the commands above, substituting `optgraph-probe` for `drive-probe`, then
run it in a fresh copy of the private Wine prefix with the same read-only disc
mount. It writes `C:\director64-optgraph-probe.txt`, including DLL/export load
errors, the returned value and a completion marker. The unmodified DLL returns
`5`; the declared compatibility copy returns `13665984`. The probe itself never
patches the DLL or substitutes CD information.

## Android and bug reports

Player file operations suspend a native Lingo continuation until the host
returns the selected bytes, cancellation, or write/print completion. The native
contracts cover token validation, timer suspension, exact car-file bytes,
owned RGBA imports, cropped bottom-up BMP export, and the certificate's original
PrintOMatic commands. The compiler/interpreter regression also checks that a
locally bound `print(doc)` dispatches to its explicit Xtra receiver.

The browser test opens a real file input, checks opaque and translucent image
pixels, normalizes UTF-8 car text losslessly to Windows-1252, downloads exact
export bytes, cancels an outstanding read, and exercises the print handoff.
Image limits are checked before decode. Android uses the document picker and
PrintManager; its queue tests cover buffer ownership, stale operations,
SAVE-to-EXPORT token reuse, cancellation, and Activity teardown.

Mutable image-cast saves use D6TF version 2 with field records followed by
a D8IM block. An unnamed field is identified by its member number and type.
Each bitmap records its member number, dimensions, name, registration point,
alpha/grayscale flags and depth, then exact RGBA words in big-endian order.
D8IM version 2 also records deletion of a packaged bitmap as its member
number and fourteen zero bytes. Saves without deletions still write D8IM
version 1. Text-only casts retain D6TF version 1.

The native round trip uses a 560 by 420 pixel image, rejects truncated and
trailing data, and exercises renaming, moving and deleting packaged bitmaps
across a restart. Invalid deletion records must fail before installation.
The player keeps the package immutable. ScummVM at
`41ac2b31847622d0662d22c03fe6979e3b43cfbc` provides a behavioral comparison
for member removal and refreshing affected channels in `b_erase`. Its
`b_sendAllSprites` dispatches to behavior instances. The one-tick pointer
test verifies that scanning empty channels does not defer the handler until
after release. These checks do not establish original-projector parity.

Use [the Android validation APK](android.md#automated-android-journeys) to replay
the actual keyboard, pointer and remote paths in an isolated emulator app. It
has a separate application identity and saves. Read-only snapshots, normalized
stage screenshots, animation samples, logcat and pacing windows are retained.
AAudio callback signal checks distinguish silent/missing output from active PCM;
they do not validate speakers. Menu, Home/return and restart are explicit inputs.
Run the finished changes on the projector separately when it is available.

For a manual discovery, retain the exact edition/build, ordered input prefix,
checkpoint and recent image/audio/log evidence locally. Minimize the input and
add an assertion that fails before the fix. Validate the fix in the cheapest
relevant layer, then repeat the affected real browser/APK route. Never replace a
failed reference with newly generated output simply to make a test pass.

The authored `visual-patchwork.json` Circus plan follows the washing-basket
introduction into the puzzle itself; the default yard plan does not exercise
its imaging code. The source assigns polygon `vertexList` values to an alpha
shape and an outline, then uses `extractAlpha`, `copyPixels` and `setAlpha` to
build the cloth pieces. The converter now retains straight-polygon vertices
and original fill/stroke values, and the runtime rasterizes later edits into
owned image surfaces. Empty vector templates and compound/Bezier paths such as
the selected LZ6 VAMPIRMA members retain their recovered static SWF raster;
their descriptor structure is validated before conversion continues.
Unsupported live compound/curve/gradient edits report their
missing descriptor support. The synthetic imaging regression exercises that
complete alpha chain and checks transparent exterior corners.

The actual Deutsch FieldV template uses a Director10.1 FLSHv26 descriptor,
with an authored four-point list rather than a newly constructed shape.
The v26 parser retains the checked source header, points and typed trailer;
the local42-member audit finds40 editable straight shapes and2 curves retained
as static SWF artwork. Live fill/stroke colors own fresh raster surfaces, so
field feedback preserves source geometry and earlier image snapshots. Synthetic
D10/D8.5 tests check rectangle resizing, current color getters, alpha and cached
pixels independently from the original-projector constructor experiment.

`vector-polygon.lingo` and `text-box-layout.lingo` open a private window on the
original Birthday debug movie before creating synthetic members. Startup alone
has no current movie or cast libraries, so member creation at frame zero is not
a valid test. Loaded DIRAPI/IML32 8.5.1r104 under Wine reports a 12-by-12 image
and centered registration point for the authored triangle spanning eight pixels
with a two-pixel stroke: vector image bounds include a full stroke width of
exterior padding. No game script or artwork is copied into these probes.

The text probe distinguishes intrinsic member bounds from the visible page.
At width 40 and requested Arial 12, the synthetic eleven-letter word wraps into
two lines; fixed/scroll retain the requested ten-pixel `pageHeight` and image
height, while adjust follows the content height. The implementation shares the
host's line placement between text images, visible glyphs, and hit testing.
Long words also wrap within a line on both browser and Android. Native tests
check page geometry and invalidation; a source-free Chromium test checks actual
wrapped glyph pixels and live bold/underline changes. These are original-engine
structural observations under Wine, not native Windows or Android TV fidelity
qualification. The three later Findus ports now recover the original Arial
resource through the existing pinned Microsoft core-font installer transport;
unavailable requested faces use that recovered Arial resource while `.font`
retains the requested name. `text-font-fallback` tests a fresh member for each
face and both property orders; under the same original 8.5 Wine engine, missing
Corsetta/Elephant and a synthetic absent name produced identical geometry and
alpha totals to Arial. Rendering traces this substitution and still fails if its
required recovered fallback resource is absent. This is qualified Wine evidence,
not a claim that every native Windows font-selection policy has been measured.

The synthetic `text-char-position` probe uses the same 8.5 movie context and
records one-based `charPosToLoc` results for left/center/right fields, wrapped
text, newlines, empty text and final carets. At Arial 18 in a 100 px box, centered
`WI` begins at point(39,20); the next row ends at y41. The y coordinate is the
character cell's bottom row. Browser/Android character queries now use host
glyph layout for x, line wrapping and that bottom-row coordinate, including
live field alignment and legacy Windows1252 characters.

`text-mixed-format`, `text-spacing` and `text-zero-size` use that original 8.5
context to qualify character formatting. Arial 12 `AB` followed by Arial 24 bold
`CD EF` in 60 px wraps into two 28 px rows; character coordinates end at y27/55.
Tracking 2 adds two pixels after every character, including the final caret;
changing only character 2 to tracking 4 shifts later characters by four pixels.
Fixed line spacing 32/10 gives row ends31/9 respectively. Point size 0 remains 0
when queried and renders the same 12 px glyphs as the explicit size 12 case.
Paige's stored zero size is also documented as the default 12 by its primary
format manual. RICH package metadata preserves these raw sizes, with measured
host font metrics used when source ascent/line height are absent.
The selected Willy Director 6 STXT database members also contain raw zero sizes.
These remain zero in retained run metadata and use the same measured 12 px
fallback. Applying the original 8.5 default to these older STXT records is an
explicit compatibility inference, not a Director 6 glyph-pixel comparison.

The runtime keeps member references for character formatting and shifts live
styles through chunk edits. Native regressions cover overlaps, nested ranges,
Unicode offsets, alpha/color, cache invalidation and put/delete retention. Browser
and Android share each host's formatted rows between rendering and character
queries. Source-free Chromium checks two real fonts, mixed sizes/colors/faces,
tracking, fixed leading, zero-size equivalence, expanded full-justification hit
boxes, and no-wrap rows clipped against the viewport; pure-Java layout and strict
JNI/Android35 compilation checks cover the Android bridge. These checks do not
qualify native Windows glyph pixels or Android TV display fidelity. The current
Christmas source has 19 text members with single STXT styles; it exercises source
bold and multiple sizes, while synthetic fixtures exercise mixed runs.

`text-field-lines` measures an existing classic CASt field separately from a
modern text member. Under the pinned original 8.5 engine and Wine environment,
an Arial 12 request reports row pitch 15 with character-position y 13/28; fixed
lineHeight 32 changes the second position to 45 while the first remains 13.
The prefix contains Liberation Sans and no Arial font file, so these numeric
font results include Wine substitution. Hosts preserve the structural distinction:
source/fixed line height controls row advance; a classic character position ends
two pixels below its measured baseline. Missing source metrics use the actual
loaded host font's ascent/descent, without a hardcoded per-size font table.
The private text-height callback accepts width 0 to query row pitch without
reentering member rectangle measurement. Source-free native, Java and Chromium
checks cover this separation; they do not establish identical glyph rasterization
between Wine's substitute and recovered Arial.

Untouched classic fixed fields use their source viewport independently from
measured content: the original Birthday LogfileName field reports a145×15
content rectangle with pageHeight48. Source geometry queries do not reserve a
mutable slot for each static field. The fourth boxType, `#limit`, clips to its
fixed viewport and rejects default keyboard insertion that would exceed it;
scripted text assignment may still exceed that page. Source-free input tests
run both extended Director6 and Director8.5 default insertion paths, force GC
during measurement, and check wrapped-height and unwrapped-caret limits.

The synthetic transition probes run inside an original movie window so that
`updateStage` has an active cast and score. Run
`director64 reference --game findus-birthday --windows-version win7 --experiment transition-window-timing`
for Director 8.5.1r104, or
`director64 reference --game loewenzahn-4 --windows-version win95 --experiment transition-window-dseven`
for Director 7.0.2r85. The latter retains the declared private OPTGRAPH
compatibility patch; it is a compatibility reference. These experiments use
an original debug/check movie as a window context and synthetic stage-color
changes. They are experiments, rather than unmodified gameplay comparisons.
At 32-bit color depth, original 7/8.5 effects 1,9,10,23,26,37,50,51,52 block
`updateStage` for approximately 15/30 ticks at time 1/2, while the score frame
stays unchanged. Effect 0 returns immediately. The 8.5 probe additionally
confirms that an unchanged destination still waits and time 0 has a minimum
quarter-second duration. Startup frame 0 measurements are not valid evidence
for presentation timing.

The portable transition contracts (`test_transitions.c` in
`mise run test-native`) cover score-cast descriptors, paused enterFrame,
click-to-skip consumption, intermediate geometry, repeat reveals and equal
cached/uncached frames across Director 5–8.5 profiles. Wipes, pushes, reveals,
cover effects, pattern dissolves, blinds and grouped pixel/bit dissolves now
present over time. Dissolve order uses independently implemented maximal-length
registers with polynomial exponents from [Xilinx XAPP052](https://docs.amd.com/v/u/en-US/xapp052).
Exact original dissolve permutation and indexed-color bit-plane behavior
remain unverified; these tests establish timing and deterministic presentation,
not pixel parity with every original effect. Changed-area bounds use the
changed pixel rectangle, which can differ from the original dirty-sprite
rectangle around transparent padding. Effects 47–48 currently fail explicitly; none occurs in the selected games'
recovered transition requirements. Required checkerboard and diagonal strip
effects are included in the source audit and native intermediate-frame tests.

Early Director projectors can embed the playback engine in the executable.
The module recorder also retains mapped executables under the private original
installation when no DIRAPI/IML32 DLL exists. The selected Löwenzahn 1 launcher
contains Director 5.0.1r26; Löwenzahn 2 contains 6.0.2r32. Their pinned recipes
select the original 32-bit launchers and an optical namespace from the selected
ISO. Löwenzahn 1 declares a 256 MiB legacy RAM/swap report through a private,
read-only `/proc/meminfo` mount: the old executable otherwise adds two large
legacy memory counters into a signed overflow and rejects the machine as
having less than 3 MiB available. This changes Wine's reported environment,
while the original executable bytes remain unchanged. The generated report's
hash and reported totals are recorded separately from the actual container
memory limit and process affinity (both remain at host defaults).

Synthetic probes explicitly choose their FileIO notation. Ordinary probes use
Xtra object methods; `-- director64: fileio-functions` selects the source syntax
required by Director 6; `-- director64: fileio-xobject` selects classic XObject
calls where a compatible FileIO module exists. Completion is injected before
the matching close/dispose call and its interface is recorded as `io_mode`.
`-- director64: full-script` preserves explicitly authored event handlers;
without that first-line marker the existing startup wrapper is retained.
A missing result or completion marker remains an unsuccessful experiment.
The bundled Löwenzahn 1 FILEIO.DLL is 16-bit and cannot instrument its 32-bit
launcher; successful launch after the memory repair is not a successful D5
FileIO or palette experiment.

Palette transitions and high-color output
----------------------------------------

The previous compositor substituted a full-stage RGB fade for palette animation.
That invented black/white flashes at the default high-color display depth. It has
been removed. Macromedia's [Using Lingo, Version 4, chapter 4, p132](https://macos.retro-os.live/index.php/downloads?catid=183&id=16568&m=0&task=download.send)
documents palette transitions as a 256-color display effect, absent in thousands
or millions of colors. The later [Director MX2004 Using Director, p154](https://dit.uoi.gr/files/director_mx_2004using_director_compressed-151-350.pdf)
also explains that 8-bit bitmap palette mismatches are confined to 256-color
systems. Selecting that rule for the intermediate D5/D6 engines is an inference
from these primary manuals. The selected D6 6.0.2r32 engine reports depth24 under
Wine8, but our experimental MIAW baseline remained black; one activation variant
crashed the original. Neither is a successful original pixel comparison. We do
not use them as visual evidence for a no-op. The native palette test verifies that
high-color score commands do not paint an invented stage overlay, while attempted
8-bit interpolation fails with a specific diagnostic. The selected 8-bit Garden
port has no recovered palette interpolation requirement. Authentic indexed fades
and their timing remain unqualified, rather than being called implemented.

Text transport and byte operations
----------------------------------

Package and host text uses UTF-8. Character indexing, count, offset, comparisons
and edits decode that representation, so German umlauts do not occupy two Lingo
characters. `numToChar` and binary FileIO reads retain byte strings with explicit
lengths, including NUL. Concatenation preserves the authored Western byte
encoding when either operand is raw; assignment to a displayed member converts
that byte text to UTF-8 once. The same boundary preserves authentic desktop CAR
files without changing image headers or the recovered manual UTF-8 encoders.
`test_lingo_encoding.c` exercises both representations, mixed text, byte-level
edits and collection across all seven build profiles. Member chunk writes and
deletes retain owner identity and carry formatting runs through their splice;
`test_text_splice.py` runs the real compiler/package/VM with frequent collection.
Non-BMP text and other historical platform encodings have no original-player
qualification from these Western source cases.

The Deutsch controller is a separate movie context with shared globals and heap
objects, independent score timing, persistent member state and bounded startup
initialization. Its recovered launcher and common scripts require synchronous
interface initialization, immediate forget/recreate, and a hidden running score.
[Using Director MX2004, chapter18](https://www.manualslib.com/manual/389802/Macromedia-Director-Mx-2004-Using-Director.html?page=409)
describes simultaneous movie windows. The clean ScummVM reference revision
`41ac2b31847622d0662d22c03fe6979e3b43cfbc` independently corroborates separate
window stepping and transferring the active Lingo context for tell blocks;
its implementation was not copied. Support here covers the selected game's
single named controller and authored panel rectangle, rather than a desktop
window manager.

`test_windows.c` covers hidden score timing, bounded multi-budget startup,
shared object/member/range/image identity, nested tells, modifier keys, mouse
capture, clipped cached/uncached frames and lifecycle cleanup under ASan/UBSan.
The registered Deutsch journey now opens the statistics panel with the authored
Control+Shift+Q shortcut after login/class/room/exercise navigation. It requires
the controller's own score sprites, populated fields, a continuing clock, zero
script alerts and a changed rendered frame. This is source-driven portable
validation, not an original Director10 or physical Android TV comparison.
The same journey uses the visible Sequence Info tab, task-number text field,
room dropdown and Go button to reach `TEST2CB1.DXR`. It requires the authored
`InitFields` handler's completed, nonempty answer ranges within the sentence,
visible editable answer fields and vector backgrounds with positive geometry,
and a visible Flash prompt with measured text height. This covers the previously
missing font variants, tracking and live vector geometry on that concrete route;
entering the movie alone does not pass the check.

Single-player policies are checked by six source-free compiler-to-VM fixtures,
the ordinary 23 journeys, and strict alternate-entry source components. The
components skip `START` and establish bounded activity behavior, rather than
complete input-driven playthroughs: Mucklas race and battleships retain one
human and one computer, and ball retains one human and two computers. Their
human-opponent controls are hidden and inactive; Shift+2 cannot activate the
ball game's second human. The ordinary Optik quiz route and alternate-entry
pinball reach the authored single-player name screen; telephone reaches its
single-player setup after the retained introduction. These policies preserve
saved profiles and historical scores. The ordinary journeys separately check
profile persistence and reboot/reload paths; the component checks do not replace
those checks or original-projector comparisons.

`director64 reference --game loewenzahn-2 --experiment string-bytes-dsix`
corroborates the byte boundary with the original embedded 6.0.2r32 engine under
Wine 8. The ASCII-only probe observes `length(numToChar(n))=1` and the unchanged
character code for 0, 128, 164, 195, 223, 228 and 255. Concatenating bytes 195/164
has length 2 and retains both codes; the ä/ß/Euro byte triple has length 3.
The result includes the completion marker and the mapped executable version/hash.
This is an original-player numeric experiment under Wine, not a native Windows
or projector-display qualification.

Classic field boxes and chunk expansion
--------------------------------------

`text-color-values` verifies original 8.5 color getter types: a member or character
`.color` is RGB; `.foreColor` is an integer palette index. For synthetic
RGB(17,34,51), the tested original returns 239; setting a character's foreColor 255
changes only that character to black. Mutable/nested getters now read the same
live run data that rendering and chunk splices use.

`text-field-chrome` and `text-field-position` mutate only the existing classic
field 7 in the private debug movie. Unlike a new modern Text member, it supports
field-only chrome. Under 8.5.1r104/Wine 8, Arial request 12 yields lineHeight 15;
word wrapping changes a 40-pixel-wide two-row logical rect from 30 to 15 high when
turned off. Margins 0/2, borders 0/1 and box shadows 0/2 leave that logical rectangle
and character positions unchanged. The compositor keeps chrome outside the text
rectangle, retains exact recovered background RGB and shares geometry with hits.
The private prefix substitutes Wine Liberation for the Arial request; those row
numbers are observations of that environment, not proof of native Arial metrics.
The separate `text-field-lines` probe records this distinction at four sizes and
an explicit 32-pixel line-height override. The native chrome contract verifies
source settings, pixels, logical bounds, scrolling row selection and equality of
cached/uncached rendering. Primary box-property scope is documented in
[Macromedia Using Director MX2004, p178](https://dit.uoi.gr/files/director_mx_2004using_director_compressed-151-350.pdf).
The untouched `text-source-box-type` probe reports the same field's source
CASt type byte 2 as `#fixed`, with intrinsic rect 145 by 15 and pageHeight 48.
Source box descriptors therefore need the viewport and content distinction
before any script changes a property.
The `text-field-source-types` experiment uses Deutsch's actual TEST2CB1 fields
under its original Director 10 engine. The launcher advertises 10.1r11; loaded
DIRAPI/IML32 identify 10.1.1r16. Under Wine 8, six untouched fields with source
type byte 3 report `#limit`, wrapping enabled and zero margin/border/shadow.
The fourth mode limits keyboard input to the field's box; a script can still
assign overflowing text. Package type values distinguish adjust, fixed, scroll
and limit independently from the source byte ordering.

The controller's hidden task-information update also requires a native checkbox's
`hilite` property. Recovered button kinds use existing member fields; mutable
checked state occupies an independent GC root rather than a text-field slot.
The source checkbox handler marks data edited and relies on the native control
to toggle before mouseUp. Native regressions check that ordering, release outside,
radio selection, push-button feedback, direct edits and collection. The separate
pixel regression covers all three portable controls, labels, state changes and
cached/uncached equality. Its source checkbox has logical text width -2 but an
authored 16-by-16 sprite; that value must not become a 65,534-pixel allocation.
Original 10.1.1r16 constructor experiments under Wine confirm button types and
default false / mutable true-false hilite values. Portable control appearance is
not an original Windows theme pixel comparison.

`text-field-types` also distinguishes getter types: the existing classic field
returns strings for fontStyle and alignment, whereas a modern Text member
returns a style list and an alignment symbol. `text-large-spacing` confirms that
tracking -1000 is an actual negative advance, not an absent-value sentinel.
The selected Deutsch TEST2CB1 source contains that value. Hosts retain negative
coordinates and saturate bounded hit-box transport rather than wrapping distant
positions back onto the stage. In `text-spacing-inheritance`, tracking also
changes the advance of ASCII spaces; this Director behavior is measured
separately from the underlying Paige manual's character-extra description.
Whole-text replacement inherits the first character's tracking: mixed 3/-2
runs become a uniform 3 after replacement. The runtime retains that value for
both recovered source runs and later character edits, including a source -1000
run that previously lost its spacing after a script assigned new text.
The `text-hilite` experiment completed and confirmed the classic compound style
string `bold,italic`. Its Wine window remained black and global selection
indices stayed zero even after assigning a puppet field sprite. Those results
do not qualify selection indices or highlight pixels; portable selection tests
and the recovered dropdown route are separate evidence.

`chunk-expansion` corroborates original 8.5 gap writes with numeric byte lists.
Writing line 3 of EMPTY creates two carriage returns before the new text;
writing item 3 creates two commas. Writing char 5 of "ab" pads two spaces; writing
word 3 of "one" appends directly. The VM now preserves those distinctions.
This repairs the Deutsch controller's numbered dropdowns, which previously
concatenated all entries into one line. Native tests and the real compiler/VM
exercise the delimiter expansion alongside UTF-8/raw-byte handling and collection.
The controller also checks mouseLine against -1 when the pointer leaves a field.
The getter uses that documented outside-field result and counts logical Return
delimiters, consistent with the pinned ScummVM behavior and
[Macromedia's mouseLine reference](https://www.manualslib.com/manual/389805/Macromedia-Director-Mx-Lingo-Dictionary.html?page=397).

The Deutsch original-player recipe names the source's unchanged `Deutsch.dat`,
an x86 PE32 GUI projector despite its extension. Its separate launcher hash is
verified before Wine executes it; `.dat` files are never discovered implicitly,
and DLLs, PE64, console binaries and malformed headers are rejected. No executable
renaming or retail-byte patch is needed. The launcher and `proj.dll` advertise
10.1r11, while the actually loaded `DIRAPI.DLL` and `IML32.DLL` report
**10.1.1r16**. Reproduce the authored source-field probe with:

```sh
uv run --locked director64 reference --game lernerfolg-deutsch-1-2 \
  --windows-version win7 --experiment text-field-source-types
```

It reads actual `TEST2CB1.DXR` fields 49, 50, 56 and 73–75 before changing any
properties: all six raw CASt box-type-3 records report `#limit`, with their
authored rectangles, wrap enabled and zero margin/border/shadow. Subsequent
`#adjust`, `#fixed` and `#scroll` assignments report the assigned values. The
probe requires MX2004's explicit `window().new(name)`; `window(name)` returns
VOID for an absent window in this engine. The completed Wine8 experiment and
mapped DLL identities corroborate the fourth documented mode in
[Macromedia's MX2004 Scripting Reference, p671](https://eclass.hmu.gr/modules/document/file.php/TP194/drmx2004_scripting_ref.pdf).
This is original-projector semantic evidence under Wine, with no native Windows
or hardware claim. Completion records the output; this probe has no registered
automatic image or semantic comparator.

`--experiment native-button-types` uses that same original10.1 recipe and creates
authored push-button, checkbox and radio-button members in a safe source movie
window. All three report type `#button`, their assigned `buttonType`, initial
`hilite=0`, then exact `1,0` hilite updates. The completed probe corroborates the
runtime checked-state default; it does not claim that the original controller's
startup or pixels were compared. The [MX2004 Scripting Reference, p798](https://eclass.hmu.gr/modules/document/file.php/TP194/drmx2004_scripting_ref.pdf)
also documents the unchecked default. Clean ScummVM41ac2b3's text-cast decoder and an
audit of 164 selected native-button records independently identify the BE16 kind
after the 28-byte classic descriptor. Source type7 records now retain that kind
through the existing MOVI shape/filled fields, including Deutsch's empty-label
`TaskInfo_UseIntest` checkbox. No game artwork or retail bytes are rewritten.

`--experiment vector-defaults-dten` observes a new native vector shape in that
same original10.1/Wine environment: empty `vertexList`, rect(0,0,320,240),
stroke width1, fill RGB(221,221,221), and closed0. The completed getter probe
does not support inventing a default four-vertex rectangle. A source handler
that expects four vertices must receive them from its authored template or
initialization; constructor defaults and recovered shape data are separate
requirements.

The input runtime is single-player. The source-free `input-selftest` uses the
production browser controller selector and cursor policy in Chromium: an extra
controller cannot generate game/menu actions, menu presses remain consumed until
release, disconnect selects a replacement, and standard OS cursor roles suppress
the software glyph. Its gamepad samples are synthetic, so this is component
validation rather than physical gamepad, Android PointerIcon or original cursor
pixel qualification. Native input/compositor tests cover button release on
disconnect, absolute journey compatibility, one cursor's restored pixels, and
source bitmap/mask/invert fallback. Existing `pad ticks x y buttons` recordings
remain valid; indexed controller samples are rejected.

Mucklas KR's source direction helper returns a point that its driver negates.
Geometric unary negation now preserves point/rect identity and returns an
independent value. This agrees with ScummVM's array/geometry negation behavior
at clean revision `41ac2b31847622d0662d22c03fe6979e3b43cfbc`; no implementation
code was copied. A source-free compiler-to-VM regression executes the helper
call, negation and coordinate mutation with collection between small budgets
on D8 and D8.5. Numeric contracts check both coordinates, source independence
and rectangle identity under ASan/UBSan across all seven runtime profiles.
These are source/reference and runtime checks, not original-projector parity.

## Space camera recovery

The camera repair in `loewenzahn-4` uses the recovered D7 branch targets.
The collection loop ends at offset 847 and the tell ends at 856. The
picture copy, window disposal, scoring and photo numbering follow the
tell. The cockpit journey holds the shutter for 120 ticks and checks that
the camera window is gone and the next slot is four. This is a converted
game replay. No original-projector comparison was made for this journey.

## Gameplay regressions observed under Wine

These synthetic inputs live in `tools/reference`. Use the local retail
edition and run `uv run --locked director64 reference --game GAME --windows-version win7 --experiment NAME`
with the experiment's file stem. The observations below are from Wine 8.0.
Native Windows and Android TV still need separate checks.

For the following four experiments, add `--unmodified` to that command.

* In `loewenzahn-5`, LWENZAHN.EXE loaded DIRAPI and IML32 8.0r187.
  `marker-positions` sorts a property list with keys 1, 40 and 80.
  Queries at 1, 23, 40 and 100 give `findPos` results 1, VOID, 2 and VOID
  and `findPosNear` results 1, 2, 2 and 4. A list prints VOID as `<Void>`.
  The missing key between two markers is the case that matters when
  advancing an encyclopedia page. ScummVM's property-list lookup also
  returns VOID on a miss (`engines/director/lingo/lingo-builtins.cpp`,
  clean revision `41ac2b31847622d0662d22c03fe6979e3b43cfbc`).
* In the same D8 player, `cursor-pair` opens the FZ movie and sets the
  sprite cursor to 4 before each assignment. A missing first member
  paired with a bitmap mask reads back as -1, as do two absent members.
* In `loewenzahn-8`, `cursor-void` opens a movie window and reads back
  4 before assigning VOID and integer 0 afterwards. LOEWE_8.EXE advertises
  8.5.1r102. Both this player and `loewenzahn-7` (LOEWE_7.EXE 8.0Gr187)
  loaded DIRAPI and IML32 8.5.1r104. The experiment ran in the former.
* In `loewenzahn-7`, `stream-clock` plays the first recipe narration on
  channel four. All three samples during startup showed a busy channel
  with float currentTime 0.0000 and float endTime 86935.5078. The startup
  experiment establishes the types only. The port uses the host's whole
  milliseconds and preserves both as floats, so dividing the two can
  produce fractional progress. The native test checks 750 / 3000 = 0.25.

The following probes use the standard command above.

* For `findus-garden`, `mixed-relations-dsix` ran in START32.EXE 6.0.2r32.
  Numeric strings compare numerically with a number. For example, "12" is
  greater than 2. A trailing space changes that result to less than 2.
  Empty text sorts before zero and compares unequal to it.
* For `findus-circus`, `indexed-image-readback` wrote all 16 indices of a
  four-bit System Win image. Reading each pixel returned its original
  index both as a palette color and as an integer. A 32-bit copy returned
  RGB. PF2.EXE 9.0r383 loaded PROJ 9.0r371 and IML32 and DIRAPI 8.5.1r104.
  The port recovers indices for unmodified assets with unambiguous palette
  metadata and exact RGB555 matches. It keeps RGB fallback for other cases.
* For `findus-birthday`, `sprite-location-void` set a live sprite to
  point(14, 21), then assigned VOID. Both readings returned point(14, 21).
  PF3.EXE 9.0r383 loaded PROJ 9.0r371 and IML32 and DIRAPI 8.5.1r104.
* For the chess probes, use the same Birthday host. The Fritz launcher
  stopped at its disc prompt during synthetic startup. In the private
  reference session, copy the local Fritz SUMO.X32, ACKER.X32 and THRON.X32
  to the installed game's XTRAS directory before launching PF3.EXE.
  Run `variant-engine`, `variant-engine-moves`, `variant-engine-edge` and
  `thron`. The Rust variant tests check the reported moves, turn codes
  and endings. For example, in the supplied Thron position d3 to d4
  reaches the white throne and returns ENG_INFO_BLACK_MATE. A subsequent
  run preserves the terminal reply. The port rotates through sampled
  starts and uses bounded search. Opponent choices can differ.

* For the captured material display, put the local Fritz ENGINE.X32 in
  the same Birthday host's XTRAS directory. Run `captured-pieces` and
  `captured-promotion-two`. These synthetic FileIO observations used
  Wine 8.0 with the loaded Birthday DLLs above. The initial result was
  `0,,0,`. After e4xd5 and the black queen's recapture, the tray read
  `1,N,1,T`. The white en passant capture after a new game gave `0,,1,T`.
  The reduced position started at `29,KKLLMMNNNNNNN,39,PQQRRSSTTTTTTTT`.
  The original engine reported a rook promotion for the probe's `a7a8q`
  and the tray changed to `25,KLLMMNNNNNNNN,39,PQQRRSSTTTTTTTT`.
  The native test uses the port's UCI move `a7a8r` to check the same
  resulting material. Promotion selection itself differs in this example.

The same-score play regression checks that a sprite event returns to its
original page after printing. Frame scripts resume on the following frame.
The print checks distinguish independent paper margins from ordered image
coordinates. DirectMedia volume uses the recovered decibel values and the
mixer's 0 to 255 linear gain. The video journey checks uninterrupted playback
and the native test checks the gain. In Workshop, a Director 6 sound channel
addresses a shape when leaving the feather game. The test checks a diagnostic
and preserves active audio. These are port regressions. For comparison we
consulted the clean ScummVM checkout at
`41ac2b31847622d0662d22c03fe6979e3b43cfbc` for `func_play`, the PrintOMatic
interface and score sound handling. Its PrintOMatic method is a stub.
Original projector playback of these four cases remains unverified.

The timeout regression checks a 4 ms period over a 60 Hz service tick.
The port consumes elapsed periods and limits catch-up after a pause.
This is a scheduling choice tested against the lesson animations.
ScummVM `41ac2b31847622d0662d22c03fe6979e3b43cfbc` was consulted for
sprite messaging and timeout behavior in `engines/director/lingo`.

The `void-index-assignment` probe checks the failure seen when a trophy
shortcut runs in a hall without a matching lesson. Under the Birthday
host above, the private FileIO log recorded the lookup and successful
assignment for the existing lesson, followed by `before hall missing=1`.
Neither the line after that assignment nor the final completion marker
appeared. The runner reports an incomplete experiment. This isolates the
missing-value operation without asserting that the full Fritz projector
displays the same error text.
