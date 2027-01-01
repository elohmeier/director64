"""Measure movie visits in rendered, entry-point replays of private player inputs."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import uuid
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from datetime import date
from itertools import repeat
from pathlib import Path

from .. import web
from ..project import GameSpec, repository
from . import journeys, routes
from .fuzz import Probe, ProbeFailure, player_commands


def inventory(game):
    model = json.loads((game.work / "model.json").read_text())
    movies = {
        m["name"] for m in model["movies"] if m["name"].upper().endswith((".DXR", ".DCR", ".DIR"))
    }
    program = json.loads((game.work / "program.json").read_text())
    handlers = {
        "/".join(str(h[k]) for k in ("movie", "cast", "member", "script_type", "name"))
        for h in program["handlers"]
    }
    return movies, handlers


def observe(state, movies, handlers, drawn, pictures):
    diagnostics = state["diagnostics"]
    if diagnostics["incomplete"]:
        raise ValueError("incomplete diagnostic capture")
    movies.add(state["movie"])
    for feature in diagnostics["features"]:
        if feature.startswith("span/"):
            movies.add(feature[5:].rsplit("/", 1)[0])
        elif feature.startswith("draw/"):
            # draw_sprite emits the active director's movie, not the cast
            # that owns the member. Linked scores can play inside a parent.
            drawn.add(feature[5:].rsplit("/", 2)[0])
        elif feature.startswith("window-picture/"):
            pictures.add(feature.removeprefix("window-picture/"))
        elif feature.startswith("handler/"):
            handlers.add(feature[8:])


def script_alerts(log: Path):
    # A long step can trigger several errors before a state is returned.
    prefix = b"NATIVE_TRACE SCRIPT_ERROR "
    with log.open("rb") as stream:
        for line in stream:
            if line.startswith(prefix):
                yield line[len(prefix) :].decode(errors="replace").strip() or "script alert"


def replay_input(game, path: Path, raw: bytes):
    """Validate the same player command stream for replay and coverage reports."""
    item = json.loads(raw)
    commands = player_commands(item["commands"], max_commands=65536, max_ticks=10_000_000)
    if item.get("source", game.source["sha256"]) != game.source["sha256"]:
        raise ValueError(f"{path}: wrong source edition")
    if type(item.get("shortcut", False)) is not bool:
        raise ValueError(f"{path}: shortcut must be a boolean")
    if "expect" in item and (not isinstance(item["expect"], dict) or not item["expect"]):
        raise ValueError(f"{path}: expect must be a nonempty object")
    calendar = date.fromisoformat(item["date"]).isoformat()
    seed = item.get("seed", 42)
    if type(seed) is not int or not 0 <= seed <= 0xFFFFFFFF:
        raise ValueError("invalid seed")
    checks = item.get("checks", [])
    if not isinstance(checks, list):
        raise ValueError("checks must be an array")
    last = 0
    for check in checks:
        if (not isinstance(check, dict) or type(check.get("at")) is not int
                or type(check.get("before")) is not int
                or not 0 <= check["before"] <= check["at"] <= len(commands)
                or check["at"] < last or not isinstance(check.get("label"), str)
                or not check["label"] or not isinstance(check.get("expect"), dict)
                or not check["expect"]):
            raise ValueError("invalid or out-of-order checkpoint")
        last = check["at"]
        if "changed_pixels" in check["expect"]:
            for key, n in (("stage", 2), ("region", 4)):
                values = check.get(key)
                if (not isinstance(values, list) or len(values) != n
                        or any(type(v) is not int for v in values)):
                    raise ValueError(f"invalid checkpoint {key}")
        journeys.validate_control(check)
        if "control" in check:
            omit_press(commands, check)
    return item, commands, calendar, seed


def omit_press(commands, check):
    """Keep command boundaries and motion while omitting one complete activation."""
    start = check["before"]
    prefix = commands[:check["at"]]
    steps = [cmd.split() for cmd in prefix[start:]]
    keys = [(i, tuple(map(int, parts[1:]))) for i, parts in enumerate(steps, start)
            if parts[0] == "key"]
    # A repeat of an already-held input is not a fresh activation.
    for command in reversed(prefix[:start]):
        prior = command.split()
        if prior[0] == "reboot":
            break
        if ((keys and prior[0] == "key" and int(prior[1]) == keys[0][1][0])
                or (not keys and steps and prior[0] == steps[0][0]
                    and prior[0] in ("step", "pad"))):
            if int(prior[-1]):
                raise ValueError("control starts with an input already held")
            break
    if keys:
        if (len(keys) != 2 or keys[0][1][:2] != keys[1][1][:2]
                or [k[-1] for _, k in keys] != [1, 0]
                or any(p[0] != "key" and (p[0] != "step" or int(p[-1])) for p in steps)):
            raise ValueError("control requires one matching key press and release")
        # Key commands consume no simulation time. Only this internal control
        # may insert observations, never a user-supplied replay.
        for i, _ in keys:
            prefix[i] = "state"
        return prefix

    held = 0
    presses = 0
    for i, parts in enumerate(steps, start):
        if parts[0] not in ("step", "pad") or parts[0] != steps[0][0]:
            raise ValueError("control requires pointer or controller samples")
        down = int(parts[-1])
        if ((parts[0] == "step" and down not in (0, 1))
                or down.bit_count() > 1 or (held and down and held != down)):
            raise ValueError("control requires one button")
        presses += bool(down and not held)
        held = down
        if down:
            prefix[i] = " ".join([*parts[:-1], "0"])
    if presses != 1 or held:
        raise ValueError("control requires one complete press and release")
    return prefix


def replay(game, path: Path, log: Path):
    raw = path.read_bytes()
    item, commands, calendar, seed = replay_input(game, path, raw)
    checks = item.get("checks", [])
    result = run_stream(game, log, commands, calendar, seed, checks, item.get("expect"))
    result.update(sha256=hashlib.sha256(raw).hexdigest(), shortcut=item.get("shortcut", False),
                  controls=[])
    scenes = result.pop("scenes")
    if result["error"] or result["alerts"]:
        return result
    for i, check in enumerate(checks):
        if "control" not in check:
            continue
        control = run_stream(game, log.with_suffix(f".control-{i}.log"),
                             omit_press(commands, check), calendar, seed, checks[:i+1],
                             control_scene=scenes[i])
        error = control["error"] or next(iter(control["alerts"]), None)
        result["controls"].append(dict(label=check["label"], field=check["control"],
                                       error=error))
        if error:
            result.update(error=f"control {check['label']}: {error}", expectation=False,
                          failed_command=control["failed_command"])
            break
    return result


def run_stream(game, log, commands, calendar, seed, checks, endpoint=None, control_scene=None):
    starts, ends = defaultdict(list), defaultdict(list)
    for i, check in enumerate(checks):
        starts[check["before"]].append(i)
        ends[check["at"]].append(i)
    baselines, scenes = {}, {}
    env = {k: v for k, v in os.environ.items() if not k.startswith("DIRECTOR64_")}
    env.update(
        DIRECTOR64_PROBE_DIAGNOSTICS="coverage",
        DIRECTOR64_PROBE_DATE=calendar,
        DIRECTOR64_PROBE_SEED=str(seed),
    )
    if any(map(journeys.needs_pixels, checks)):
        env["DIRECTOR64_PROBE_CAPTURE"] = str(log.parent.resolve())
    probe = Probe(web.probe_path(game), game.data["port"]["entry_movie"], log, env, timeout=600)
    movies, handlers, alerts, drawn, pictures = set(), set(), set(), set(), set()
    error = None
    outcome = False if endpoint or checks else None
    failed_command = first_alert = None
    state = None
    try:
        for index, command in enumerate([None, *commands]):
            failed_command = index
            previous = state
            if command is None:
                state = probe.receive(120)
            else:
                ticks = int(command.split()[1]) if command.startswith(("step ", "pad ")) else 0
                state = probe.send(command, ticks)
            observe(state, movies, handlers, drawn, pictures)
            if state.get("script_errors"):
                alerts.add(state.get("last_script_error") or "script alert")
                if first_alert is None:
                    first_alert = index
            if state.get("quit") and (
                index != len(commands) or not (endpoint or {}).get("quit")
            ):
                raise ValueError("unexpected quit")
            for i in starts[index]:
                pixels = (journeys.capture(probe, log.parent)
                          if journeys.needs_pixels(checks[i]) else None)
                baselines[i] = (state.copy(), pixels)
            for i in ends[index]:
                check = checks[i]
                before, pixels = baselines.pop(i)
                current = state.copy()
                expected = check["expect"].copy()
                try:
                    if pixels is not None:
                        journeys.measure(check, before, current, pixels,
                                         journeys.capture(probe, log.parent))
                    if "control" in check:
                        start_scene = (before["movie"], before["frame"], before["tick"])
                        scene = (state["movie"], state["frame"], state["tick"])
                        scenes[i] = (start_scene, scene)
                    if control_scene is not None and i == len(checks) - 1:
                        field = check["control"]
                        wanted = expected.pop(field)
                        alternate = check.get("control_expect", {})
                        origin, (movie, frame, tick) = control_scene
                        if (origin != start_scene
                                or scene != (movie, alternate.get("frame", frame), tick)
                                or journeys.field_value(current, field) is None):
                            raise ValueError("inconclusive control, scene changed or field missing")
                        try:
                            journeys.expect(current, {field: wanted}, before)
                        except journeys.ExpectationMismatch:
                            pass
                        else:
                            raise ValueError(f"{field} still passed without activation")
                        expected.update(alternate)
                    journeys.expect(current, expected, before)
                except ValueError as exc:
                    raise ValueError(f"command {index} ({check['label']}): {exc}") from exc
        result = probe.close()
        if result.kind != "ok":
            raise ProbeFailure(result)
        if endpoint:
            journeys.expect(state, endpoint, previous)
        if endpoint or checks:
            outcome = True
        failed_command = None
    except ProbeFailure as failure:
        error = failure.outcome.error or failure.outcome.kind
    except ValueError as exc:
        error = str(exc)
    finally:
        if not probe.stderr_file.closed:
            probe.kill()
    alerts.update(script_alerts(log))
    if alerts and outcome is not None:
        outcome = False
    return dict(
        game=game.slug,
        source=game.source["sha256"],
        date=calendar,
        seed=seed,
        failed_command=first_alert if first_alert is not None else failed_command,
        scenes=scenes,
        commands=len(commands),
        movies=sorted(movies),
        drawn=sorted(drawn),
        window_pictures=sorted(pictures),
        handlers=sorted(handlers),
        alerts=sorted(alerts),
        error=error,
        expectation=outcome,
        final_movie=state.get("movie") if state else None,
    )


def summarize(movies, handlers, results):
    """Distinguish exposure, error-free visits and explicit checkpoint results."""
    primary, drawn, passed, executed, regular = set(), set(), set(), set(), set()
    pictures = set()
    for row in results:
        pictures.update(row.get("window_pictures", ()))
        primary.update(row["movies"])
        drawn.update(row["drawn"])
        executed.update(row["handlers"])
        if not row.get("shortcut"):
            regular.update(row["movies"])
            regular.update(row["drawn"])
        if not row["error"] and not row["alerts"]:
            passed.update(row["movies"])
            passed.update(row["drawn"])
    observed = (primary | drawn) & movies
    return {
        "inventory": len(movies),
        "visited": len(observed),
        "primary": sorted(primary & movies),
        "drawn_only": sorted(observed - primary),
        "window_pictures": sorted(pictures & movies),
        "unvisited": sorted(movies - observed),
        "shortcut_only": sorted(observed - regular),
        "clean": len(passed & movies),
        "without_clean_replay": sorted(movies - passed),
        "handlers": len(handlers & executed),
        "handler_inventory": len(handlers),
        "routes": len(results),
        "failures": sum(bool(r["error"] or r["alerts"]) for r in results),
        "expectations_passed": sum(r["expectation"] is True for r in results),
        "expectations_failed": sum(r["expectation"] is False for r in results),
    }


def score(games, minimum, minimum_clean=0):
    fields = (
        "inventory",
        "visited",
        "clean",
        "handlers",
        "handler_inventory",
        "routes",
        "failures",
        "expectations_passed",
        "expectations_failed",
    )
    totals = {key: sum(g[key] for g in games.values()) for key in fields}
    required = math.ceil(totals["inventory"] * minimum / 100)
    clean_required = math.ceil(totals["inventory"] * minimum_clean / 100)
    covered = bool(games) and all(g["routes"] and g["inventory"] for g in games.values())
    reached = covered and totals["visited"] >= required
    clean_reached = covered and totals["clean"] >= clean_required
    return totals | {
        "clean_required": clean_required,
        "clean_coverage_met": clean_reached,
        "required": required,
        "shortcut_only": sum(len(g["shortcut_only"]) for g in games.values()),
        "drawn_only": sum(len(g["drawn_only"]) for g in games.values()),
        "coverage_met": reached,
        "passing": reached and clean_reached and totals["failures"] == 0,
    }


def authored(game, output, calendar):
    """Run the actual assertions, then measure the resulting input from a fresh boot."""
    extra = []
    if (game.directory / "breadth.json").is_file():
        extra = journeys.plans(game, "breadth.json")
        for plan in extra:
            if not any(a.get("expect") and a.get("label") for a in plan.get("steps", [])):
                raise ValueError(f"{game.slug}/{plan['name']}: missing labeled outcome check")
    sessions, failures = routes.resolve(game, output, calendar, extra_plans=extra)
    inputs = []
    for name, steps in sessions:
        final = steps[-1]["expected"]
        item = {
            "commands": [s["command"] for s in steps if s["command"] != "state"],
            "date": calendar,
            "shortcut": steps[0].get("shortcut", False),
            "source": game.source["sha256"],
            "expect": {key: final[key] for key in ("movie", "frame", "tick")},
        }
        checks = [check for step in steps for check in step.get("checks", [])]
        if checks:
            item["checks"] = checks
        candidate = output / (name.replace(":", "-") + ".json")
        candidate.write_text(json.dumps(item) + "\n")
        inputs.append(candidate)
    return inputs, failures


def main(slug, argv):
    parser = argparse.ArgumentParser(prog="director64 breadth")
    parser.add_argument("--inputs", type=Path, help="directory with <game>/*.json player inputs")
    parser.add_argument(
        "--inputs-only", action="store_true", help="replay only the supplied private inputs"
    )
    parser.add_argument("--output", type=Path, default=Path("build/validation/breadth"))
    parser.add_argument("--jobs", type=int, default=2)
    parser.add_argument("--date", default=journeys.calendar_date())
    parser.add_argument("--minimum", type=float, default=95)
    parser.add_argument("--minimum-clean", type=float, default=0)
    args = parser.parse_args(argv)
    if not 0 <= args.minimum <= 100 or not 0 <= args.minimum_clean <= 100 or args.jobs <= 0:
        parser.error("coverage thresholds must be 0..100 and jobs must be positive")
    calendar = date.fromisoformat(args.date).isoformat()
    root = repository()
    output = args.output.resolve()
    if not output.is_relative_to(root / "build"):
        parser.error("private results must stay under build/")
    if args.inputs_only and not args.inputs:
        parser.error("--inputs-only requires --inputs")
    if args.inputs and not args.inputs.is_dir():
        parser.error("missing input directory")
    games = (
        [GameSpec.load(slug)]
        if slug != "all"
        else [GameSpec.load(p.parent.name) for p in sorted(root.glob("games/*/game.toml"))]
    )
    if slug == "all":
        games = [g for g in games if g.data["status"] != "catalogued"]
    if args.inputs:
        # Start longer campaigns first so the last few routes do not leave
        # most of the replay workers idle.
        games.sort(
            key=lambda g: sum(p.stat().st_size for p in (args.inputs / g.slug).glob("*.json")),
            reverse=True,
        )
    output.mkdir(parents=True, exist_ok=True)
    # Bound concurrent inventory loads and keep all replay workers within --jobs.
    parallel_games = min(args.jobs, len(games) or 1, 4)

    def measure(game):
        game.require_port()
        build = routes.verified_build(game)
        folder = output / game.slug
        folder.mkdir(parents=True, exist_ok=True)
        paths, failures = ([], []) if args.inputs_only else authored(game, folder, calendar)
        if args.inputs:
            paths.extend(sorted((args.inputs / game.slug).glob("*.json")))
        logs = [folder / f"{index}.log" for index in range(len(paths))]
        with ThreadPoolExecutor(args.jobs // parallel_games) as pool:
            results = list(pool.map(replay, repeat(game), paths, logs))
        if build != routes.verified_build(game):
            raise ValueError(f"{game.slug}: web build changed during replay")
        report = summarize(*inventory(game), results)
        report["failed_plans"] = failures
        report["failures"] += len(failures)
        (folder / "report.json").write_text(
            json.dumps(
                {
                    # Identical private inputs can produce identical traces on separate runs.
                    "run_id": uuid.uuid4().hex,
                    "summary": report,
                    "build": build,
                    "sessions": [
                        dict(input=str(p), **r) for p, r in zip(paths, results, strict=True)
                    ],
                },
                indent=2,
            )
            + "\n"
        )
        print(
            f"{game.slug} {report['visited']}/{report['inventory']} "
            f"({report['clean']} clean, {report['failures']} failed routes)",
            flush=True,
        )
        return game.slug, report

    with ThreadPoolExecutor(parallel_games) as pool:
        reports = dict(pool.map(measure, games))
    total = score(reports, args.minimum, args.minimum_clean)
    (output / "summary.json").write_text(
        json.dumps({"games": reports, "total": total}, indent=2) + "\n"
    )
    print(json.dumps(total))
    return int(not total["passing"])
