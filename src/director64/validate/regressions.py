"""Keep local defect inputs across builds, independently of coverage selection."""

from __future__ import annotations

import argparse
import hashlib
import json
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, datetime
from pathlib import Path

from ..project import GameSpec, repository
from . import breadth, routes


def write_json(path, data):
    temporary = path.with_suffix(".tmp")
    temporary.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
    temporary.replace(path)


def register(game, folder, path):
    """Deduplicate by player input. Allow adding checks to an unasserted recording."""
    item, commands, calendar, seed = breadth.replay_input(game, path, path.read_bytes())
    recording = dict(commands=commands, date=calendar, seed=seed, source=game.source["sha256"])
    key = hashlib.sha256(json.dumps(recording, sort_keys=True).encode()).hexdigest()
    dest = folder / f"{key}.json"
    case = json.loads(dest.read_bytes()) if dest.exists() else recording
    for field in ("expect", "checks"):
        if item.get(field):
            if field in case and case[field] != item[field]:
                raise ValueError(f"{path}: conflicting {field} for {key}")
            case[field] = item[field]
    if item.get("shortcut"):
        case["shortcut"] = True
    if item.get("error"):
        case["reports"] = sorted(set(case.get("reports", [])) | {str(item["error"])})
    write_json(dest, case)
    return dest


def classify(case, result, previous):
    failed = bool(result["alerts"] or result["error"])
    fields = set(case.get("expect", {}))
    for check in case.get("checks", []):
        fields.update(check["expect"])
    effect = fields - {"movie", "frame", "tick", "script_errors", "quit"}
    if failed:
        status = "regressed" if previous.get("passed") else "failing"
    elif result["expectation"] and effect:
        status = "asserted"
    else:
        status = "unverified"
    return dict(status=status, passed=status == "asserted" or previous.get("passed", False),
                reported=case.get("reports", []), error=result["error"], alerts=result["alerts"],
                failed_command=result["failed_command"], controls=result["controls"],
                final_movie=result["final_movie"], input_sha256=result["sha256"])


def run(game, root, inputs, jobs):
    folder = root / game.slug
    cases = folder / "cases"
    cases.mkdir(parents=True, exist_ok=True)
    for source in inputs:
        for path in sorted((source / game.slug).glob("*.json")):
            register(game, cases, path)
    paths = sorted(cases.glob("*.json"))
    if not paths:
        raise ValueError(f"{game.slug}: no recorded defects")
    build = routes.verified_build(game)
    current = folder / "latest.json"
    previous = json.loads(current.read_bytes())["cases"] if current.exists() else {}
    output = folder / datetime.now(UTC).strftime("%Y%m%dT%H%M%S.%fZ")
    output.mkdir()

    def replay(path):
        result = breadth.replay(game, path, output / f"{path.stem}.log")
        return path.stem, classify(json.loads(path.read_bytes()), result,
                                   previous.get(path.stem, {}))

    with ThreadPoolExecutor(jobs) as pool:
        results = dict(pool.map(replay, paths))
    if routes.verified_build(game) != build:
        raise ValueError(f"{game.slug}: build changed during regression run")
    counts = Counter(case["status"] for case in results.values())
    report = dict(game=game.slug, platform="node-wasm", build=build, run=output.name,
                  counts=counts, cases=results)
    write_json(output / "report.json", report)
    write_json(current, report)
    print(game.slug, dict(counts), current)
    return counts["asserted"] == len(paths)


def main(slug, argv):
    parser = argparse.ArgumentParser(prog="director64 regressions")
    parser.add_argument("--inputs", action="append", type=Path, default=[])
    parser.add_argument("--output", type=Path, default=Path("build/validation/regressions"))
    parser.add_argument("--jobs", type=int, default=2)
    args = parser.parse_args(argv)
    root = args.output.resolve()
    if not root.is_relative_to(repository() / "build"):
        parser.error("private regression data must stay under build/")
    if args.jobs < 1 or any(not p.is_dir() for p in args.inputs):
        parser.error("expected existing input directories and positive jobs")
    if slug == "all":
        slugs = {p.parent.parent.name for p in root.glob("*/cases/*.json")}
        slugs.update(p.parent.name for source in args.inputs for p in source.glob("*/*.json"))
    else:
        slugs = {slug}
    results = [run(GameSpec.load(s), root, args.inputs, args.jobs) for s in sorted(slugs)]
    return 0 if results and all(results) else 1
