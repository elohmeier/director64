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
        run(sys.executable, workshop, name, "--executable", probe,
            "--output", output / "replay.json")
        return 0
    module = game.host(name)
    extra = [True] if activity else []
    report = module.run(probe, output, *extra)
    print(json.dumps(report))
    if report.get("status", "passing") != "passing":
        raise ValueError(f"{name} failed; inspect {output}")
    return 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    help_text = {
        "fuzz": "Options: --duration SECONDS --episodes N --actions N --jobs N --seed N "
        "--movie NAME --replay CASE --no-minimize --output DIR --probe EXECUTABLE "
        "--prelude FILE",
        "parity": "Options: --against PROBE --probe PROBE --episodes N --actions N --seed N "
        "--movie NAME --output DIR (side A defaults to the web build kept at parity/site-a)",
        "journey": "Arguments: [NAME] --list --output DIR --baseline DIR --repeat N "
        "--timeout SECONDS --max-slowdown RATIO --max-memory-growth RATIO; "
        "--game all runs all ports",
        "reference": "Adapter options: --replay PATH --output PATH --windows-version VERSION "
        "--experiment NAME --unmodified",
        "visual": "Arguments: capture | compare | approve (local visual/audio evidence)",
        "metamorphic": "Options: --replay FILE --relation cache|chunks|clip|all --output DIR",
        "android-validate": "Replay journeys through an isolated Android validation APK",
        "compare": "Options: --journey NAME|all | --replay FILE | --original CAPTURE, "
        "--start SECONDS --fps N --window SECONDS --tolerance N --persist FRACTION --output DIR",
        "convert": "Options: --force --output DIR (default build/<slug>/<source>/converted)",
        "web": "Options: --reconvert --serve --port N (default 18064) --no-build (docs/web.md)",
    }
    sub.add_parser("games", help="list ports and catalogued sources")
    sub.add_parser(
        "android",
        help="the Android TV player, one APK per game: build | install --game SLUG",
        add_help=False,
    )
    for name in (
        "convert",
        "web",
        "extract",
        "repair-media",
        "fuzz",
        "parity",
        "journey",
        "reference",
        "visual",
        "metamorphic",
        "android-validate",
        "compare",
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
        if args.command == "games":
            if remaining:
                parser.error("unexpected arguments")
            for path in sorted(repository().glob("games/*/game.toml")):
                game = GameSpec.load(path.parent.name)
                print(f"{game.slug:22} {game.data['status']:10} {game.data['title']}")
            return 0
        if args.command == "extract" and remaining:
            parser.error("unexpected arguments: " + " ".join(remaining))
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
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"director64: {error}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
