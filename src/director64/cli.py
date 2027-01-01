"""Director64 checkout command line. Select a game for every source-dependent action."""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys

from .project import GameSpec, repository


def run(*args):
    subprocess.run([str(a) for a in args], check=True)


# The workshop's journeys (games/findus-workshop/tests/full_probe.py) that
# start at its entry movie, which is where the web probe starts.
WORKSHOP_JOURNEYS = ("routes", "hubs", "treasure", "exit", "garden", "profiles")


def legacy_journey(game, name, output, activity=False):
    """A game's scripted journeys (games/<slug>/host/*_journey.py,
    full_regressions.py) over its web build's probe."""
    from .web import probe_path

    names = sorted(
        p.stem
        for pattern in ("*journey.py", "full_regressions.py")
        for p in (game.directory / "host").glob(pattern)
    )
    workshop = game.directory / "tests/full_probe.py"
    if workshop.is_file():
        names += WORKSHOP_JOURNEYS
    if not names:
        raise ValueError(f"{game.slug} has no scripted journeys")
    if name not in names:
        raise ValueError(f"unknown journey {name}; choose from {', '.join(names)}")
    probe = probe_path(game)
    output.mkdir(parents=True, exist_ok=True)
    if name in WORKSHOP_JOURNEYS:
        run(
            sys.executable,
            workshop,
            name,
            "--executable",
            probe,
            "--output",
            output / "replay.json",
        )
        return 0
    module = game.host(name)
    extra = [True] if activity else []
    report = module.run(probe, output, *extra)
    print(json.dumps(report))
    if report.get("status", "passing") != "passing":
        raise ValueError(f"{name} failed; inspect {output}")
    return 0


def _windows_vm_cli(argv: list[str]) -> int:
    from pathlib import Path

    from .validate import windows_runner

    parser = argparse.ArgumentParser(prog="director64 windows-vm")
    sub = parser.add_subparsers(dest="action", required=True)
    p_status = sub.add_parser("status", help="check the dedicated Lima Windows VM status")
    p_status.add_argument("--vm", default=windows_runner.DEFAULT_VM_NAME)
    p_check = sub.add_parser("check", help="verify guest Session 1 runner, Python, FFmpeg, audio")
    p_check.add_argument("--vm", default=windows_runner.DEFAULT_VM_NAME)
    p_boot = sub.add_parser("bootstrap", help="install Python, FFmpeg, and Session 1 guest runner")
    p_boot.add_argument("--vm", default=windows_runner.DEFAULT_VM_NAME)
    p_render = sub.add_parser("render-config", help="render lima.yaml from lima.yaml.tmpl")
    p_render.add_argument("--iso", type=Path, required=True, help="path to Windows x64 ISO")
    p_render.add_argument("--cpus", type=int, default=6)
    p_render.add_argument("--memory", default="8GiB")
    p_render.add_argument("--disk", default="64GiB")
    p_render.add_argument("--output", type=Path, help="write rendered YAML to this file")
    p_snap = sub.add_parser("snapshot", help="save a warm QEMU snapshot via QMP")
    p_snap.add_argument("--vm", default=windows_runner.DEFAULT_VM_NAME)
    p_snap.add_argument("--name", default=windows_runner.DEFAULT_SNAPSHOT)
    p_rest = sub.add_parser("restore", help="restore a warm QEMU snapshot via QMP")
    p_rest.add_argument("--vm", default=windows_runner.DEFAULT_VM_NAME)
    p_rest.add_argument("--name", default=windows_runner.DEFAULT_SNAPSHOT)
    args = parser.parse_args(argv)
    if args.action == "status":
        print(json.dumps(windows_runner.vm_status(args.vm), indent=2))
        return 0
    if args.action == "check":
        info = windows_runner.vm_check(args.vm)
        print(json.dumps(info, indent=2))
        return 0 if info.get("ready") else 1
    if args.action == "bootstrap":
        info = windows_runner.vm_bootstrap(args.vm)
        print(json.dumps(info, indent=2))
        return 0 if info.get("ready") else 1
    if args.action == "render-config":
        rendered = windows_runner.render_lima_config(
            windows_iso=args.iso, cpus=args.cpus, memory=args.memory, disk=args.disk
        )
        if args.output:
            args.output.parent.mkdir(parents=True, exist_ok=True)
            args.output.write_text(rendered, encoding="utf-8")
            print(args.output)
        else:
            print(rendered, end="")
        return 0
    if args.action == "snapshot":
        print(json.dumps(windows_runner.save_warm_snapshot(args.vm, args.name), indent=2))
        return 0
    if args.action == "restore":
        print(json.dumps(windows_runner.restore_warm_snapshot(args.vm, args.name), indent=2))
        return 0
    return 2


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    help_text = {
        "playtest": "RECORDING [--symptom JSON] [--minimize] [--regression REPORT] "
        "[--no-track] [--output DIR]",
        "fuzz": "Options: --duration SECONDS --episodes N --actions N --jobs N --seed N "
        "--movie NAME --replay CASE --no-minimize --output DIR --probe EXECUTABLE "
        "--prelude FILE --journeys --playtest FILE",
        "parity": "Options: --against PROBE --probe PROBE --episodes N --actions N --seed N "
        "--movie NAME --output DIR (side A defaults to the web build kept at parity/site-a)",
        "journey": "Arguments: [NAME] --list --verify-replay --output DIR --baseline DIR "
        "--repeat N "
        "--timeout SECONDS --max-slowdown RATIO --max-memory-growth RATIO; "
        "--game all runs all ports",
        "reference": "Adapter options: --backend wine|windows --vm NAME --snapshot NAME "
        "--replay PATH --output PATH --windows-version VERSION --experiment NAME --unmodified",
        "oracle": "Options: [--game SLUG|all] --probe NAME --backend wine|windows "
        "--port-only --no-cache --refresh --output DIR",
        "assess": "Options: [--game SLUG|all] --backend wine|windows --escalate-windows "
        "--skip-oracles --skip-compare --journey NAME --output DIR",
        "windows-vm": "Actions: status | render-config --iso PATH [--output PATH] | "
        "snapshot [--name NAME] | restore [--name NAME]",
        "visual": "Arguments: capture | compare | approve (local visual/audio evidence)",
        "metamorphic": "Options: --replay FILE --relation cache|chunks|clip|all --output DIR",
        "android-validate": "Replay journeys through an isolated Android validation APK",
        "compare": "Options: --journey NAME|all | --replay FILE | --original CAPTURE, "
        "--backend wine|windows --align offset|dtw --port-audio FILE --browser-capture DIR "
        "--start SECONDS --fps N --dense --window SECONDS --tolerance N --persist FRACTION "
        "--output DIR",
        "handler-coverage": "Options: --output DIR --jobs N --minimum PERCENT "
        "--metric executed|returned|player|reachable --player-report DIR --witness-report DIR",
        "regressions": "Options: --inputs DIR (repeatable) --output DIR --jobs N",
        "explore": "Options: --episodes N --seed N --date DATE --jobs N --output DIR",
        "breadth": "Options: --inputs DIR --inputs-only --output DIR --jobs N "
        "--minimum PERCENT --minimum-clean PERCENT --date DATE",
        "scan": "Options: --window-ticks N --no-explore --max-rooms N --strict --output DIR "
        "(automated glitch, flicker, transition-flash, script-error, and leak scan)",
        "gpu-parity": "Options: --tol N --sample-frames N --sample-stride N --no-explore "
        "--max-rooms N --strict --output DIR (headless Mesa GLES3 vs CPU compositor parity)",
        "ref-audit": "Options: --fps N --window SECONDS --tolerance N --persist FRACTION "
        "--align offset|dtw --jobs N --only ID --capture-journeys --backend wine|windows "
        "--strict --dense --require-audio --require-saves --output DIR "
        "(multi-capture original-projector visual audit + HTML gallery)",
        "convert": "Options: --force --output DIR (default build/<slug>/<source>/converted)",
        "web": "Options: --reconvert --serve --port N (default 18064) --no-build (docs/web.md)",
    }
    sub.add_parser("games", help="list ports and catalogued sources")
    sub.add_parser(
        "android",
        help="the Android TV player, one APK per game: build | install --game SLUG",
        add_help=False,
    )
    sub.add_parser(
        "windows-vm",
        help="manage the dedicated director64 Lima Windows reference VM",
        add_help=False,
    )
    for name in ("oracle", "assess"):
        p = sub.add_parser(name, epilog=help_text.get(name))
        p.add_argument("--game", default="all")
        p.add_argument("--source")
    for name in (
        "convert",
        "web",
        "extract",
        "repair-media",
        "fuzz",
        "playtest",
        "parity",
        "journey",
        "reference",
        "visual",
        "metamorphic",
        "android-validate",
        "compare",
        "explore",
        "breadth",
        "regressions",
        "handler-coverage",
        "scan",
        "gpu-parity",
        "ref-audit",
    ):
        p = sub.add_parser(name, epilog=help_text.get(name))
        p.add_argument("--game", required=True)
        p.add_argument("--source")
    args, remaining = parser.parse_known_args(argv)
    try:
        os.chdir(repository())
        if args.command == "android":
            from .android import main as android

            return android(remaining)
        if args.command == "windows-vm":
            return _windows_vm_cli(remaining)
        if args.command == "games":
            if remaining:
                parser.error("unexpected arguments")
            for path in sorted(repository().glob("games/*/game.toml")):
                game = GameSpec.load(path.parent.name)
                print(f"{game.slug:22} {game.data['status']:10} {game.data['title']}")
            return 0
        if args.command == "extract" and remaining:
            parser.error("unexpected arguments: " + " ".join(remaining))
        if args.command == "oracle":
            from .validate.oracle import main as oracle

            if args.game == "all":
                if args.source:
                    raise ValueError("--source requires one selected game")
                return oracle(None, remaining)
            game = GameSpec.load(args.game, args.source)
            game.activate()
            game.require_port()
            return oracle(game, remaining)
        if args.command == "assess":
            from .validate.assess import main as assess

            if args.game == "all":
                if args.source:
                    raise ValueError("--source requires one selected game")
                return assess(None, remaining)
            game = GameSpec.load(args.game, args.source)
            game.activate()
            game.require_port()
            return assess(game, remaining)
        if args.command == "handler-coverage":
            from .validate.handlers import main as handler_coverage

            if args.source:
                raise ValueError("handler coverage uses each game's default edition")
            return handler_coverage(args.game, remaining)
        if args.command == "regressions":
            from .validate.regressions import main as regressions

            if args.source:
                raise ValueError("regressions uses the default edition of each selected game")
            return regressions(args.game, remaining)
        if args.command == "explore":
            from .validate.explore import main as explore

            if args.source:
                raise ValueError("explore uses the default edition of each selected game")
            return explore(args.game, remaining)
        if args.command == "breadth":
            from .validate.breadth import main as breadth

            if args.source:
                raise ValueError("breadth uses the default edition of each selected game")
            return breadth(args.game, remaining)
        if args.command == "journey" and args.game == "all":
            from .validate.journeys import main as journeys

            if args.source:
                raise ValueError("--source requires one selected game")
            return journeys(None, remaining)
        game = GameSpec.load(args.game, args.source)
        game.activate()
        if args.command == "extract":
            from .media import extract_source

            print(extract_source(game))
            return 0
        if args.command == "repair-media":
            from .repair.media_repair import main as repair_media

            return repair_media(game, remaining)
        game.require_port()
        sys.argv = [f"director64 {args.command}", *remaining]
        if args.command == "convert":
            from .build_lock import conversion
            from .convert import main as convert

            with conversion(game):
                return convert(remaining)
        if args.command == "web":
            from .web import main as web

            return web(game, remaining)
        if args.command == "playtest":
            from .validate.playtest import main as playtest

            return playtest(game, remaining)
        if args.command == "fuzz":
            from .validate.fuzz import main as fuzz

            return fuzz(game, remaining)
        if args.command == "parity":
            from .validate.parity import main as parity

            return parity(game, remaining)
        if args.command == "journey":
            from .validate.journeys import main as journeys

            return journeys(game, remaining)
        if args.command == "visual":
            from .validate.visual import main as visual

            return visual(game, remaining)
        if args.command == "metamorphic":
            from .validate.metamorphic import main as metamorphic

            return metamorphic(game, remaining)
        if args.command == "android-validate":
            from .validate.android_validation import main as android_validate

            return android_validate(game, remaining)
        if args.command == "compare":
            from .validate.compare import main as compare

            return compare(game, remaining)
        if args.command == "reference":
            from .validate.reference import main as reference

            return reference(game, remaining)
        if args.command == "scan":
            from .validate.scan import main as scan

            return scan(game, remaining)
        if args.command == "gpu-parity":
            from .validate.gpu_parity import main as gpu_parity

            return gpu_parity(game, remaining)
        if args.command == "ref-audit":
            from .validate.ref_audit import main as ref_audit

            return ref_audit(game, remaining)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"director64: {error}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
