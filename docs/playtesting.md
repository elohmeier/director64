# Reproducing a manual playtest

Keep recordings under the ignored `build/` directory. They can contain names,
typed text, initial save data and game images. Use a disposable player profile.
The recorder works locally and writes a report only when asked. Sampling and
event logging add work, so use ordinary playback to measure performance.

## Mark a glitch in the browser

1. Run `uv run --locked director64 web --game findus-birthday --serve`.
   Append `?record=1` to the player URL before starting.
2. Play normally. Press **F8** when the glitch occurs, describe what you
   expected, and save the download as `build/glitch.playtest.json`.
   Cancel the prompt to discard the mark.
3. Keep the report with the affected edition. The input log starts at boot.
   The report includes the random seed, calendar date, sparse initial save,
   state at the mark and up to 25 recent JPEG canvas samples at 200 ms intervals.

## Mark a glitch on Android

Use the [isolated validation APK](android.md) on a test device. Start a fresh
activity with recording enabled. With one connected test device and the
Birthday validation package installed, run

```sh
pkg=org.director64.tv.findus_birthday.validation
adb shell am start -n "$pkg/org.director64.tv.GameActivity" --ez record true
```

While the game is active, mark the symptom. Choose a new token per report.
The worker pairs the recording and state on one tick. The UI writes the
result asynchronously to app-private storage.

```sh
adb shell am broadcast -a "$pkg.OBSERVE" -p "$pkg" --es token glitch1 --es expected piano_should_play
adb shell run-as "$pkg" ls files/validation/glitch1.json
adb exec-out run-as "$pkg" cat files/validation/glitch1.json >build/glitch.playtest.json
```

Wait for the file to appear before copying it. Successful PixelCopy requests
add up to 20 recent 320×240 surface images, roughly four per second.
The observations exclude system overlays and may be absent on a paused or
unavailable surface. Production builds have no observation receiver.

## Replay and reduce

Build the web player for the same source, including for Android reports.
Web recordings also require the same converted package. Reports with missing
input, different save sizes or external document operations cannot be restored.

```sh
uv run --locked director64 playtest --game findus-birthday build/glitch.playtest.json
```

Two instrumented probes compare logical events, execution features, state,
per-tick frame hashes and requested audio. An ordinary probe receives the
original commands unsplit and checks state at command boundaries. The report
separately compares retained simulation events from the mark, excluding host
paint cadence and coverage-only draw and score data. A ring holds 8,192
events. Inspect `recording_discarded_events`, `discarded_events` and
`complete_replay_trace` before using the earliest observed difference.
`changed_at_mark` identifies state fields that differ from the recording.

Use `--symptom` for the **observed incorrect state**. For example, if playback
unexpectedly quit in a specific movie, supply both fields. The expected
result in the F8 prompt is a note for the person investigating.

```sh
uv run --locked director64 playtest --game findus-birthday build/glitch.playtest.json \
  --symptom '{"movie":"R0021.DXR","quit":true}' --minimize
```

A typed partial match must hold at both the original mark and the repeatable
replay. A recorded script alert supplies a default symptom. Without a symptom
the command checks replay agreement and leaves reproduction unconfirmed.
Minimization deletes commands and rechecks the reduced case across probes.
Results live in `build/<game>/<source>/playtests/<digest>/summary.json` and,
when shorter, `min.playtest.json`. The latter contains only the symptom as its
mark. Use the original report to investigate presentation or timing.

For a real defect, add a small synthetic runtime test and a reachable journey
asserting the intended outcome. Before fixing it, pass `--regression` with
the failing journey's `report.json` alongside the original symptom. The
companion replay must fail and finish in the matching state. The per-edition
ledger counts unique reports that have ever reproduced or been caught, even
after a fix. Use `--no-track` to exclude smoke tests and minimized cases from
these rates.

A matching state cannot certify pixels on a TV, host decoding or audible
output. Review the recent images and use [browser, PCM and projector checks](validation.md)
for those symptoms. Preserve the mark privately and commit only synthetic
tests or authored assertions.
