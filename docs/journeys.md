# Game regression journeys

Every supported or experimental port registers a default suite in
`games/<slug>/journeys.json`. CI checks this against the game catalog, so
adding a port without a journey fails the media-free tests. Actual gameplay
runs locally against the owner's web builds and converted disc data.

```sh
uv run --locked director64 journey --game all --list
uv run --locked director64 web --game loewenzahn-6
uv run --locked director64 journey --game loewenzahn-6
mise run test-journeys --output build/journeys/current
```

Build each selected game's web player first. A missing build fails that
game and the suite continues. `--source` selects an edition for one game;
`--game all` uses every game's default edition. A run starts with erased
saves; explicit reboots retain that session's saves and never touch the
browser's or Android player's saves.

## Movie visit coverage

Run the default journeys, visual routes and optional per-game `breadth.json` cases on verified web builds. Each extra case follows the journey format and needs a labeled outcome check. A resolved case is replayed from the entry movie with rendering and coverage diagnostics enabled. The checked-in cases exercise selected regressions. Reaching the full campaign percentage also requires local player inputs.

```sh
mise run build-web-all --workers 4
uv run --locked director64 breadth --game all --jobs 6 --minimum 95 --minimum-clean 95
```

The percentage uses distinct game and movie pairs. All converted DXR, DIR and DCR scores in each selected port's default edition count toward the denominator, including alternate launchers and platform variants. The 20-port inventory has 744 movies, so the 95% threshold is 707. A visit requires a returned playback state, an executed score span, or a sprite draw from the movie's own score. A shared cast, asset request or failed attempt to enter a movie earns no credit. The report lists movies seen only through draws separately. Sessions from plans covering `keyboard-shortcut` are tagged as shortcut routes. Offscreen window snapshots are listed under `window_pictures`. The snapshot event alone earns no credit. Handler counts use the defining movie or cast, cast name, member, script type and handler name.

Include additional local player inputs with `--inputs DIR`, organized as `DIR/<game>/*.json`. Use `--inputs-only` to replay just those files. These inputs stay private. Each JSON object contains `date` (ISO calendar date) and `commands` (a list of ordinary probe player commands). Optional fields are `source` (edition SHA-256), `seed` (default 42), `shortcut` (true when using a built-in game shortcut) and `expect` (a final journey assertion). A reboot retains the current session's saves. Each input starts with erased saves. Movie selectors, injected saves and arbitrary probe commands are rejected.

Results go to `build/validation/breadth` by default. Choose a fresh directory under `build/` with `--output` to retain independent runs. The summary distinguishes visits, movies reached on at least one error-free route, movies seen only with declared shortcuts, handler hits and assertion results. A failed route retains credit for visits already observed. The optional `--minimum-clean` threshold (default 0) counts a movie only when at least one full replay that reached it finished without alerts or errors. A later successful replay does not erase the earlier failure. The expectation counts are per session. A passing session must satisfy its intermediate checks, any requested controls and the endpoint, including the resolved movie, frame and tick. A runtime failure that prevents a required assertion from running counts as a failed expectation. The command exits unsuccessfully if either threshold is missed, a selected port has no replay, or any plan, assertion or runtime check fails. A successful visit alone establishes neither activity completion nor parity with a retail projector.

### Checking the effect of an action

A resolved journey keeps each reached `expect` and `wait` in the private input's
`checks` array. Each check has a `label`, an `expect` object and two command
counts. `before` is the state before the action starts and `at` is the state
at which to check it. Zero means boot. For a click, change comparisons span
the approach, press, release and settling period. Use `commands` to group
several player inputs into one action, such as a drag. A failed check reports
its label and command number. A final `expect` alone retains the older
last-command semantics.

```json
{
  "commands": ["step 15 400 300 1", "step 10 450 330 1", "step 30 460 340 0", "step 60 100 100 0"],
  "label": "stroke-committed",
  "region": [410, 300, 439, 336],
  "expect": {"frame": 166, "changed_pixels": {"gte": 20}},
  "control": "changed_pixels"
}
```

The example checks the stroke interior away from both cursor positions.
The rectangle excludes the right and bottom edges. A pixel counts when any
RGBA channel changes by more than 12. Set the plan's `stage` to its actual
width and height if it differs from 800 by 600. For a whole-frame change,
use `"frame_sha256": {"change": "changed"}`. Captures are temporary and
excluded from the input stream.

Use `control` to name the expectation that must fail without activation.
After the normal run passes, `breadth` repeats the prefix from boot with the
same date, seed, motion and timing. Group one complete click, drag, controller
button or matching key press and release in the labeled action. For a held
key, use neutral pointer steps between its press and release. A control
omits the activation while preserving the number of command boundaries.

```json
{
  "label": "walk-into-fog",
  "commands": ["key 126 30 1", "step 120 400 320 0", "key 126 30 0"],
  "expect": {"globals.gcam": {"property": "y", "change": "increased"}},
  "control": "globals.gcam",
  "control_expect": {"globals.gcam": {"property": "y", "change": "unchanged"}}
}
```

Here the camera must advance only while walking. Both observations must
include a numeric top-level `#y` property. A missing value makes the result
inconclusive. Use a later checkpoint to check that movement stops.

The control must pass earlier checks, start in the same movie, frame and
tick, and end in the same movie and tick as the normal action. By default
the end frame and all other expectations must match too. Use
`control_expect` to require a specific alternative for the controlled
field and any other affected expectations. For example, the Löwenzahn 7
piano stays ready on frame 24 with the wrong-answer list intact and the
feedback channel idle when the click is omitted. A click must reach frame
17, consume an entry and start feedback. Alerts, crashes and unexpected
scene changes invalidate the control. Controls contribute no coverage.

### Keeping reported defects across builds

```sh
uv run --locked director64 regressions --game loewenzahn-4 --inputs build/validation/findings
uv run --locked director64 regressions --game all --jobs 4
```

Supply one or more `--inputs` roots with the same per-game layout as breadth.
Use a separate directory for each campaign. The command keeps a private copy
under `build/validation/regressions/<game>/cases`, keyed by edition, calendar,
seed and player inputs. Reimport a case with an added `checks` array to give
it a specific outcome. Conflicting checks are rejected. Each run verifies
the web build before and after replay, writes a timestamped report and
updates `latest.json`. With no inputs it replays the stored cases. Here
`--game all` selects games with cases. Keep this directory when cleaning up
old campaigns.

| Status | Meaning |
| --- | --- |
| `failing` | A runtime failure, script alert, failed check or invalid control occurred. Compare the current failure with the recorded symptom. |
| `unverified` | The replay ran cleanly but has only navigation or timing checks, or no assertions. |
| `asserted` | The replay passed with at least one assertion beyond movie, frame, tick, quit and error count. Review whether that assertion covers the reported symptom. |
| `regressed` | A case that previously reached `asserted` now fails. |

The command exits successfully only for a nonempty suite of asserted cases.
The history records Node/Wasm results separately from original-projector and
device evidence.

### Exploring a reachable interaction

Use [checked gameplay exploration](fuzzing.md#checked-gameplay-exploration)
to vary hover timing, move between answers repeatedly and submit a response.
For a random walk from a recorded quiz session, run the fuzzer with the
hover invariant enabled.

```sh
uv run --locked director64 breadth --game loewenzahn-4 --minimum 0
uv run --locked director64 fuzz --game loewenzahn-4 --strict-alerts \
  --prelude build/validation/breadth/loewenzahn-4/breadth-quiz-rollovers.json \
  --model games/loewenzahn-4/invariants.json --require-model-coverage \
  --seed 7100 --episodes 8 --actions 35
```

An `on_hover` invariant checks two consecutive pointer samples with the button
up in the same movie. Both states must meet `when`. This excludes the first
release after a press. The quiz checks that the remaining question list stays
unchanged across rollovers. The coverage requirement fails if the rule never
runs.

## Handler execution and outcomes

After conversion, run the native unit probes on a POSIX host with Rust and a C17 compiler. Optionally supply one or more `--player-report DIR` arguments pointing to breadth results from current web builds.

```sh
uv run --locked director64 handler-coverage --game all --jobs 6 --minimum 95 \
    --player-report build/validation/breadth --output build/validation/handlers
```

The full inventory includes every packaged handler in the selected ports, including external casts and authoring callbacks. The tool verifies the conversion receipt and matches the full identities in the program against the package loaded by the production runtime. Across 44,417 handlers, 95% requires 42,197 distinct targets. Only a verified target on the VM stack that executes at least one instruction earns unit execution credit. Discovery, attempted dispatch, setup failures, crashes and duplicate calls earn no extra credit.

Each call runs in a forked process with seed 42, the replay clock set to noon on 2027-01-01, no host services and a 50,000-step budget. The driver tries an authored behavior placement where available, with up to three argument vectors inferred from calls, parameter uses and defaults. It can retry on frame one or after a startup tick. If no attempt returns or yields, it also tries one tick in the configured entry movie with package registry lookup before loading the target placement. This last jump is synthetic and earns only unit execution credit. Isolated calls can bypass movie initialization and receive synthetic instances. Missing globals, windows and game progress can all cause errors. Investigate these with player replays before treating them as engine bugs.

- `executed` counts handlers that ran, including those that later failed. `returned` counts those with a normal return in at least one attempt. Among the rest, `yielded_only` counts those that suspended at least once and `other_executed` covers errors, aborts and exhausted budgets.
- `checked` counts distinct handlers compared against expectations from the converted program. Empty handlers and constant scalar returns must complete with the expected type and value. For explicit list and property list returns the check covers type and length when they complete.
- `player` counts separate hits from clean, verified breadth replays. With no reports it is zero. `player_or_returned` is the union of those hits and normal unit returns. Neither unit results nor inferred arguments enter the movie visit score.

The `failure_groups` summary counts each handler that neither returned nor yielded once, using its first executed diagnostic. Each group has an example identity and a count of the same handlers seen in clean gameplay. `other_in_player` totals that overlap. A player hit can exercise different branches and has no bearing on whether the failing unit input is valid.

The `dispatch` section asks whether the requested player percentage is possible under the current runtime's dispatch rules. It never credits a handler or changes the denominator.

- `no_path` lists handlers outside the call graph rooted in player events, runtime callbacks and compiler-generated calls. The graph follows ordinary calls, methods, explicit message selectors, primary input scripts and timeout callbacks. A name keeps every matching handler across the game, regardless of receiver or cast. The extended profile reports Projector for the run mode, so a branch restricted to Author cannot run.
- `no_score` lists plain Director 6 behavior exit-frame handlers without a matching score script in any decoded delta. This check requires a profile without the extended or full engine, no Flash or linked movies and no explicit call to that event. A matching file and member number in any cast keeps the handler.
- `unresolved` lists callers with computed selectors the analysis cannot bound. `conflicts` lists player hits that contradict the analysis. Either finding cancels all exclusions for that game.

`player_upper_bound` subtracts only these two disjoint sets of exclusions from the inventory. This model can retain handlers that gameplay will never reach. Keep the roots and selector rules in `validate/dispatch.py` current when adding runtime callbacks or compiler-generated calls. Review any conflicts before relying on the bound.

By default, the minimum percentage applies to unit execution. Use `--metric returned` for normal unit returns or `--metric player` for gameplay hits alone. The command fails if the selected percentage falls below the threshold, a child exits on a signal, a required scalar result is missing or a check mismatches. The summary and private per-game case reports under `build/` retain separate outcome counts and diagnostics. Inspect these even on a passing run. This gate establishes neither player reachability nor original-projector parity.

For comparison, we consulted the Director event dispatch and Lingo `value` implementation in the clean ScummVM checkout at `41ac2b31847622d0662d22c03fe6979e3b43cfbc`. The photo editor regression tests the recovered behavior parameters and a rendered stroke in this engine.

### Replaying demonstrated player reach

Use `--metric reachable` to test how much of a previous player campaign a fresh suite reproduces. Keep the prior breadth reports and their inputs intact, then run the new campaign in a different directory on the same verified builds.

```sh
uv run --locked director64 breadth --game all --inputs build/validation/suite --inputs-only \
    --output build/validation/current --jobs 8
uv run --locked director64 handler-coverage --game all --metric reachable --minimum 95 \
    --witness-report build/validation/previous --player-report build/validation/current \
    --output build/validation/reachability
```

- `witnessed` is the fixed denominator. It counts distinct packaged handlers observed in prior player sessions, including those reached before an alert or failed assertion. Repeat `--witness-report` to combine campaigns. Each selected game needs at least one witnessed handler.
- `reachable` counts those same identities in current replays with an explicit passing endpoint, no alerts and no errors. The threshold is rounded up once across all games. Each report must match the build and its original inputs. Reusing the same report on both sides is rejected.
- `new_player` counts fresh hits outside the baseline. They cannot compensate for missed targets. Keep the current reports as additional witnesses for the next run. Per-game reports record both report digests and the exact witnessed, missing and new identities.
- `player / inventory` still gives the full-inventory share. The difference between `inventory` and `witnessed` includes unexplored paths. A passing replay gate says nothing about whether all possible interactions have been found. Check the separate breadth results for failing routes.

## Coverage

These are representative regression paths, not complete-game walkthroughs.
The existing deeper activity and regression scripts remain callable by name.
Coordinates and movie/frame expectations were checked against recovered
local score/Lingo data and rendered probe runs. They are implementation
regressions; none is an original-projector comparison or Android TV result.

| Port | Default journeys | Checked behavior |
| --- | --- | --- |
| Findus workshop | `hubs`, `profiles`, `garden` | Hubs and all 12 constructions; profile saves/reload; repeated visible farmyard animations |
| Willy Werkel cars | `full_journey` | Player creation/reload; part collection and dragging; car save, rename, reboot/load; certificate and native print request/cancel |
| Findus Christmas | `full_journey` | All 24 calendar doors and returns; day 16 drag/removal |
| Findus Mucklas | `full_journey` with activity; `train-station-soak` | Player creation/reload; clock victory, inventory reward/reload; ten simulated minutes in the reported train-station slowdown scene |
| Findus ghosts | `rainy-opening`, `player-yard` | Natural publisher reel and sustained rain/ghost films; publisher skip, name entry, player save, story to yard |
| Findus circus | `player-yard`, `puzzle-imaging` | Clown selection/save and yard; generate 16 masked puzzle pieces, drag/rotate all 15 movable pieces and require every slot to fill |
| Findus birthday | `player-registration` | Bedroom film loops, name entry, saved registration, room entry and sustained playback |
| Löwenzahn 1 | `full_journey` | Both complete intro clips, volume slider and retained settings, all nine menus/first topics and panorama returns |
| Löwenzahn 6 | `login-frog-video` | Profile selection, preferences, exterior navigation and frog video playback |
| Löwenzahn 7 | `login-piano` | Music profile, roof navigation, piano entry and key input |
| Löwenzahn 8 | `login-dog-registration` | Pet registration/save/reload; interactive dog-scene rollovers, encyclopedia/contents navigation, linked wolf video and pause/resume button state |
| Löwenzahn Advent | `countdown-wagon-desk` | Seasonal start, countdown exit, desk navigation and nutcracker interaction |
| Löwenzahn Optik | `wagon-laptop-topic` | Intro, desk, laptop, first topic menu, quiz entry and sustained playback |
| Lernerfolg Deutsch 1–2 | `full_journey` | Name/class selection, saved profile, room and exercise entry, Flash answer selection, Ctrl+Shift+Q statistics, controller task selection and TEST2CB1 field layout |

The six additional experimental adapters register these routes:

| Port | Journey | Route |
| --- | --- | --- |
| Findus garden | `guardian-garden` | Launcher, guardian selection, save generations, garden playback |
| Fritz & Fertig | `opening-player-screen` | Player folder discovery, name entry, story entry, save/reboot and profile resume |
| Löwenzahn 2 | `intro-wagon` | Launcher and QuickTime introduction to the wagon |
| Löwenzahn 3 | `opening-login` | Startup checks, QuickTime cast selection, profile save and wagon bedroom |
| Löwenzahn 4 | `rocket-login` | Rocket intro, skeleton profile, saved preferences and wagon exterior |
| Löwenzahn 5 | `opening-login` | Device checks, snail profile, opening story skip and wagon exterior |

The suite registers 25 default journeys across 20 games. The compatibility
workarounds and conversion limits are documented in
[additional-ports.md](additional-ports.md). Each route includes concrete
state expectations; startup alone does not establish activity coverage.

## Correctness and failure evidence

For actual-font images, animated sequences, mixed audio, original-engine
comparisons, renderer equivalence and Android input replay, use the additional
layers in [validation.md](validation.md). A passing rendered probe journey alone
does not establish those results.

Every suite uses the rendered probe: intermediate frames inside a multi-tick
command render too. Runtime/compositor errors, recovered script alerts,
unexpected exits, failed checkpoints and timeouts fail the journey. Unlike
fuzzing's separate alert policy, journeys do not tolerate script alerts.
Capability failures remain failures; the runner has no expected-failure
allowlist. Pointer, keyboard, editable text, pad input and save-preserving
reboots are allowed; arbitrary movie jumps or script/state injection are not.

Circus's scripted puzzle route reads its own filled-slot list and active dragged
piece through `inspect GLOBAL PROPERTY...`, a read-only production-probe query.
It checks that each observation leaves the game clock unchanged. Its saved replay
contains only player inputs; observations are retained separately. The cached
and fully recomposited executions of the complete solve also match per-tick
pixels, state and audio callbacks. This does not establish original-engine pixel
or audible-output fidelity.

The dog route skips Peter's opening through the normal interface before using
its hotspots. It exercises leash, bush and bird rollovers, opens the encyclopedia
and its contents, returns to the wagon, reenters and operates the linked video's
play/pause controls. Array indices in expectation paths such as
`/sprites/1/member` let it require both buttons' actual member changes. Registered
dog data must remain saved after these visits.

`--timeout` bounds each journey including all its probe sessions (default
600 seconds); timeout termination includes the process group. The runner
continues with other games and exits nonzero if any journey fails.

The output directory contains `summary.json` and
`<slug>/<journey>/<repetition>/report.json`, worker/probe logs, the journey's
replay/checkpoints, and per-session metrics. Each metrics session has a
`.commands.txt` file written **before** executing each command, preserving
the input that hangs or crashes, plus completed `.jsonl` measurements.
Reports identify the source SHA-256, selected repaired image where relevant,
build/package/runtime identity, plan hash, harness hashes and host environment.
Outputs stay under ignored `build/`; do not commit or distribute game traces.

Without `--output`, one game writes under its source's `journeys/suite/`;
all games write under `build/journeys/suite/`. Runs overwrite the selected
output, so choose distinct directories when preserving evidence or baselines.

## Performance gates

A rendered journey also checks deterministic bitmap scans, inverse-mapping waste
and sustained image-cache pressure whenever its runtime supplies work counters.
These gates do not need a timing baseline. `mise run test-performance` builds all
20 ports, requires counters and complete rendered coverage, applies Android's
image-cache budget and verifies final source freshness. See
[performance without a projector](validation.md#performance-without-a-projector)
for the limits and evidence scope.

A run without a timing baseline records measurements and marks its timing
gate `unbaselined`. To compare a passing port before and after a change:

```sh
uv run --locked director64 journey --game findus-workshop \
  --repeat 3 --output build/journeys/before
# Make the change and rebuild that game's web player, then:
uv run --locked director64 journey --game findus-workshop \
  --repeat 3 --baseline build/journeys/before --output build/journeys/after
```

Repeated runs compare median timings across independent cold processes and
the highest memory measurement across every repetition. Each repetition must
pass correctness and use the same edition, build, plan, harness, environment
and command stream. Individual reports and timing ranges remain available;
`median/report.json` contains the aggregate. Repeated baseline comparisons need at
least three repetitions and the same repetition count. A single run still
compares its individual report.

The default gate rejects more than 25% growth in total measured runtime,
boot time, command p95/maximum, or an individual scene's measured time, and more
than 10% growth in peak process RSS or Wasm memory capacity.
`--max-slowdown` and `--max-memory-growth` change these ratios (both at
least 1). A missing/failed baseline, different edition or repair, changed
journey, different host/Node environment or harness, or different command streams
cannot establish a passing comparison. Scene command counts must match.
Advent also requires the same local calendar date, since it takes seasonal
paths. No date or gameplay state is injected to bypass its calendar.

Measurements include rendering, asset loading and synchronous video decode
waits. Boot includes runtime/package startup. Per-command wall time and
Node CPU time are recorded; timing is attributed to the scene answering the
command. RSS includes Node and loaded packs; Wasm capacity is separate.
Decoder child-process CPU and RSS are not included in Node CPU/RSS.
Command p95 is **not frame time or FPS**: commands can advance different
numbers of ticks. Keep other host workloads quiet when comparing performance.

## Findings and remaining qualification

The 20 October 2026 host validation completed conversion for all 20 default
editions, then ran all 23 journeys three times for a baseline and three times
for a comparison: 138 passing rendered runs. All 23 median timing/peak-memory
comparisons passed the unchanged gates. This checks repeatability of the
current builds and establishes future baselines; it does not measure an
improvement against the previously failing builds. The full source-free
repository checks also pass. Media and generated evidence stay local.

The October 2026 audit found and fixed the registration, text, movie-path,
film-channel, FileXtra, palette-transition, stream-packaging and source-script
blockers exercised by these routes. Birthday now enters a room after saving;
the piano guard handles free play's empty task list; the dog name is stored as
text and restored after reboot; Lernerfolg enters an exercise and selects a
visible answer. The six new adapters convert and run their registered routes.

Best-effort substitutions remain explicit in conversion reports or runtime
traces. Palette fades use truecolor scene snapshots through black/white with
approximate timing. Text sizing/alignment work, while unavailable font faces
and fixed/adjust box differences retain the bounded native layout. The damaged
Löwenzahn 5 video uses a pinned packet discard and decoder concealment. Missing
Löwenzahn 6 narration is skipped by one pinned source patch. None of these is
claimed as recovered original output.

Rendered execution catches compositor errors but cannot prove pixel or
audible output matches the original. In particular, the linked dog animations,
Circus imaging puzzle, Ghosts masks/crop, Birthday text styles and palette fade
timing still need visual comparisons. Packaged streams now use their converted
audio durations instead of the probe's missing-stream fallback. The routes do
not establish completion of every activity or every save/reward path; the
matrix states their actual scope.

For Android TV qualification, follow each registered route on the target
device with diagnostics enabled, test the controller and text-entry path,
return/reenter its activity repeatedly, and keep a longer session running
in its busiest scene. Record service delivery, render costs, dropped time,
CPU/RSS and script alerts before/after the repeated visits, then restart and
verify the saves exercised by the route. A web benchmark cannot qualify TV
pacing, device memory, sound output, controller mapping or suspend/resume;
see [Android pacing diagnostics](android.md#pacing). Original-projector and
hardware qualification flags remain false in automated host reports.
