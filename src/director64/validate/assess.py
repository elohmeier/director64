"""Cross-game Windows reference assessment scorecard and automatic triage.

Aggregates automated Lingo micro-oracles (`oracle.py`) and full-game
differential journey comparisons (`compare.py`) across games, classifies
findings into actionable triage buckets (`pass`, `sync-error`, `wine-only`,
`unconfirmed-wine-divergence`, `confirmed-port-divergence`), optionally
escalates Wine divergences to the dedicated `director64-windows` Lima VM, and
writes both `scorecard.json` and a self-contained `index.html` report under
`build/validation/assessment/`.
"""

from __future__ import annotations

import argparse
import html
import json
import subprocess
from datetime import UTC, datetime
from pathlib import Path

from ..project import GameSpec, repository


def evaluate_report_issues(
    report: dict,
    *,
    max_non_text_fraction: float = 0.005,
    max_dtw_cost: float = 45.0,
    min_pacing: float = 0.65,
    max_pacing: float = 1.50,
) -> dict:
    """Inspect a `compare.py` report and extract structured issues and sync diagnostics."""
    compared = [m for m in report.get("movies", []) if m.get("status") == "compared"]
    if not compared:
        return {
            "sync_error": True,
            "issues": ["no movie had enough overlapping frames to compare"],
            "max_non_text_fraction": 0.0,
            "max_text_fraction": 0.0,
            "worst_pacing_ratio": 1.0,
            "motion_issues": [],
        }

    issues: list[str] = []
    motion_issues: list[str] = []
    max_non_text = 0.0
    max_text = 0.0
    worst_pacing = 1.0
    sync_error = False

    if len(compared) != len(report.get("movies", [])) or report.get("unmatched_samples"):
        sync_error = True
        issues.append("incomplete coverage of visits or interaction samples")

    for movie in compared:
        name = movie["movie"]
        dtw_cost = float(movie.get("dtw_mean_cost", 0.0))
        if dtw_cost > max_dtw_cost:
            sync_error = True
            issues.append(f"{name}: high DTW alignment cost ({dtw_cost:.1f} > {max_dtw_cost})")
        non_text = float(
            movie.get("persistent_non_text_fraction", movie.get("persistent_fraction", 0.0))
        )
        text_frac = float(movie.get("persistent_text_fraction", 0.0))
        max_non_text = max(max_non_text, non_text)
        max_text = max(max_text, text_frac)
        if non_text > max_non_text_fraction:
            issues.append(
                f"{name}: non-text persistent diff {non_text:.1%} > {max_non_text_fraction:.1%}"
            )
        if movie.get("largest_non_text_region", 0) >= 256:
            issues.append(f"{name}: persistent non-text region of at least 256 pixels")
        response = movie.get("input_response", {})
        if response.get("fraction", 0) >= 0.02:
            issues.append(
                f"{name}: sustained input response difference "
                f"{response['fraction']:.1%} at sample {response['anchor']} in {response['rect']}"
            )
        pacing = float(movie.get("pacing_ratio", 1.0))
        if abs(pacing - 1.0) > abs(worst_pacing - 1.0):
            worst_pacing = pacing
        if not min_pacing <= pacing <= max_pacing:
            issues.append(
                f"{name}: pacing ratio {pacing:.2f}x outside [{min_pacing}, {max_pacing}]"
            )
        motion = movie.get("motion", {})
        if motion.get("status") in {"frozen-port", "missing-motion", "excess-port-motion"}:
            msg = f"{name}: motion={motion['status']}"
            motion_issues.append(msg)
            issues.append(msg)

    audio = report.get("audio", {})
    if audio.get("status") in {
        "silent-mismatch", "diverged", "activity-diverged", "extra-port-audio", "original-silent"
    }:
        issues.append(f"audio: {audio['status']}")

    saves = report.get("saves", {})
    if saves.get("status") == "diverged":
        issues.append("saves: final save files diverged")

    return {
        "sync_error": sync_error,
        "issues": issues,
        "max_non_text_fraction": round(max_non_text, 4),
        "max_text_fraction": round(max_text, 4),
        "worst_pacing_ratio": round(worst_pacing, 4),
        "motion_issues": motion_issues,
    }


def classify_comparison(
    primary_report: dict,
    *,
    windows_report: dict | None = None,
    max_non_text_fraction: float = 0.005,
    max_dtw_cost: float = 45.0,
) -> dict:
    """Assign an actionable triage bucket to a comparison (with optional Windows escalation)."""
    primary = evaluate_report_issues(
        primary_report,
        max_non_text_fraction=max_non_text_fraction,
        max_dtw_cost=max_dtw_cost,
    )
    primary_native = bool(primary_report.get("native_windows_validated", False))

    if primary["sync_error"]:
        bucket = "sync-error"
    elif not primary["issues"]:
        bucket = "pass"
    elif primary_native:
        bucket = "confirmed-port-divergence"
    elif windows_report is not None:
        win = evaluate_report_issues(
            windows_report,
            max_non_text_fraction=max_non_text_fraction,
            max_dtw_cost=max_dtw_cost,
        )
        if win["sync_error"]:
            bucket = "sync-error"
        elif not win["issues"]:
            bucket = "wine-only"
        else:
            bucket = "confirmed-port-divergence"
        return {
            "bucket": bucket,
            "native_windows_validated": True,
            "primary": primary,
            "windows": win,
        }
    else:
        bucket = "unconfirmed-wine-divergence"

    return {
        "bucket": bucket,
        "native_windows_validated": primary_native,
        "primary": primary,
        "windows": None,
    }


def render_scorecard_html(scorecard: dict) -> str:
    """Render a self-contained HTML scorecard for local browser review."""
    esc = html.escape
    oracle_rows = []
    for item in scorecard.get("oracles", []):
        st = item.get("status", "unknown")
        cls = "ok" if st in {"exact-match", "format-only-diff", "port-ok"} else "bad"
        oracle_rows.append(
            f"<tr class='{cls}'><td>{esc(str(item.get('probe')))}</td>"
            f"<td>D{esc(str(item.get('director_version')))}</td>"
            f"<td>{esc(str(item.get('game')))}</td>"
            f"<td>{esc(str(item.get('backend')))}</td>"
            f"<td>{esc(st)}</td></tr>"
        )
    journey_rows = []
    for item in scorecard.get("journeys", []):
        bucket = item.get("triage", {}).get("bucket", item.get("status", "error"))
        cls = (
            "ok"
            if bucket in {"pass", "wine-only"}
            else ("warn" if bucket == "sync-error" else "bad")
        )
        primary = item.get("triage", {}).get("primary", {})
        issues = "; ".join(primary.get("issues", [])) or item.get("error", "")
        journey_rows.append(
            f"<tr class='{cls}'><td>{esc(str(item.get('game')))}</td>"
            f"<td>{esc(str(item.get('journey')))}</td>"
            f"<td>{esc(str(bucket))}</td>"
            f"<td>{primary.get('max_non_text_fraction', 0.0):.1%}</td>"
            f"<td>{primary.get('worst_pacing_ratio', 1.0):.2f}x</td>"
            f"<td>{esc(str(item.get('audio_status', 'unobserved')))}</td>"
            f"<td>{esc(issues)}</td></tr>"
        )
    summary = scorecard["summary"]
    oracle_hdr = (
        "<tr><th>Probe</th><th>Profile</th><th>Game</th>"
        "<th>Backend</th><th>Status</th></tr>"
    )
    journey_hdr = (
        "<tr><th>Game</th><th>Journey</th><th>Triage</th><th>Non-Text Diff</th>"
        "<th>Pacing</th><th>Audio</th><th>Details</th></tr>"
    )
    return f"""<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Director64 Reference Assessment Scorecard</title>
<style>
  body {{ font-family: system-ui, sans-serif; margin: 24px; color: #1b1f23; }}
  table {{ border-collapse: collapse; width: 100%; margin: 16px 0; font-size: 14px; }}
  th, td {{ border: 1px solid #d0d7de; padding: 6px 10px; text-align: left; }}
  th {{ background: #f6f8fa; }}
  tr.ok td {{ background: #ecfdf5; }}
  tr.warn td {{ background: #fffbeb; }}
  tr.bad td {{ background: #fef2f2; }}
  code {{ background: #f6f8fa; padding: 2px 4px; border-radius: 3px; }}
</style>
</head>
<body>
<h1>Director64 Reference Assessment Scorecard</h1>
<p>Generated: <code>{esc(scorecard.get("created_utc", ""))}</code> |
   Backend: <code>{esc(scorecard.get("backend", ""))}</code> |
   Oracles: <b>{summary["oracles_passed"]}/{summary["oracles_total"]}</b> |
   Journeys passing: <b>{summary["journeys_passed"]}/{summary["journeys_total"]}</b></p>
<h2>Lingo &amp; Engine Micro-Oracles</h2>
<table>
  <thead>{oracle_hdr}</thead>
  <tbody>{"".join(oracle_rows) or "<tr><td colspan='5'>No oracles executed</td></tr>"}</tbody>
</table>
<h2>Full-Game Journey Comparisons</h2>
<table>
  <thead>{journey_hdr}</thead>
  <tbody>{"".join(journey_rows) or "<tr><td colspan='7'>No journeys executed</td></tr>"}</tbody>
</table>
</body>
</html>
"""


def main(game: GameSpec | None, argv: list[str]) -> int:
    from .compare import run_one
    from .fuzz import ProbeFailure
    from .journeys import plans
    from .oracle import DEFAULT_ORACLES, evaluate_oracle
    from .windows_runner import vm_status

    parser = argparse.ArgumentParser(
        prog="director64 assess",
        description="Run cross-game reference oracles and journey comparisons with auto-triage.",
    )
    parser.add_argument("--backend", choices=("wine", "windows"), default="wine")
    parser.add_argument(
        "--escalate-windows",
        action="store_true",
        help="Re-run unconfirmed Wine divergences on the Lima Windows VM when running",
    )
    parser.add_argument("--skip-oracles", action="store_true")
    parser.add_argument("--skip-compare", action="store_true")
    parser.add_argument("--journey", help="Filter to a single journey name")
    parser.add_argument("--fps", type=float, default=5)
    parser.add_argument("--window", type=float, default=1.5)
    parser.add_argument("--tolerance", type=int, default=48)
    parser.add_argument("--persist", type=float, default=0.8)
    parser.add_argument("--start", type=float, default=0)
    parser.add_argument("--timeout", type=float, default=1800)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args(argv)

    root = repository()
    output_dir = (
        args.output
        or root / "build/validation/assessment" / datetime.now(UTC).strftime("%Y%m%dT%H%M%S")
    ).resolve()
    if not output_dir.is_relative_to(root / "build"):
        raise ValueError("assessment reports must stay under build/")
    output_dir.mkdir(parents=True, exist_ok=True)

    games = (
        [game]
        if game is not None
        else [GameSpec.load(p.parent.name) for p in sorted((root / "games").glob("*/game.toml"))]
    )
    slugs = {g.slug for g in games}

    oracle_results: list[dict] = []
    if not args.skip_oracles:
        for spec in DEFAULT_ORACLES:
            if spec.game not in slugs:
                continue
            oracle_results.append(
                evaluate_oracle(spec, backend=args.backend, use_cache=True, root=root)
            )

    journey_results: list[dict] = []
    windows_ready = vm_status().get("available", False) if args.escalate_windows else False
    options = {
        "fps": args.fps,
        "window": args.window,
        "tolerance": args.tolerance,
        "persist": args.persist,
        "start": args.start,
        "timeout": args.timeout,
        "align": "dtw",
    }
    if not args.skip_compare:
        for g in games:
            g.activate()
            try:
                game_plans = plans(g)
            except (OSError, ValueError) as error:
                journey_results.append({
                    "game": g.slug,
                    "journey": "*",
                    "status": "error",
                    "error": str(error),
                })
                continue
            for plan in game_plans:
                if args.journey and plan["name"] != args.journey:
                    continue
                run_dir = output_dir / "compare" / g.slug / plan["name"]
                try:
                    report = run_one(
                        g,
                        run_dir,
                        plan["name"],
                        None,
                        None,
                        options,
                        backend=args.backend,
                    )
                    win_report = None
                    initial = classify_comparison(report)
                    if (
                        initial["bucket"] == "unconfirmed-wine-divergence"
                        and args.escalate_windows
                        and windows_ready
                    ):
                        win_dir = output_dir / "compare-windows" / g.slug / plan["name"]
                        win_report = run_one(
                            g,
                            win_dir,
                            plan["name"],
                            None,
                            None,
                            options,
                            backend="windows",
                        )
                    triage = classify_comparison(report, windows_report=win_report)
                    journey_results.append({
                        "game": g.slug,
                        "journey": plan["name"],
                        "status": "compared",
                        "audio_status": report.get("audio", {}).get("status", "unobserved"),
                        "report": str(run_dir / "report.json"),
                        "triage": triage,
                    })
                except (OSError, ValueError, RuntimeError, subprocess.SubprocessError,
                        ProbeFailure) as error:
                    journey_results.append({
                        "game": g.slug,
                        "journey": plan["name"],
                        "status": "error",
                        "error": str(error),
                    })

    if not args.skip_compare and not journey_results:
        raise ValueError("no journeys selected for comparison")
    if not oracle_results and not journey_results:
        raise ValueError("no assessment evidence selected")
    oracles_passed = sum(
        1
        for r in oracle_results
        if r.get("status") in {"exact-match", "format-only-diff", "port-ok"}
    )
    journeys_passed = sum(
        1
        for r in journey_results
        if r.get("triage", {}).get("bucket") in {"pass", "wine-only"}
    )
    scorecard = {
        "schema_version": 1,
        "created_utc": datetime.now(UTC).isoformat(),
        "backend": args.backend,
        "escalate_windows": args.escalate_windows,
        "windows_vm_available": windows_ready,
        "summary": {
            "oracles_total": len(oracle_results),
            "oracles_passed": oracles_passed,
            "journeys_total": len(journey_results),
            "journeys_passed": journeys_passed,
        },
        "oracles": oracle_results,
        "journeys": journey_results,
    }
    (output_dir / "scorecard.json").write_text(
        json.dumps(scorecard, indent=2) + "\n", encoding="utf-8"
    )
    (output_dir / "index.html").write_text(render_scorecard_html(scorecard), encoding="utf-8")
    print(f"assessment scorecard: {output_dir / 'scorecard.json'}")
    print(f"assessment html:      {output_dir / 'index.html'}")
    failed = (oracles_passed < len(oracle_results)) or (journeys_passed < len(journey_results))
    return 1 if failed else 0
