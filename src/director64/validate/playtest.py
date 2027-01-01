"""Reproduce a private playtest recording against a fresh local port."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import time
from itertools import zip_longest
from pathlib import Path

from ..web import probe_path
from . import fuzz, routes
from .parity import difference

STATE = (
    "movie",
    "tick",
    "frame",
    "script_errors",
    "last_script_error",
    "save_generation",
    "saves",
    "globals",
    "sounds",
    "quit",
)
EXTRAS = {"diagnostics", "audio_events", "frame_trace", "frame_sha256"}


def restore(report, build, game):
    if report.get("schema_version") != 1 or report.get("game") != game.slug:
        raise ValueError("recording game or schema differs")
    if report.get("platform") == "web":
        if (
            report.get("source") != build["profile"]["source"]
            or report.get("package") != build["package"]["sha256"]
        ):
            raise ValueError("recorded edition or package differs")
    elif (
        report.get("platform") != "android" or report.get("source_sha256") != game.source["sha256"]
    ):
        raise ValueError("recorded source differs")
    data = report["recording"]
    if data["incomplete"] or not data["commands"]:
        raise ValueError("recording incomplete, empty or includes host document operations")
    if data["flash_bytes"] != build["profile"]["save_bytes"]:
        raise ValueError("initial save size differs")
    flash = bytearray(b"\xff") * data["flash_bytes"]
    end = 0
    for offset, fragment in data["flash"]:
        block = bytes.fromhex(fragment)
        if offset < end or offset + len(block) > len(flash):
            raise ValueError("invalid initial save block")
        end = offset + len(block)
        flash[offset:end] = block
    commands = fuzz.player_commands(data["commands"], max_commands=200000, max_ticks=10000000)
    return flash, commands


def matches(actual, symptom):
    """Match a typed partial state, including nested save or global keys."""
    if isinstance(symptom, dict):
        return isinstance(actual, dict) and all(
            k in actual and matches(actual[k], v) for k, v in symptom.items()
        )
    return type(actual) is type(symptom) and actual == symptom


def first_difference(left, right, observed=True):
    if observed:
        a, b = left["diagnostics"], right["diagnostics"]
        if a["dropped"] != b["dropped"]:
            return {"kind": "trace-overflow", "dropped": [a["dropped"], b["dropped"]]}
        for i, (x, y) in enumerate(zip_longest(a["events"], b["events"])):
            if x != y:
                return {
                    "kind": "event",
                    "index": i + a["dropped"],
                    "left": x,
                    "right": y,
                    "discarded_prefix": a["dropped"],
                }
        if a["features"] != b["features"]:
            return {
                "kind": "execution",
                "features": sorted(set(a["features"]) ^ set(b["features"])),
            }
    state = [{k: v for k, v in s.items() if k not in EXTRAS} for s in (left, right)]
    delta = difference(*state)
    if delta:
        return {"kind": "state", "difference": delta[:2000]}
    if observed:
        for field in ("frame_trace", "frame_sha256", "audio_events"):
            if left[field] != right[field]:
                if field == "frame_sha256":
                    return {"kind": field}
                for i, (x, y) in enumerate(zip_longest(left[field], right[field])):
                    if x != y:
                        return {"kind": field, "index": i, "left": x, "right": y}
    return None


def replay(game, env, folder, commands, *, timeout=600, copies=3):
    """Compare two instrumented runs and an independent normal run in lockstep."""
    probes = []
    features = set()
    first = None
    dropped = 0
    try:
        for i in range(copies):
            options = {
                "DIRECTOR64_PROBE_DIAGNOSTICS": "trace",
                "DIRECTOR64_PROBE_OBSERVATIONS": "1",
            }
            probes.append(
                fuzz.Probe(
                    probe_path(game),
                    game.data["port"]["entry_movie"],
                    folder / f"{i}.stderr",
                    env | (options if i < 2 else {}),
                    timeout=timeout,
                )
            )
        for index, command in enumerate([None, *commands]):
            states = [p.send(command, 100000) if command else p.receive(120) for p in probes]
            state = states[0]
            trace = state["diagnostics"]
            features.update(trace["features"])
            dropped += trace["dropped"]
            for i, other in enumerate(states[1:], 1):
                diff = first_difference(state, other, i == 1)
                if first is None and diff:
                    first = {"command_index": index, "command": command, "probe": i, **diff}
            if state.get("quit") and index != len(commands):
                raise ValueError("replay exited before the mark")
        for probe in probes:
            outcome = probe.close()
            if outcome.kind != "ok":
                raise fuzz.ProbeFailure(outcome)
        return state, first, features, dropped
    finally:
        for probe in probes:
            if not probe.stderr_file.closed:
                probe.kill()


def main(game, argv):
    parser = argparse.ArgumentParser(prog="director64 playtest")
    parser.add_argument("recording", type=Path)
    parser.add_argument("--symptom", type=json.loads, help="observed incorrect final state as JSON")
    parser.add_argument("--minimize", action="store_true")
    parser.add_argument("--regression", type=Path, help="journey result that caught this symptom")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args(argv)
    raw = args.recording.read_bytes()
    report = json.loads(raw)
    build = routes.verified_build(game)
    flash, commands = restore(report, build, game)
    symptom = args.symptom
    if symptom is None and report["state"].get("script_errors"):
        symptom = {"last_script_error": report["state"]["last_script_error"]}
    if symptom is not None and (not isinstance(symptom, dict) or not symptom):
        parser.error("--symptom requires a nonempty object")
    if args.minimize and not symptom:
        parser.error("minimization requires a specific symptom")
    digest = hashlib.sha256(raw).hexdigest()
    base = game.work / "playtests"
    folder = (args.output or base / digest).resolve()
    if not folder.is_relative_to((game.root / "build").resolve()):
        parser.error("recording evidence must stay under build/")
    folder.mkdir(parents=True, exist_ok=True)
    flash_path = folder / "initial.bin"
    flash_path.write_bytes(flash)
    data = report["recording"]
    env = {k: v for k, v in os.environ.items() if not k.startswith("DIRECTOR64_PROBE_")}
    env.update(
        DIRECTOR64_PROBE_SEED=str(data["seed"]),
        DIRECTOR64_PROBE_DATE=report["date"],
        DIRECTOR64_PROBE_FLASH=str(flash_path),
    )
    state, first, features, dropped = replay(game, env, folder, commands)
    mark = {k: report["state"][k] for k in STATE if k in report["state"]}
    changed = [k for k in mark if not matches(state.get(k), mark[k])]
    reproduced = bool(symptom and not first and matches(state, symptom)
                      and matches(report["state"], symptom))
    best = commands
    if args.minimize and reproduced:
        deadline = time.monotonic() + 120
        scratch = folder / "minimize"
        scratch.mkdir(exist_ok=True)

        def reproduces(candidate):
            try:
                result, _, _, _ = replay(
                    game,
                    env,
                    scratch,
                    candidate,
                    timeout=max(0.01, deadline - time.monotonic()),
                    copies=1,
                )
                return matches(result, symptom)
            except ValueError, fuzz.ProbeFailure:
                return False

        candidate = fuzz.minimize_commands(commands, reproduces, deadline)
        if candidate != commands and reproduces(candidate):
            best = candidate
    if best != commands:
        reduced = {
            **report,
            "recording": {**data, "commands": best, "events": []},
            "recent": [],
            "state": symptom,
        }
        (folder / "min.playtest.json").write_text(json.dumps(reduced) + "\n")
    caught = False
    if args.regression:
        evidence = json.loads(args.regression.read_text())
        failed_replay = json.loads(args.regression.with_name("replay.json").read_text())
        if (
            not reproduced
            or evidence.get("source_sha256") != game.source["sha256"]
            or not failed_replay.get("error")
            or not matches(failed_replay["states"][-1], symptom)
            or evidence.get("status") != "failed"
            or evidence.get("game") != game.slug
        ):
            parser.error("regression evidence must be a failing journey for this game and symptom")
        caught = True
    result = {
        "sha256": digest,
        "game": game.slug,
        "expected": report.get("expected"),
        "symptom": symptom,
        "first_difference": first,
        "changed_at_mark": changed,
        "reproduced": reproduced,
        "regression_evidence": str(args.regression or ""),
        "caught": caught,
        "commands": len(commands),
        "minimized": len(best),
        "discarded_events": dropped,
        "build": build["runtime"],
        "features": sorted(features),
    }
    (folder / "summary.json").write_text(json.dumps(result, indent=2) + "\n")
    ledger = base / "reports"
    ledger.mkdir(parents=True, exist_ok=True)
    (ledger / f"{digest}.json").write_text(json.dumps({"reproduced": reproduced, "caught": caught}))
    records = [json.loads(p.read_text()) for p in ledger.glob("*.json")]
    print(
        json.dumps(
            {k: v for k, v in result.items() if k not in ("features", "build", "expected")}
            | {
                "total_reports": len(records),
                "rates": {
                    k: sum(r[k] for r in records) / len(records) for k in ("reproduced", "caught")
                },
            }
        )
    )
    return int(bool(first or (symptom and not reproduced) or (not symptom and changed)))
