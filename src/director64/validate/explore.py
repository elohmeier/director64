"""Generate checked player replays from a live journey prefix and timed interactions."""

from __future__ import annotations

import argparse
import json
import random
import re
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, date, datetime
from pathlib import Path

from ..project import GameSpec, repository
from . import breadth, journeys, routes
from .regressions import write_json


def scenarios(game):
    path = game.directory / "explore.json"
    data = json.loads(path.read_bytes())
    items = data.get("scenarios") if isinstance(data, dict) else None
    if not isinstance(items, list) or not items or data.get("schema_version") != 1:
        raise ValueError(f"{path}: expected schema_version 1 and nonempty scenarios")
    seen = set()
    for item in items:
        required = {"name", "route", "through", "cycles", "steps"}
        if (not isinstance(item, dict)
                or not required <= item.keys() <= required | {"setup", "finish", "game_seed"}
                or not all(isinstance(item[k], str) for k in ("name", "route", "through"))
                or not re.fullmatch("[a-z0-9][a-z0-9_-]*", item["name"])
                or item["name"] in seen):
            raise ValueError(f"{path}: invalid or duplicate scenario")
        seen.add(item["name"])
        game_seed = item.get("game_seed", 0)
        if type(game_seed) is not int or not 0 <= game_seed <= 0xFFFFFFFF:
            raise ValueError(f"{path}: invalid game seed")
        bounds = item["cycles"]
        if (not isinstance(bounds, list) or len(bounds) != 2 or
                any(type(n) is not int for n in bounds) or not 1 <= bounds[0] <= bounds[1] <= 64):
            raise ValueError(f"{path}: cycles must be [minimum, maximum] within 1..64")
        if (not isinstance(item.get("setup", []), list)
                or not isinstance(item.get("finish", []), list)
                or not isinstance(item["steps"], list) or not item["steps"]):
            raise ValueError(f"{path}: expected arrays and nonempty steps")
        labels = set()
        for step in item.get("setup", []) + item["steps"] + item.get("finish", []):
            if (not isinstance(step, dict) or set(step) - {
                    "label", "commands", "expect", "control", "control_expect", "region"}
                    or not isinstance(step.get("label"), str) or not step["label"]
                    or step["label"] in labels or not isinstance(step.get("commands"), list)
                    or not step["commands"] or not isinstance(step.get("expect"), dict)
                    or not step["expect"]
                    or ("region" in step) != ("changed_pixels" in step["expect"])):
                raise ValueError(f"{path}: steps need unique labels, commands and expectations")
            journeys.validate_control(step)
            labels.add(step["label"])
        if not any(step["expect"].keys() - {"movie", "frame", "tick", "script_errors", "quit"}
                   for step in item["steps"]):
            raise ValueError(f"{path}: each cycle needs a gameplay expectation")
    return items


def opening(game, scenario):
    kind, _, name = scenario["route"].partition(":")
    if kind not in ("journey", "breadth"):
        raise ValueError("expected journey:NAME or breadth:NAME")
    plans = journeys.plans(game, "journeys.json" if kind == "journey" else "breadth.json")
    plan = next((p for p in plans if p["name"] == name), {})
    steps = plan.get("steps", [])
    matches = [i for i, step in enumerate(steps) if step.get("label") == scenario["through"]]
    if len(matches) != 1 or not steps[matches[0]].get("expect"):
        raise ValueError(f"{scenario['name']}: need one checked opening label")
    return dict(plan, steps=steps[:matches[0] + 1])


def sample(command, rng):
    """Only tick durations may vary. Check both endpoints even on short campaigns."""
    if isinstance(command, str) and (match := re.fullmatch(
            r"(step|pad) ([0-9]+)\.\.([0-9]+) (.+)", command)):
        kind, low, high, tail = match.groups()
        if not 1 <= int(low) <= int(high) <= 100000:
            raise ValueError(f"invalid tick range: {command}")
        return f"{kind} {rng.randint(int(low), int(high))} {tail}"
    return command


def generate(game, scenario, plan, prefix, calendar, seed, index):
    # Independent streams keep results stable across job counts, filters and larger runs.
    rng = random.Random(f"{seed}/{game.slug}/{scenario['name']}/{index}")
    commands = prefix["commands"].copy()
    checks = prefix["checks"].copy()
    if not any(c["at"] == len(commands) and c["label"] == scenario["through"] for c in checks):
        raise ValueError(f"{scenario['name']}: did not reach opening checkpoint")
    cycles = rng.randint(*scenario["cycles"])
    stage = plan.get("stage", [800, 600])
    groups = [("setup", scenario.get("setup", []))]
    groups.extend((str(i + 1), scenario["steps"]) for i in range(cycles))
    groups.append(("finish", scenario.get("finish", [])))
    for cycle, steps in groups:
        for step in steps:
            before = len(commands)
            commands.extend(sample(c, rng) for c in step["commands"])
            label = f"{cycle}/{step['label']}"
            checks.append(journeys.checkpoint(step, label, before, len(commands), stage))
    return dict(commands=commands, checks=checks, source=game.source["sha256"],
                shortcut="keyboard-shortcut" in plan["covers"], date=calendar,
                seed=scenario.get("game_seed", rng.getrandbits(32)), cycles=cycles)


def run(game, output, args):
    game.require_port()
    items = scenarios(game)
    build = routes.verified_build(game)
    folder = output / game.slug
    inputs = output / "inputs" / game.slug
    inputs.mkdir(parents=True)
    cases = []
    for scenario in items:
        name = scenario["name"]
        plan = opening(game, scenario)
        start = folder / name
        journeys.run_script(game, plan, start, date=args.date)
        prefix = json.loads((start / "replay.json").read_bytes())
        for index in range(args.episodes):
            item = generate(game, scenario, plan, prefix, args.date, args.seed, index)
            path = inputs / f"{name}-{index}.json"
            write_json(path, item)
            breadth.replay_input(game, path, path.read_bytes())
            cases.append(path)

    def play(path):
        result = breadth.replay(game, path, folder / f"{path.stem}.log")
        case = json.loads(path.read_bytes())
        row = outcome(path, case, result)
        if not row["passed"]:
            save_failure(game, folder, path, case, row)
        return row

    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(play, cases))
    if build != routes.verified_build(game):
        raise ValueError(f"{game.slug}: web build changed during exploration")
    failed = sum(not r["passed"] for r in results)
    report = dict(game=game.slug, build=build, seed=args.seed, date=args.date,
                  episodes=args.episodes, cases=results, failures=failed)
    write_json(folder / "report.json", report)
    print(f"{game.slug}: {len(results)} episodes, {failed} failed", flush=True)
    return not failed


def outcome(path, case, result):
    required = [(c["label"], c["control"]) for c in case["checks"] if "control" in c]
    observed = [(c["label"], c["field"]) for c in result["controls"] if not c["error"]]
    error = result["error"]
    if not error and not result["alerts"]:
        if result["expectation"] is not True:
            error = "expectations did not pass"
        elif observed != required:
            error = "missing or failed input control"
    return dict(input=str(path), sha256=result["sha256"], cycles=case["cycles"],
                planned_checks=len(case["checks"]), controls=result["controls"],
                passed=not error and not result["alerts"], error=error,
                alerts=result["alerts"], failed_command=result["failed_command"])


def save_failure(game, folder, path, case, row):
    """Keep the original. Promote a shorter prefix only if it fails identically."""
    failure = folder.parent / "failures" / game.slug / path.name
    failure.parent.mkdir(parents=True, exist_ok=True)
    end = row["failed_command"]
    if end and end < len(case["commands"]):
        shorter = dict(case, commands=case["commands"][:end],
                       checks=[c for c in case["checks"] if c["at"] <= end])
        candidate = folder / f"{path.stem}.prefix.json"
        write_json(candidate, shorter)
        replay = breadth.replay(game, candidate, folder / f"{path.stem}.prefix.log")
        if all(replay[k] == row[k] for k in ("error", "alerts", "failed_command")):
            row["reproduced_prefix"] = end
            candidate.replace(failure)
            return
        candidate.unlink()
    write_json(failure, case)


def main(slug, argv):
    parser = argparse.ArgumentParser(prog="director64 explore")
    parser.add_argument("--episodes", type=int, default=4, help="episodes per scenario")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--seed", type=int, default=42)
    parser.add_argument("--date", default=journeys.calendar_date())
    parser.add_argument("--output", type=Path)
    args = parser.parse_args(argv)
    args.date = date.fromisoformat(args.date).isoformat()
    if args.jobs < 1 or args.episodes < 1:
        parser.error("jobs and episodes must be positive")
    root = repository()
    stamp = datetime.now(UTC).strftime("%Y%m%dT%H%M%S.%fZ")
    output = (args.output or root / "build/validation/explore" / stamp).resolve()
    if not output.is_relative_to(root / "build") or output.exists():
        parser.error("choose a new output directory under build/")
    slugs = ([p.parent.name for p in sorted(root.glob("games/*/explore.json"))]
             if slug == "all" else [slug])
    if not slugs:
        raise ValueError("no exploration scenarios")
    print(output, flush=True)
    results = [run(GameSpec.load(s), output, args) for s in slugs]
    return int(not all(results))
