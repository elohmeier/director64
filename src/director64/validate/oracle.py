"""Automated differential Lingo micro-oracle suite.

Runs synthetic probes (`tools/reference/*.lingo`) identically against both
director64's compiled C runtime and the original Windows Director projector
(under Wine or the dedicated Lima Windows VM), caches verified reference
observations by probe + engine module hash, and reports exact vs. normalized
semantic divergences across Director versions (D5-D10).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import subprocess
import tempfile
from dataclasses import dataclass
from datetime import UTC, datetime
from pathlib import Path

from ..lingo import LingoError, parse_movie
from ..project import GameSpec, converter, repository
from .reference_runner import FULL_SCRIPT_MARKER, experiment_lingo, experiment_output


@dataclass(frozen=True)
class OracleSpec:
    """A registered differential Lingo micro-oracle."""

    name: str
    game: str
    director_version: int
    windows_version: str = "win7"
    extended_d6: bool = False
    kind: str = "lingo"  # "lingo" (FileIO stdout diff) or "ink-precision"
    notes: str = ""


# Default differential oracle catalog spanning D5 through D10.
DEFAULT_ORACLES: tuple[OracleSpec, ...] = (
    OracleSpec("list-types-dfive", "loewenzahn-1", 500, "win95"),
    OracleSpec("score-event-order", "findus-birthday", 850),
    OracleSpec("rounding-seven", "loewenzahn-4", 700, extended_d6=True),
    OracleSpec("rounding-eight", "loewenzahn-5", 800, extended_d6=True),
    OracleSpec("coordinate-rounding", "findus-birthday", 850, extended_d6=True),
    OracleSpec("geometry-readback", "findus-birthday", 850),
    OracleSpec("puppet-readback", "findus-birthday", 850),
    OracleSpec("puppet-reentry", "findus-birthday", 850, extended_d6=True),
    OracleSpec("color-alias", "findus-birthday", 850, extended_d6=True),
    OracleSpec("color-argument", "findus-birthday", 850, extended_d6=True),
    OracleSpec("color-storage", "findus-birthday", 850, extended_d6=True),
    OracleSpec("window-defaults", "findus-birthday", 850, extended_d6=True),
    OracleSpec("window-flags", "findus-birthday", 850, extended_d6=True),
    OracleSpec("window-reopen", "findus-birthday", 850, extended_d6=True),
    OracleSpec("channel-fraction", "findus-birthday", 850, extended_d6=True),
    OracleSpec("stream-switch", "findus-birthday", 850, extended_d6=True),
    OracleSpec("idle-clock", "findus-birthday", 850, extended_d6=True),
    OracleSpec("cast-name-collision", "findus-birthday", 850),
    OracleSpec("sound-channel-release", "findus-birthday", 850),
    OracleSpec("keyboard-focus", "loewenzahn-4", 700, extended_d6=True),
    OracleSpec("keyboard-focus", "loewenzahn-5", 800, extended_d6=True),
    OracleSpec("marker-positions", "loewenzahn-5", 800, extended_d6=True),
    OracleSpec("idle-handler-defaults", "loewenzahn-5", 800, "win7"),
    OracleSpec("list-relations", "findus-mucklas", 800),
    OracleSpec(
        name="string-bytes-dsix",
        game="loewenzahn-2",
        director_version=600,
        windows_version="win95",
        extended_d6=True,
        notes="Director 6 raw byte-string length and charToNum semantics",
    ),
    OracleSpec(
        name="idle-handler-defaults",
        game="loewenzahn-4",
        director_version=700,
        windows_version="win95",
        notes="Director 7 default idleHandlerPeriod=1 and signed integer readback",
    ),
    OracleSpec(
        name="idle-handler-defaults",
        game="findus-birthday",
        director_version=850,
        windows_version="win7",
        notes="Director 8.5 default idleHandlerPeriod=1 and signed integer readback",
    ),
    OracleSpec(
        name="list-relations",
        game="findus-birthday",
        director_version=850,
        windows_version="win7",
        notes="Director 8.5 scalar/list relational operators and channel selection",
    ),
    OracleSpec(
        name="list-relations-extra",
        game="findus-birthday",
        director_version=850,
        windows_version="win7",
        notes="Director 8.5 first-unequal element, scalar broadcast, and nested lists",
    ),
    OracleSpec(
        name="chunk-expansion",
        game="findus-birthday",
        director_version=850,
        windows_version="win7",
        notes="Director 8.5 out-of-range line/item/char/word gap writes",
    ),
    OracleSpec(
        name="ink-precision",
        game="findus-birthday",
        director_version=850,
        windows_version="win7",
        kind="ink-precision",
        notes="Director 8.5 exact 448-input ink 40/41 arithmetic grid",
    ),
    OracleSpec(
        name="idle-handler-defaults",
        game="lernerfolg-deutsch-1-2",
        director_version=1000,
        windows_version="win7",
        notes="Director 10.1 default idleHandlerPeriod=1 and signed integer readback",
    ),
    OracleSpec(
        name="list-relations",
        game="lernerfolg-deutsch-1-2",
        director_version=1000,
        windows_version="win7",
        notes="Director 10.1 scalar/list relational operators",
    ),
    OracleSpec(
        name="chunk-expansion",
        game="lernerfolg-deutsch-1-2",
        director_version=1000,
        windows_version="win7",
        notes="Director 10.1 out-of-range line/item/char/word gap writes",
    ),
)


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _sha256_file(path: Path) -> str:
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def normalize_lines(text: str) -> list[str]:
    """Normalize line endings and strip probe completion sentinel lines."""
    normalized = text.replace("\r\n", "\n").replace("\r", "\n")
    return [
        line
        for line in normalized.split("\n")
        if line != "" and line.strip() != "DIRECTOR64_PROBE_COMPLETE"
    ]


def normalize_lingo_literal(line: str) -> str:
    """Canonicalize cosmetic Lingo `string(...)` whitespace without altering values.

    Preserves case, numbers, strings, and punctuation while normalizing optional
    spaces after commas/colons and inside brackets so formatting trivia is
    distinguished from semantic value divergences.
    """
    out: list[str] = []
    in_string = False
    i = 0
    n = len(line)
    while i < n:
        ch = line[i]
        if ch == '"':
            in_string = not in_string
            out.append(ch)
            i += 1
            continue
        if in_string:
            out.append(ch)
            i += 1
            continue
        if ch in (",", ":"):
            while out and out[-1] == " ":
                out.pop()
            out.append(ch)
            i += 1
            while i < n and line[i] == " ":
                i += 1
            continue
        if ch == "[":
            out.append(ch)
            i += 1
            while i < n and line[i] == " ":
                i += 1
            continue
        if ch == "]":
            while out and out[-1] == " ":
                out.pop()
            out.append(ch)
            i += 1
            continue
        out.append(ch)
        i += 1
    return "".join(out).strip()


def compare_outputs(expected_text: str, actual_text: str) -> dict:
    """Compare original-projector and director64 probe outputs line-by-line.

    Reports both exact matches and normalized-literal matches so formatting-only
    differences (`[#a: 1]` vs `[#a:1]`) are separated from semantic bugs.
    """
    expected = normalize_lines(expected_text)
    actual = normalize_lines(actual_text)
    exact_mismatches = []
    semantic_mismatches = []
    total = max(len(expected), len(actual))
    for index in range(total):
        exp = expected[index] if index < len(expected) else None
        act = actual[index] if index < len(actual) else None
        if exp != act:
            entry = {"line": index + 1, "expected": exp, "actual": act}
            exact_mismatches.append(entry)
            exp_norm = normalize_lingo_literal(exp) if exp is not None else None
            act_norm = normalize_lingo_literal(act) if act is not None else None
            if exp_norm != act_norm:
                semantic_mismatches.append(entry)
    if not exact_mismatches:
        status = "exact-match"
    elif not semantic_mismatches:
        status = "format-only-diff"
    else:
        status = "diverged"
    return {
        "status": status,
        "expected_lines": len(expected),
        "actual_lines": len(actual),
        "exact_mismatch_count": len(exact_mismatches),
        "semantic_mismatch_count": len(semantic_mismatches),
        "semantic_mismatches": semantic_mismatches[:50],
        "format_only_mismatches": [
            m for m in exact_mismatches if m not in semantic_mismatches
        ][:20],
    }


def ensure_oracle_runner(root: Path | None = None) -> Path:
    """Build (or reuse cached) Rust `oracle_runner` native binary."""
    root = root or repository()
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "--quiet",
            "--manifest-path",
            str(root / "runtime/Cargo.toml"),
            "--bin",
            "oracle_runner",
        ],
        cwd=root,
        check=True,
    )
    return root / "runtime/target/release/oracle_runner"


def probe_source_to_lingo_movie(body: str) -> str:
    """Wrap a `tools/reference/*.lingo` probe as a MovieScript for `parse_movie`."""
    # The projector has no active score during startup. The native runner
    # already owns an isolated synthetic score, so omit only window setup.
    body = re.sub(r"(?ms)^-- begin projector host\n.*?^-- end projector host\n", "", body)
    wrapped = experiment_lingo(body)
    # `on startup` followed by `global ...` is valid in Director LINGO.INI;
    # hoist top-level `global` declarations above `on startup` for `parse_movie`,
    # accept Director's `set x = expr` synonym for `set x to expr`, and space
    # compact `x=expr` assignments so the decompiler-style parser accepts them.
    normalized_lines = []
    for ln in wrapped.splitlines():
        ln = re.sub(r"^(\s*)set\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*", r"\1set \2 to ", ln, flags=re.I)
        ln = re.sub(
            r"^(\s*repeat\s+with\s+[A-Za-z_][A-Za-z0-9_]*)=([^=])",
            r"\1 = \2",
            ln,
            flags=re.I,
        )
        ln = re.sub(r"^(\s*[A-Za-z_][A-Za-z0-9_]*)=([^=])", r"\1 = \2", ln)
        normalized_lines.append(ln)
    if not body.startswith(FULL_SCRIPT_MARKER + "\n"):
        globals_lines = [
            ln for ln in normalized_lines[1:-1] if re.match(r"^\s*global\s+", ln, re.I)
        ]
        body_lines = [
            ln for ln in normalized_lines[1:-1] if not re.match(r"^\s*global\s+", ln, re.I)
        ]
        wrapped = (
            "\n".join([*globals_lines, normalized_lines[0], *body_lines, normalized_lines[-1]])
            + "\n"
        )
    else:
        wrapped = "\n".join(normalized_lines) + "\n"
    return "-- cast: Internal; member: 1; type: MovieScript; name: oracle\n" + wrapped


def run_probe_in_port(
    probe_source: str,
    *,
    director_version: int = 850,
    extended_d6: bool = False,
    full_engine: bool = False,
    root: Path | None = None,
) -> dict:
    """Compile and execute a `.lingo` probe on director64's Rust runtime."""
    root = root or repository()
    result_name, io_mode = experiment_output(probe_source)
    runner_bin = ensure_oracle_runner(root)
    movie_name = "ORACLE.DXR"
    script_source = probe_source_to_lingo_movie(probe_source)

    with tempfile.TemporaryDirectory(prefix="d64-oracle-") as td:
        work = Path(td)
        try:
            handlers = parse_movie(script_source, movie_name)
        except LingoError as error:
            return {
                "ok": False,
                "stage": "parse",
                "error": str(error),
                "io_mode": io_mode,
                "output": "",
            }
        program = {"files": [{"name": f"{movie_name}.lingo"}], "handlers": handlers}
        model = {
            "problems": [],
            "extendedD6": extended_d6,
            "fullEngine": full_engine,
            "movies": [
                {
                    "id": 1,
                    "name": movie_name,
                    "directorVersion": director_version,
                    "fullEngine": full_engine,
                    "tempo": 15,
                    "palette": [i * 0x010101 for i in range(256)],
                    "casts": [{"number": 1, "name": "Internal", "file": movie_name}],
                    "members": [],
                    "score": {"frames": [{"channels": []}], "labels": []},
                }
            ],
        }
        meta = {"director_version": director_version, "extended_d6": extended_d6}
        (work / "program.json").write_text(json.dumps(program), encoding="utf-8")
        (work / "model.json").write_text(json.dumps(model), encoding="utf-8")
        (work / "meta.json").write_text(json.dumps(meta), encoding="utf-8")
        package = work / "oracle.d64p"
        compiled = subprocess.run(
            [
                *converter(),
                "package",
                str(work / "program.json"),
                str(work / "model.json"),
                str(package),
                "--bytecode",
                str(root / "runtime/lingo/lingo_bytecode.h"),
                "--meta",
                str(work / "meta.json"),
            ],
            capture_output=True,
            text=True,
            check=False,
            cwd=root,
        )
        if compiled.returncode != 0:
            return {
                "ok": False,
                "stage": "compile",
                "error": (compiled.stderr or compiled.stdout).strip(),
                "io_mode": io_mode,
                "output": "",
            }
        out_path = work / "actual.txt"
        executed = subprocess.run(
            [str(runner_bin), str(package), result_name, str(out_path)],
            capture_output=True,
            text=True,
            check=False,
            cwd=root,
        )
        if executed.returncode != 0 or not out_path.is_file():
            return {
                "ok": False,
                "stage": "execute",
                "error": (executed.stderr or executed.stdout).strip(),
                "io_mode": io_mode,
                "output": "",
            }
        output_text = out_path.read_text(encoding="latin-1")
        return {
            "ok": True,
            "stage": "done",
            "error": None,
            "io_mode": io_mode,
            "output": output_text,
            "complete": "DIRECTOR64_PROBE_COMPLETE" in output_text,
        }


def reference_cache_path(
    root: Path,
    *,
    probe_name: str,
    probe_sha256: str,
    game_slug: str,
    source_sha256: str,
    backend: str,
    windows_version: str,
) -> Path:
    key = _sha256_bytes(
        f"{probe_name}|{probe_sha256}|{game_slug}|{source_sha256}|"
        f"{backend}|{windows_version}".encode()
    )[:20]
    cache_dir = root / "build/validation/oracles/cache"
    return cache_dir / f"{probe_name}-{game_slug}-{backend}-{key}.json"


def run_probe_in_reference(
    game: GameSpec,
    probe_name: str,
    *,
    backend: str = "wine",
    windows_version: str = "win7",
    use_cache: bool = True,
    force_refresh: bool = False,
) -> dict:
    """Execute (or load cached) original-projector experiment result."""
    probe_path = game.root / "tools/reference" / f"{probe_name}.lingo"
    if not probe_path.is_file():
        raise ValueError(f"unknown oracle probe: {probe_name}")
    probe_sha = _sha256_file(probe_path)
    cache = reference_cache_path(
        game.root,
        probe_name=probe_name,
        probe_sha256=probe_sha,
        game_slug=game.slug,
        source_sha256=game.source["sha256"],
        backend=backend,
        windows_version=windows_version,
    )
    if use_cache and not force_refresh and cache.is_file():
        cached = json.loads(cache.read_text(encoding="utf-8"))
        if (cached.get("probe_sha256") == probe_sha and cached.get("ok")
                and cached.get("game") == game.slug and cached.get("backend") == backend
                and cached.get("source_sha256") == game.source["sha256"]
                and cached.get("director_version") == game.data["port"]["director_version"]
                and cached.get("windows_version") == windows_version and cached.get("output")):
            cached["from_cache"] = True
            return cached

    cmd = [
        "uv",
        "run",
        "--locked",
        "director64",
        "reference",
        "--game",
        game.slug,
        "--source",
        game.source["id"],
        "--backend",
        backend,
        "--windows-version",
        windows_version,
        "--experiment",
        probe_name,
    ]
    completed = subprocess.run(cmd, cwd=game.root, capture_output=True, text=True, check=False)
    capture_json = None
    for line in reversed(completed.stdout.splitlines()):
        candidate = line.strip()
        if candidate.endswith("capture.json") and Path(candidate).is_file():
            capture_json = Path(candidate)
            break
    if capture_json is None:
        return {
            "ok": False,
            "from_cache": False,
            "backend": backend,
            "error": (completed.stderr or completed.stdout or "reference capture failed").strip(),
            "probe_sha256": probe_sha,
        }
    capture_dir = capture_json.parent
    capture_data = json.loads(capture_json.read_text(encoding="utf-8"))
    result_file = capture_dir / "experiment-result.txt"
    if not capture_data.get("experiment_complete") or not result_file.is_file():
        return {
            "ok": False,
            "from_cache": False,
            "backend": backend,
            "capture_dir": str(capture_dir),
            "error": capture_data.get("error") or "original experiment did not complete",
            "probe_sha256": probe_sha,
            "loaded_modules": capture_data.get("loaded_modules", {}),
        }
    record = {
        "schema_version": 1,
        "ok": True,
        "from_cache": False,
        "captured_utc": datetime.now(UTC).isoformat(),
        "probe": probe_name,
        "probe_sha256": probe_sha,
        "game": game.slug,
        "source_id": game.source["id"],
        "source_sha256": game.source["sha256"],
        "director_version": game.data["port"]["director_version"],
        "backend": backend,
        "environment": (
            "original-projector-on-native-Windows"
            if backend == "windows"
            else "original-projector-under-Wine"
        ),
        "native_windows_validated": backend == "windows",
        "windows_version": windows_version,
        "capture_dir": str(capture_dir),
        "loaded_modules": capture_data.get("loaded_modules", {}),
        "output": result_file.read_text(encoding="latin-1"),
    }
    comparison_file = capture_dir / "comparison.json"
    if comparison_file.is_file():
        record["ink_comparison"] = json.loads(comparison_file.read_text(encoding="utf-8"))
    if use_cache:
        cache.parent.mkdir(parents=True, exist_ok=True)
        cache.write_text(json.dumps(record, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return record


def evaluate_oracle(
    spec: OracleSpec,
    *,
    backend: str = "wine",
    use_cache: bool = True,
    force_refresh: bool = False,
    port_only: bool = False,
    root: Path | None = None,
) -> dict:
    """Run one registered oracle and return a structured conformance record."""
    root = root or repository()
    probe_path = root / "tools/reference" / f"{spec.name}.lingo"
    if not probe_path.is_file():
        raise ValueError(f"missing probe source: {probe_path}")
    probe_source = probe_path.read_text(encoding="ascii")

    if spec.kind == "ink-precision":
        if port_only:
            return {
                "probe": spec.name,
                "game": spec.game,
                "director_version": spec.director_version,
                "backend": backend,
                "status": "skipped",
                "detail": "ink-precision requires reference output",
            }
        game = GameSpec.load(spec.game)
        game.activate()
        ref = run_probe_in_reference(
            game,
            spec.name,
            backend=backend,
            windows_version=spec.windows_version,
            use_cache=use_cache,
            force_refresh=force_refresh,
        )
        if not ref.get("ok"):
            return {
                "probe": spec.name,
                "game": spec.game,
                "director_version": spec.director_version,
                "backend": backend,
                "status": "reference-error",
                "error": ref.get("error"),
            }
        from .reference import compare_precision

        ink = compare_precision(game, ref["output"], ref.get("loaded_modules", {}),
                                native_windows=backend == "windows")
        return {
            "probe": spec.name,
            "game": spec.game,
            "director_version": spec.director_version,
            "backend": backend,
            "from_cache": ref.get("from_cache", False),
            "status": "exact-match" if ink.get("status") == "passing" else "diverged",
            "loaded_modules": ref.get("loaded_modules", {}),
            "comparison": ink,
        }

    profile = GameSpec.load(spec.game).data["port"]
    if spec.director_version != profile["director_version"]:
        raise ValueError(f"{spec.game}: wrong Director version in oracle catalog")
    port = run_probe_in_port(
        probe_source,
        director_version=spec.director_version,
        extended_d6=bool(profile.get("extended_d6")),
        full_engine=bool(profile.get("full_engine")),
        root=root,
    )
    if port_only:
        return {
            "probe": spec.name,
            "game": spec.game,
            "director_version": spec.director_version,
            "backend": "port-only",
            "status": "port-ok" if port["ok"] else "port-error",
            "port": port,
        }
    if not port["ok"]:
        return {
            "probe": spec.name,
            "game": spec.game,
            "director_version": spec.director_version,
            "backend": backend,
            "status": "port-error",
            "error": port["error"],
            "port": port,
        }
    game = GameSpec.load(spec.game)
    game.activate()
    ref = run_probe_in_reference(
        game,
        spec.name,
        backend=backend,
        windows_version=spec.windows_version,
        use_cache=use_cache,
        force_refresh=force_refresh,
    )
    if not ref.get("ok"):
        return {
            "probe": spec.name,
            "game": spec.game,
            "director_version": spec.director_version,
            "backend": backend,
            "status": "reference-error",
            "error": ref.get("error"),
        }
    diff = compare_outputs(ref["output"], port["output"])
    return {
        "probe": spec.name,
        "game": spec.game,
        "director_version": spec.director_version,
        "backend": backend,
        "environment": ref.get("environment"),
        "native_windows_validated": ref.get("native_windows_validated", False),
        "from_cache": ref.get("from_cache", False),
        "status": diff["status"],
        "loaded_modules": ref.get("loaded_modules", {}),
        "comparison": diff,
    }


def main(game: GameSpec | None, argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="director64 oracle",
        description="Run differential Lingo micro-oracles against the original projector.",
    )
    parser.add_argument("--probe", action="append", help="Probe name(s) to run (default: suite)")
    parser.add_argument("--backend", choices=("wine", "windows"), default="wine")
    parser.add_argument("--windows-version", choices=("win31", "win95", "win98", "win7"))
    parser.add_argument("--no-cache", action="store_true", help="Ignore cached reference results")
    parser.add_argument("--refresh", action="store_true", help="Re-capture reference results")
    parser.add_argument("--port-only", action="store_true", help="Only run probes on director64")
    parser.add_argument("--output", type=Path, help="Directory for matrix.json report")
    args = parser.parse_args(argv)

    root = repository()
    if game is not None:
        if args.probe:
            registered = {s.name: s for s in DEFAULT_ORACLES if s.game == game.slug}
            specs = [
                registered.get(name) or OracleSpec(
                    name=name,
                    game=game.slug,
                    director_version=game.data["port"]["director_version"],
                    windows_version=args.windows_version or "win7",
                    extended_d6=bool(game.data["port"].get("extended_d6", False)),
                    kind="ink-precision" if name == "ink-precision" else "lingo",
                )
                for name in args.probe
            ]
        else:
            specs = [s for s in DEFAULT_ORACLES if s.game == game.slug]
            if not specs:
                raise ValueError(
                    f"no default oracles registered for {game.slug}; pass --probe NAME"
                )
    else:
        specs = list(DEFAULT_ORACLES)
        if args.probe:
            wanted = set(args.probe)
            specs = [s for s in specs if s.name in wanted]
            unknown = wanted - {s.name for s in specs}
            if unknown:
                raise ValueError(f"no default oracles match --probe {sorted(unknown)}")

    results = []
    for spec in specs:
        if args.windows_version:
            spec = OracleSpec(
                name=spec.name,
                game=spec.game,
                director_version=spec.director_version,
                windows_version=args.windows_version,
                extended_d6=spec.extended_d6,
                kind=spec.kind,
                notes=spec.notes,
            )
        record = evaluate_oracle(
            spec,
            backend=args.backend,
            use_cache=not args.no_cache,
            force_refresh=args.refresh,
            port_only=args.port_only,
            root=root,
        )
        profile = GameSpec.load(spec.game).data["port"]
        record["profile"] = {"full_engine": bool(profile.get("full_engine")),
                             "extended_d6": bool(profile.get("extended_d6"))}
        results.append(record)
        summary = (
            f"{spec.name} (D{spec.director_version} / {spec.game} / {args.backend}): "
            f"{record['status']}"
        )
        if record.get("from_cache"):
            summary += " [cached]"
        print(summary)
        comp = record.get("comparison", {})
        for mismatch in comp.get("semantic_mismatches", [])[:5]:
            print(
                f"  line {mismatch['line']}: expected={mismatch['expected']!r} "
                f"actual={mismatch['actual']!r}"
            )

    passing_statuses = {"exact-match", "format-only-diff", "port-ok"}
    passed = sum(r["status"] in passing_statuses for r in results)
    skipped = sum(r["status"] == "skipped" for r in results)
    failed = len(results) - passed - skipped
    report = {
        "schema_version": 1,
        "created_utc": datetime.now(UTC).isoformat(),
        "backend": "port-only" if args.port_only else args.backend,
        "total": len(results),
        "passed": passed,
        "skipped": skipped,
        "failed": failed,
        "results": results,
    }
    output_dir = (
        args.output
        or root / "build/validation/oracles" / datetime.now(UTC).strftime("%Y%m%dT%H%M%S")
    ).resolve()
    if not output_dir.is_relative_to(root / "build"):
        raise ValueError("oracle reports must stay under build/")
    output_dir.mkdir(parents=True, exist_ok=True)
    (output_dir / "matrix.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(f"oracle matrix: {output_dir / 'matrix.json'}")
    return int(bool(failed or not passed or (skipped and not args.port_only)))
