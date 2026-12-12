# Working in this repository

Commit directly to `main`. History is a linear series of direct commits; do
not open a branch for a change. If a change already sits on one, merge it back
with `git merge --ff-only` and delete the branch.

Never commit game media, files extracted or converted from it, APKs, web
builds, captures or links to them. Retail media stays under the ignored
`media/`, generated output under the ignored `build/` and `dist/`.
Machine-specific settings go in ignored `*.local.toml` files.

# Repository map and checks

- `compiler/` — Rust converter (`director64-aot`): ISO/ZIP, analysis, media, Lingo compiler, package writer (`ports.rs`).
- `runtime/` — C engine (`lingo/`, `director/`, `flash/`, `compositor/`, `session/`, `interaction/`, `storage/`, `package/`).
- `platforms/{android,web}/` — Android TV host (JNI + Java) and standalone web app (Emscripten glue + JS + Node probe).
- `src/director64/` — Python CLI, conversion driver, shared runtime build metadata (`runtime_build.py`), platform builds (`android.py`, `web.py`), `repair/`, and `validate/` (`uv run --locked director64 ...`).
- `games/<slug>/` — Per-game `game.toml`, `host/source-policy.json`, journeys, and tests.

Development checks (source-free):
- `mise run check` — builds `compiler/`, runs `ruff`, `pytest`, Node tests, native C tests, Android host tests, and `cargo test`.
- `mise run test-native` — native C runtime contracts (including Clang `-Werror -pedantic` checks).
- `runtime/lingo/names.txt` is the source of truth for interned Lingo names; regenerate `lingo_names.{h,inc}` with `uv run --locked python -m director64.names` (updates the package ABI digest).
- Keep `[[convert.patch]]` entries hash-pinned (`source_sha256` or `calls`).

# Director behavior and references

Implement the behavior of the selected Director version (`director_version` in
`games/<slug>/game.toml`: D5, D6, D7, D8, D8.5, D10), including features
missing from other players. Use original-projector experiments, contemporary
Macromedia/Adobe documentation, and recovered game requirements to resolve
ambiguities. Keep synthetic experiments reproducible and record the projector
version, input, expected output, and execution environment. Wine results are
original-projector evidence under Wine, not native Windows validation. Check
loaded runtime DLLs as well as the launcher: a thin projector executable can
advertise a different Director version from its actual playback engine.

For Director/Lingo behavior and recovered score formats, consult a local
checkout of [ScummVM](https://github.com/scummvm/scummvm) (`engines/director/`:
`frame.cpp`, `score.cpp`, `lingo/`). Check its revision and worktree before
relying on it and cite the commit. ScummVM is GPL: consult it for format facts
and behavior only; never copy its code. ScummVM agreement is distinct from
original-projector comparison or Android TV validation.

Capability failures protect builds while implementation is incomplete; they do
not count as implementing the rejected feature. Replace silent success with
actionable diagnostics, then implement and test the required behavior.
