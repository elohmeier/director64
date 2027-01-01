"""Measure isolated Lingo bytecode execution separately from player journeys."""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import subprocess
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from .. import convert, web
from ..project import GameSpec, repository
from . import breadth, dispatch, routes
from .handler_args import HandlerArguments, has_receiver

EXECUTED = {"returned", "yielded", "budget", "aborted", "script_error", "error"}
SKIPPED = {"missing", "setup", "dispatch", "no_step", "signal"}
KEY = ("movie", "cast", "member", "script_type", "name")


def build_probe(root: Path, output: Path) -> Path:
    binary = output / "handler-probe"
    manifest = root / "runtime/Cargo.toml"
    cargo = ["cargo", "build", "--locked", "--release", "--lib", "--manifest-path", str(manifest)]
    subprocess.run(cargo, cwd=root, check=True)
    target = Path(os.environ.get("CARGO_TARGET_DIR", root / "runtime/target"))
    clock = output / "probe-clock.o"
    subprocess.run(
        [
            "rustc",
            "--edition=2024",
            "--crate-type=lib",
            "--emit=obj",
            "-O",
            "--extern",
            f"director64_runtime={target}/release/libdirector64_runtime.rlib",
            "-L",
            f"dependency={target}/release/deps",
            "tools/validation/probe-clock.rs",
            "-o",
            clock,
        ],
        cwd=root,
        check=True,
    )
    includes = ("director", "flash", "lingo", "interaction", "storage", "package", "compositor")
    command = [
        os.environ.get("CC", "cc"),
        "-std=c17",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-pedantic",
        "-O2",
        *(f"-Iruntime/{name}" for name in includes),
        "-idirafter",
        "runtime/session",
        "tools/validation/handler-probe.c",
        clock,
        str(target / "release/libdirector64_runtime.a"),
        "-lpthread",
        "-ldl",
        "-lm",
        "-o",
        str(binary),
    ]
    subprocess.run(command, cwd=root, check=True)
    return binary


def identity(handler):
    return "/".join(str(handler[k]) for k in KEY)


def request(handler, mode, args):
    parts = [*(str(handler[k]) for k in KEY), str(int(has_receiver(handler))), mode, *args]
    if any(not s or any(c in s for c in "\t\r\n\0") for s in parts):
        raise ValueError(f"invalid probe field for {identity(handler)}")
    return "\t".join(parts) + "\n"


def decode(line):
    status, count, kind, value, message = line.split("\t")
    steps = int(count)
    if status not in EXECUTED | SKIPPED or steps < 0 or (status in EXECUTED) != (steps > 0):
        raise ValueError(f"inconsistent probe status {status!r} with {steps} steps")
    row = dict(status=status, steps=steps)
    if status == "returned":
        row["type"] = int(kind)
        if kind in {"2", "3"}:
            row["value"] = bytes.fromhex(value).decode(errors="replace")
        elif kind in {"5", "6"}:
            row["value"] = int(value)
        elif kind == "1":
            row["value"] = float(value)
    if status == "signal":
        row["signal"] = int(value)
    if message:
        row["diagnostic"] = bytes.fromhex(message).decode(errors="replace")
    return row


# Lingo return types from lingo_runtime.h. Check only side-effect-free
# scalar expressions, empty handlers and explicit list constructors.
VOID, NUMBER, STRING, SYMBOL, LIST, PROPLIST = 0, 1, 2, 3, 5, 6
CONSTANTS = {
    "return": (STRING, "\r"),
    "space": (STRING, " "),
    "empty": (STRING, ""),
    "quote": (STRING, '"'),
    "tab": (STRING, "\t"),
    "enter": (STRING, "\x03"),
    "backspace": (STRING, "\b"),
    "void": (VOID, None),
    "true": (NUMBER, 1),
    "false": (NUMBER, 0),
    "pi": (NUMBER, math.pi),
}


def constant(expr, shadowed):
    match expr:
        case None:
            return VOID, None
        case ["number", n] if abs(n) < 2**31:
            return NUMBER, n
        case ["unary", "-", ["number", n]] if abs(n) < 2**31:
            return NUMBER, -n
        case ["string", s]:
            return STRING, s
        case ["symbol", s]:
            return SYMBOL, s.lower()
        case ["variable", name] if name not in shadowed:
            return CONSTANTS.get(name)
        case ["binary", "&" | "&&" as op, a, b]:
            left, right = constant(a, shadowed), constant(b, shadowed)
            if left and right and left[0] == right[0] == STRING:
                return STRING, left[1] + (" " if op == "&&" else "") + right[1]
        case ["list", items]:
            return LIST, len(items)
        case ["proplist", pairs]:
            return PROPLIST, len(pairs)
    return None


def expected(handler):
    body = [stmt for stmt in handler["body"] if stmt["op"] != "global"]
    match body:
        case []:
            return VOID, None
        case [{"op": "return", "value": expr}]:
            shadowed = set(
                handler["parameters"] + handler["properties"] + handler["script_globals"]
            )
            return constant(expr, shadowed)
    return None


def matches(row, wanted):
    kind, value = wanted
    actual = row.get("value")
    if row["type"] == SYMBOL:
        actual = actual.lower()
    return row["type"] == kind and actual == value


def failure_group(row):
    """Keep the original diagnostic in the case. Group only the summary."""
    message = row.get("diagnostic", "")
    message = re.sub(r"^.*?:\d+:[^:]+:\d+: ", "", message)
    if message.startswith("unimplemented method:") and message.endswith("(receiver 0)"):
        return "method on VOID"
    if message.startswith("unimplemented call:"):
        return message
    return message.partition(":")[0] or row["status"]


def exercise(binary, package, abi, handlers, vectors, results, jobs):
    if not jobs:
        return
    lines = []
    for key, mode, index in jobs:
        args = vectors[key][index]
        lines.append(request(handlers[key], mode, args))
    # Never use a crash or a missing output row as positive coverage.
    proc = subprocess.run(
        [binary, package, abi],
        input="".join(lines).encode(),
        stdout=subprocess.PIPE,
        check=True,
        timeout=600,
    )
    for line, (key, mode, index) in zip(
        proc.stdout.decode("ascii").splitlines(), jobs, strict=True
    ):
        row = decode(line)
        if row["status"] == "returned" and (wanted := expected(handlers[key])) is not None:
            row["matched"] = matches(row, wanted)
            if not row["matched"]:
                row["expected"] = wanted
        results[key].append(dict(context=mode, args=vectors[key][index], **row))


def summarize(results, player, required_checks=()):
    inventory = set(results)
    hits, returned, yielded, checked, wrong, signals = (set() for _ in range(6))
    counts = Counter()
    for key, attempts in results.items():
        for row in attempts:
            status = row["status"]
            counts[status] += 1
            if row["steps"] and status in EXECUTED:
                hits.add(key)
            if status == "returned":
                returned.add(key)
            if status == "yielded":
                yielded.add(key)
            if status == "signal":
                signals.add(key)
            if "matched" in row:
                checked.add(key)
                if not row["matched"]:
                    wrong.add(key)
    wrong.update(set(required_checks) - checked)
    # Use the first actual execution for each unresolved target. A later
    # failed startup must not replace the error encountered in the handler.
    unresolved = hits - returned - yielded
    groups = {}
    for key in sorted(unresolved):
        primary = next(row for row in results[key] if row["steps"])
        group = groups.setdefault(failure_group(primary), dict(count=0, player=0, example=key))
        group["count"] += 1
        group["player"] += int(key in player)
    return dict(
        inventory=len(inventory),
        executed=len(hits),
        returned=len(returned),
        yielded_only=len(yielded - returned),
        other_executed=len(unresolved),
        other_in_player=len(unresolved & player),
        failure_groups=groups,
        player=len(player & inventory),
        combined=len((player & inventory) | hits),
        player_or_returned=len((player & inventory) | returned),
        checked=len(checked),
        mismatches=len(wrong),
        signals=len(signals),
        attempts=dict(sorted(counts.items())),
        unexecuted=sorted(inventory - hits),
        mismatch_ids=sorted(wrong),
        signal_ids=sorted(signals),
    )


def _reports(game, directories, build):
    for directory in directories:
        path = directory / game.slug / "report.json"
        if not path.is_file():
            continue
        raw = path.read_bytes()
        report = json.loads(raw)
        if report["build"] != build:
            raise ValueError(f"{path}: stale player replay")
        yield hashlib.sha256(raw).hexdigest(), report["sessions"]


def _input(game, session):
    path = Path(session["input"])
    raw = path.read_bytes()
    if (
        session["source"] != game.source["sha256"]
        or hashlib.sha256(raw).hexdigest() != session["sha256"]
    ):
        raise ValueError(f"{path}: changed player input or source")
    return path, raw


def player_hits(game, directories):
    if not directories:
        return set()
    reached = set()
    for _, sessions in _reports(game, directories, routes.verified_build(game)):
        for session in sessions:
            if session["alerts"] or session["error"] or session["expectation"] is False:
                continue
            _input(game, session)
            reached.update(session["handlers"])
    return reached


def _verified_hits(game, directories, build, inventory, *, require_outcome):
    hits, reports = set(), set()
    for digest, sessions in _reports(game, directories, build):
        reports.add(digest)
        for session in sessions:
            # Even failed or unchecked replays can demonstrate player reach.
            if require_outcome and (
                session["alerts"] or session["error"] or session["expectation"] is not True
            ):
                continue
            path, raw = _input(game, session)
            item, commands, calendar, seed = breadth.replay_input(game, path, raw)
            if (
                session["game"] != game.slug
                or session["date"] != calendar
                or session["seed"] != seed
                or session["commands"] != len(commands)
                or session["shortcut"] != item.get("shortcut", False)
                or (require_outcome and not (item.get("expect") or item.get("checks")))
            ):
                raise ValueError(f"{path}: player session differs from input")
            hits.update(session["handlers"])
    return hits & inventory, reports


def reachability(game, directories, witnesses, inventory):
    """Measure clean replay of an independent, fixed set of witnessed handlers."""
    build = routes.verified_build(game)
    observed, baseline = _verified_hits(game, witnesses, build, inventory, require_outcome=False)
    player, current = _verified_hits(game, directories, build, inventory, require_outcome=True)
    if not observed:
        raise ValueError(f"{game.slug}: missing or empty player witness set")
    if not current:
        raise ValueError(f"{game.slug}: missing current player report")
    if current & baseline:
        raise ValueError(f"{game.slug}: replay the inputs independently of the witness reports")
    return player, dict(
        witness_reports=sorted(baseline),
        player_reports=sorted(current),
        witnessed=sorted(observed),
        missing=sorted(observed - player),
        new_player=sorted(player - observed),
    )


def measure(game, binary, output, directories, witnesses=()):
    package = game.work / "converted/game.d64p"
    receipt = json.loads((package.parent / "manifest.json").read_bytes())
    abi = web.abi_digest(game.root).hex()
    digest = web.sha256(package)
    if (
        receipt["source_sha256"] != game.source["sha256"]
        or receipt["abi"] != abi
        or receipt["sha256"]["game.d64p"] != digest
        or receipt["converter"] != convert.converter_revision(game.root)
        or receipt["profile_sha256"] != convert.profile_sha256(game)
    ):
        raise ValueError(f"{game.slug}: stale conversion")
    program_path, model_path = game.work / "program.json", game.work / "model.json"
    program_bytes, model_bytes = program_path.read_bytes(), model_path.read_bytes()
    program, model = json.loads(program_bytes), json.loads(model_bytes)
    generator = HandlerArguments(program, model)
    handlers = {identity(h): h for h in program["handlers"]}
    if not handlers or len(handlers) != len(program["handlers"]):
        raise ValueError(f"{game.slug}: empty inventory or duplicate handler")
    lines = subprocess.check_output([binary, package, abi, "--dispatch-inventory"])
    inventory = dispatch.inventory(lines.decode().splitlines())
    if inventory[2].keys() != handlers.keys():
        raise ValueError(f"{game.slug}: packaged handler table differs from program")
    vectors = {key: generator.candidates(h) for key, h in handlers.items()}
    results = {key: [] for key in handlers}

    def batch(jobs):
        exercise(binary, package, abi, handlers, vectors, results, jobs)

    batch([(key, "placement", 0) for key in handlers])
    # Some script placements need a running game. Isolate their entry at
    # frame one. Try remaining inferred call-site vectors independently.
    batch([(key, "first", 0) for key, rows in results.items() if not rows[0]["steps"]])
    batch(
        [
            (key, rows[-1]["context"], i)
            for key, rows in results.items()
            for i in range(1, len(vectors[key]))
        ]
    )
    batch(
        [
            (key, "startup", 0)
            for key, rows in results.items()
            if all(r["status"] not in {"returned", "yielded"} for r in rows)
        ]
    )

    # Probe outstanding errors with globals set by the real entry movie.
    # This still uses a synthetic jump to the target, so remains unit-only.
    entry = game.data["port"]["entry_movie"]
    batch(
        [
            (key, f"entry:{entry}", 0)
            for key, rows in results.items()
            if all(r["status"] not in {"returned", "yielded"} for r in rows)
        ]
    )
    evidence = None
    if witnesses:
        player, evidence = reachability(game, directories, witnesses, set(handlers))
    else:
        player = player_hits(game, directories)
    # Scalar constants and empty handlers must complete. For list expressions
    # dynamic items may need live game state. Check their shape when they return.
    required = {
        key
        for key, handler in handlers.items()
        if (want := expected(handler)) is not None and want[0] not in {LIST, PROPLIST}
    }
    summary = summarize(results, player, required)
    observed = set(player)
    if evidence:
        observed.update(evidence["witnessed"])
        summary["witnessed"] = len(evidence["witnessed"])
        summary["reachable"] = summary["witnessed"] - len(evidence["missing"])
        summary["new_player"] = len(evidence["new_player"])
    review = dispatch.audit(handlers, inventory, observed)
    summary["dispatch"] = {name: len(keys) for name, keys in review.items()}
    if (
        web.sha256(package) != digest
        or program_bytes != program_path.read_bytes()
        or model_bytes != model_path.read_bytes()
    ):
        raise ValueError(f"{game.slug}: package changed during probes")
    data = dict(
        game=game.slug,
        source=game.source["sha256"],
        package=digest,
        program=hashlib.sha256(program_bytes).hexdigest(),
        model=hashlib.sha256(model_bytes).hexdigest(),
        abi=abi,
        player=sorted(player & set(handlers)),
        dispatch=review,
        summary=summary,
        cases=results,
    )
    if evidence:
        data["reachability"] = evidence
    (output / f"{game.slug}.json").write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")
    print(
        f"{game.slug} {summary['executed']}/{len(handlers)} executed, "
        f"{summary['returned']} returned, {summary['player']} player",
        flush=True,
    )
    return game.slug, summary


def score(reports, minimum, metric="executed"):
    fields = (
        "inventory",
        "executed",
        "returned",
        "yielded_only",
        "other_executed",
        "other_in_player",
        "player",
        "combined",
        "player_or_returned",
        "checked",
        "mismatches",
        "signals",
    )
    total = {field: sum(row[field] for row in reports.values()) for field in fields}
    groups = {}
    for slug, report in reports.items():
        for reason, row in report["failure_groups"].items():
            group = groups.setdefault(
                reason, dict(count=0, player=0, example=f"{slug}/{row['example']}")
            )
            group["count"] += row["count"]
            group["player"] += row["player"]
    denominator = total["inventory"]
    if metric == "reachable":
        for field in ("witnessed", "reachable", "new_player"):
            total[field] = sum(row[field] for row in reports.values())
        denominator = total["witnessed"]
    required = math.ceil(denominator * minimum / 100)
    counts = Counter()
    for row in reports.values():
        counts.update(row.get("dispatch", {}))
    if counts:
        total["dispatch"] = dict(counts)
        total["player_upper_bound"] = total["inventory"] - counts["no_path"] - counts["no_score"]
    reached = denominator > 0 and total[metric] >= required
    return total | dict(
        failure_groups=dict(sorted(groups.items(), key=lambda item: -item[1]["count"])),
        metric=metric,
        denominator=denominator,
        required=required,
        coverage_met=reached,
        passing=reached and not total["signals"] and not total["mismatches"],
    )


def main(slug, argv):
    parser = argparse.ArgumentParser(prog="director64 handler-coverage")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--minimum", type=float, default=95)
    parser.add_argument(
        "--metric", choices=["executed", "returned", "player", "reachable"], default="executed"
    )
    parser.add_argument(
        "--witness-report",
        action="append",
        type=Path,
        default=[],
        help="prior breadth report that fixes the reachable handler target",
    )
    parser.add_argument("--player-report", action="append", type=Path, default=[])
    parser.add_argument("--output", type=Path, default=Path("build/validation/handlers"))
    args = parser.parse_args(argv)
    if not 0 <= args.minimum <= 100 or args.jobs < 1:
        parser.error("minimum must be 0..100 and jobs must be positive")
    root = repository()
    output = args.output.resolve()
    if not output.is_relative_to(root / "build"):
        parser.error("private results must stay under build/")
    if any(not p.is_dir() for p in args.player_report + args.witness_report):
        parser.error("missing player report directory")
    if args.metric in {"player", "reachable"} and not args.player_report:
        parser.error(f"--metric {args.metric} requires --player-report")
    if (args.metric == "reachable") != bool(args.witness_report):
        parser.error("use --metric reachable and --witness-report together")
    games = (
        [GameSpec.load(slug)]
        if slug != "all"
        else [GameSpec.load(p.parent.name) for p in sorted(root.glob("games/*/game.toml"))]
    )
    output.mkdir(exist_ok=True, parents=True)
    binary = build_probe(root, output)
    with ThreadPoolExecutor(args.jobs) as pool:
        reports = dict(
            pool.map(
                lambda g: measure(g, binary, output, args.player_report, args.witness_report),
                (g for g in games if g.data["status"] != "catalogued"),
            )
        )
    total = score(reports, args.minimum, args.metric)
    (output / "summary.json").write_text(
        json.dumps(dict(total=total, games=reports, probe=web.sha256(binary)), indent=2) + "\n"
    )
    print(json.dumps({key: value for key, value in total.items() if key != "failure_groups"}))
    return int(not total["passing"])
