"""Layer-3 automated original-projector (Windows / Wine) reference visual audit.

Sweeps all cached native Windows / Wine reference captures for a game (and can
optionally capture newly discovered rooms via the dedicated Windows VM or Wine),
runs DTW-aligned differential comparisons against the current port (`compare.py`),
ranks every movie by persistent non-text diff, transient burst diff, motion,
pacing, and audio/save parity, and emits both `ref-audit-report.json` and a
visual side-by-side HTML review gallery (`index.html`).
"""

from __future__ import annotations

import argparse
import html
import json
import shutil
import sys
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import UTC, datetime
from pathlib import Path

from ..project import GameSpec
from .compare import compare as compare_capture
from .compare import run_one as compare_run_one


def discover_reference_captures(
    ref_root: Path,
    *,
    include_boot: bool = False,
    only_ids: set[str] | None = None,
) -> list[dict]:
    """Select the latest valid capture directory for each unique replay ID."""
    if not ref_root.is_dir():
        return []
    by_id: dict[str, dict] = {}
    for entry in sorted(ref_root.iterdir()):
        if not entry.is_dir():
            continue
        rj = entry / "replay.json"
        mkv = entry / "original.mkv"
        if not (rj.is_file() and mkv.is_file()):
            continue
        try:
            replay = json.loads(rj.read_text(encoding="utf-8"))
        except OSError, ValueError:
            continue
        rid = str(replay.get("id") or entry.name)
        if not include_boot and rid.endswith("-boot"):
            continue
        if only_ids and rid not in only_ids and entry.name not in only_ids:
            continue
        by_id[rid] = {
            "id": rid,
            "capture_dir": entry,
            "duration_s": round(float(replay.get("duration_ms", 0)) / 1000.0, 1),
        }
    return sorted(by_id.values(), key=lambda x: x["id"])


def classify_movie_result(
    movie: dict,
    *,
    max_non_text: float = 0.005,
    max_burst: float = 0.02,
    max_dtw_cost: float = 45.0,
    min_pacing: float = 0.65,
    max_pacing: float = 1.50,
) -> dict:
    """Assign a severity verdict (`pass`, `warn`, `fail`, `sync-error`, `skip`) to one movie."""
    if movie.get("status") != "compared":
        return {
            "verdict": "skip",
            "reasons": [str(movie.get("status", "uncompared"))],
            "score": 0.0,
        }

    reasons: list[str] = []
    verdict = "pass"

    dtw_cost = float(movie.get("dtw_mean_cost", 0.0))
    non_text = float(movie.get("persistent_non_text_fraction", 0.0))
    burst = float(movie.get("burst_diff_fraction", 0.0))
    pacing = float(movie.get("pacing_ratio", 1.0))
    motion = movie.get("motion") or {}
    motion_status = str(motion.get("status", ""))

    if dtw_cost > max_dtw_cost:
        verdict = "sync-error"
        reasons.append(f"dtw_cost={dtw_cost:.1f}>{max_dtw_cost}")
    if non_text > max_non_text:
        if verdict != "sync-error":
            verdict = "fail"
        reasons.append(f"non_text={non_text:.1%}>{max_non_text:.1%}")
    area = movie.get("largest_non_text_region", 0)
    if area >= 256 and non_text <= max_non_text:
        if verdict == "pass":
            verdict = "warn"
        reasons.append(f"persistent non-text region={area} pixels")
    response = movie.get("input_response", {}).get("fraction", 0.0)
    if response >= max_burst and response > 0:
        if verdict == "pass":
            verdict = "warn"
        reasons.append(f"input response={response:.1%}>={max_burst:.1%}")
    if burst >= max_burst:
        if verdict == "pass":
            verdict = "warn"
        reasons.append(f"burst={burst:.1%}>={max_burst:.1%}")
    if motion_status in {"frozen-port", "missing-motion", "excess-port-motion"}:
        if verdict == "pass":
            verdict = "warn"
        reasons.append(f"motion={motion_status}")
    if not (min_pacing <= pacing <= max_pacing):
        if verdict == "pass":
            verdict = "warn"
        reasons.append(f"pacing={pacing:.2f}x")

    # Ranking score: persistent non-text diff weighted highest, then burst diff, then motion/pacing.
    score = non_text * 100.0 + max(burst, response) * 20.0
    if verdict == "sync-error":
        score += 5.0
    if motion_status in {"frozen-port", "missing-motion", "excess-port-motion"}:
        score += 2.0
    score += abs(pacing - 1.0)
    return {"verdict": verdict, "reasons": reasons, "score": round(score, 4)}


def summarize_by_movie(ranked_movies: list[dict]) -> list[dict]:
    """Select the worst representative comparison per movie.

    Prefers in-sync comparisons (`verdict != 'sync-error'`) whenever a movie has
    at least one valid alignment across captures, so one desynced capture cannot
    mask a room's actual visual comparison; falls back to `sync-error` only when
    every capture for that movie failed to align.
    """
    by_movie: dict[str, dict] = {}
    for item in ranked_movies:
        mv = item["movie"]
        cur = by_movie.get(mv)
        if cur is None:
            by_movie[mv] = item
            continue
        cur_sync = cur.get("verdict") == "sync-error"
        new_sync = item.get("verdict") == "sync-error"
        if (cur_sync and not new_sync) or (cur_sync == new_sync and item["score"] > cur["score"]):
            by_movie[mv] = item
    return sorted(
        by_movie.values(),
        key=lambda x: (x.get("verdict") == "sync-error", -x["score"], x["movie"]),
    )


def _top_sprite_label(region: dict) -> str:
    sprites = region.get("sprites") or []
    if not sprites:
        return "no sprite"
    top = sprites[0]
    name = top.get("name") or top.get("member")
    return f"ch{top.get('channel')}:{name} (ink {top.get('ink')})"


def _format_audio_details(audio: dict) -> str:
    status = str(audio.get("status", "unobserved"))
    source = audio.get("source")
    if source == "probe-channel-activity":
        parts = []
        if "original_audible_s" in audio and "port_audible_s" in audio:
            parts.append(
                f"orig {audio['original_audible_s']:.1f}s / port {audio['port_audible_s']:.1f}s"
            )
        if "activity_iou" in audio:
            parts.append(f"IoU {audio['activity_iou']:.2f}")
        if "best_lag_s" in audio and audio["best_lag_s"]:
            parts.append(f"lag {audio['best_lag_s']:+.1f}s")
        if "sounds_started" in audio:
            parts.append(f"{audio['sounds_started']} starts")
        return ", ".join(parts) or status
    if source == "pcm-wav":
        return (
            f"IoU {audio.get('activity_iou', 0.0):.2f}, "
            f"spec {audio.get('spectral_cosine', 0.0):.2f}, "
            f"rms {audio.get('port_rms', 0.0):.4f}/{audio.get('original_rms', 0.0):.4f}"
        )
    if "original_rms" in audio:
        return f"orig rms {audio['original_rms']:.4f}"
    return str(audio.get("note") or status)


def _format_save_details(saves: dict) -> str:
    parts = []
    if saves.get("matched"):
        parts.append(f"matched: {', '.join(saves['matched'])}")
    if saves.get("differs"):
        parts.append(f"differs: {', '.join(d['file'] for d in saves['differs'])}")
    if saves.get("missing_in_port"):
        parts.append(f"missing: {', '.join(saves['missing_in_port'])}")
    if saves.get("extra_in_port"):
        parts.append(f"extra: {', '.join(saves['extra_in_port'])}")
    if saves.get("unchanged_reference"):
        parts.append(f"untouched: {', '.join(saves['unchanged_reference'])}")
    if parts:
        return "; ".join(parts)
    if saves.get("reference_files"):
        return f"ref: {', '.join(saves['reference_files'])}"
    if saves.get("note"):
        return str(saves["note"])
    return "—"


def render_audit_html(report: dict, out_dir: Path) -> Path:
    """Write a self-contained HTML visual review gallery next to ref-audit-report.json."""
    verdict_colors = {
        "fail": "#c62828",
        "sync-error": "#ad1457",
        "warn": "#ef6c00",
        "pass": "#2e7d32",
    }
    parity_colors = {
        "matched": "#2e7d32",
        "activity-matched": "#2e7d32",
        "both-silent": "#2e7d32",
        "no-saves": "#2e7d32",
        "original-silent": "#ef6c00",
        "extra-port-audio": "#ef6c00",
        "activity-diverged": "#c62828",
        "silent-mismatch": "#c62828",
        "diverged": "#c62828",
    }

    def _row_html(item: dict) -> str:
        verdict = item["verdict"]
        color = verdict_colors.get(verdict, "#555")
        imgs: list[str] = []
        for key, label in (("overview_image", "Overview"), ("burst_image", "Worst Burst"),
                           ("response_image", "Input response")):
            rel = item.get(key)
            if rel:
                imgs.append(
                    f'<div><div style="font-size:12px;color:#666">{label}</div>'
                    f'<a href="{html.escape(rel)}"><img src="{html.escape(rel)}" '
                    f'style="max-width:540px;border:1px solid #ccc"></a></div>'
                )
        top_regs = "<br>".join(
            html.escape(
                f"{r['rect']} ({r['pixels']}px{' [text]' if r.get('is_text') else ''}) — "
                f"{_top_sprite_label(r)}"
            )
            for r in (item.get("regions") or [])[:4]
        )
        burst_regs = "<br>".join(
            html.escape(
                f"{r['rect']} ({r['pixels']}px{' [text]' if r.get('is_text') else ''}) — "
                f"{_top_sprite_label(r)}"
            )
            for r in (item.get("burst_regions") or [])[:3]
        )
        return (
            f"<tr>"
            f"<td><strong style='color:{color}'>{html.escape(verdict.upper())}</strong></td>"
            f"<td><code>{html.escape(item['movie'])}</code><br>"
            f"<small>{html.escape(item['capture_id'])}</small></td>"
            f"<td>{item['persistent_non_text_fraction']:.2%}</td>"
            f"<td>{item['burst_diff_fraction']:.2%}</td>"
            f"<td>{item['pacing_ratio']:.2f}x / {html.escape(item['motion_status'])}</td>"
            f"<td>{html.escape('; '.join(item['reasons']) or 'clean')}</td>"
            f"<td><small>{top_regs or burst_regs or '—'}</small></td>"
            f"<td style='display:flex;gap:8px;flex-wrap:wrap'>{''.join(imgs)}</td>"
            f"</tr>"
        )

    captures_section = ""
    captures = report.get("captures") or []
    if captures:
        cap_rows = []
        for cap in captures:
            audio = cap.get("audio") or {}
            saves = cap.get("saves") or {}
            a_status = str(audio.get("status", "unobserved"))
            s_status = str(saves.get("status", "unobserved"))
            a_color = parity_colors.get(a_status, "#555")
            s_color = parity_colors.get(s_status, "#555")
            cap_rows.append(
                "<tr>"
                f"<td><code>{html.escape(str(cap.get('capture_id', '')))}</code></td>"
                f"<td>{html.escape(str(cap.get('environment') or 'unknown'))}</td>"
                f"<td><strong style='color:{a_color}'>{html.escape(a_status)}</strong></td>"
                f"<td><small>{html.escape(_format_audio_details(audio))}</small></td>"
                f"<td><strong style='color:{s_color}'>{html.escape(s_status)}</strong></td>"
                f"<td><small>{html.escape(_format_save_details(saves))}</small></td>"
                "</tr>"
            )
        captures_section = (
            "<h2>Capture Audio &amp; Save Parity</h2>"
            "<table><thead><tr><th>Capture</th><th>Environment</th><th>Audio</th>"
            "<th>Audio Details</th><th>Saves</th><th>Save Details</th></tr></thead>"
            "<tbody>" + "\n".join(cap_rows) + "</tbody></table>"
        )

    summary_rows = [_row_html(item) for item in report.get("worst_by_movie", [])]
    detail_rows = [_row_html(item) for item in report["ranked_movies"]]
    thead = (
        "<thead><tr><th>Verdict</th><th>Movie / Capture</th><th>Non-Text Diff</th>"
        "<th>Burst Diff</th><th>Pacing / Motion</th><th>Reasons</th><th>Top Attributed Sprites</th>"
        "<th>Visual Diffs (Port | Original | Mask)</th></tr></thead>"
    )
    audio_counts = report.get("audio_counts") or {}
    save_counts = report.get("save_counts") or {}
    parity_summary = ""
    if audio_counts or save_counts:
        a_str = ", ".join(f"{k}: {v}" for k, v in sorted(audio_counts.items())) or "none"
        s_str = ", ".join(f"{k}: {v}" for k, v in sorted(save_counts.items())) or "none"
        parity_summary = (
            f"<p>Audio parity — {html.escape(a_str)} | Save parity — {html.escape(s_str)}</p>"
        )
    body = (
        "<!doctype html><html><head><meta charset='utf-8'>"
        f"<title>Ref Audit: {html.escape(report['game'])}</title>"
        "<style>body{font-family:system-ui,sans-serif;margin:20px;background:#fafafa;color:#222}"
        "table{border-collapse:collapse;width:100%;background:#fff;margin-bottom:28px}"
        "th,td{border:1px solid #ddd;padding:8px;vertical-align:top;text-align:left}"
        "th{background:#f0f0f0;position:sticky;top:0}</style></head><body>"
        f"<h1>Layer-3 Reference Audit: {html.escape(report['game'])}</h1>"
        f"<p>Generated {html.escape(report['generated_at'])} — "
        f"captures: {report['captures_compared']}, "
        f"unique movies: {len(report.get('unique_movies', []))}, "
        f"movie segments: {len(report['ranked_movies'])}, "
        f"fail: {report['counts'].get('fail', 0)}, "
        f"sync-error: {report['counts'].get('sync-error', 0)}, "
        f"warn: {report['counts'].get('warn', 0)}, pass: {report['counts'].get('pass', 0)}</p>"
        f"{parity_summary}"
        f"{captures_section}"
        "<h2>Per-Movie Summary (Worst In-Sync Capture Per Movie)</h2>"
        f"<table>{thead}<tbody>" + "\n".join(summary_rows) + "</tbody></table>"
        "<h2>All Capture Segments (Ranked Worst-First)</h2>"
        f"<table>{thead}<tbody>" + "\n".join(detail_rows) + "</tbody></table></body></html>\n"
    )
    index = out_dir / "index.html"
    index.write_text(body, encoding="utf-8")
    return index


def run_ref_audit(
    game: GameSpec,
    *,
    output_dir: Path | None = None,
    fps: float = 2.0,
    window: float = 1.5,
    tolerance: int = 48,
    persist: float = 0.8,
    start: float = 0.0,
    align: str = "dtw",
    jobs: int = 2,
    include_boot: bool = False,
    only_ids: set[str] | None = None,
    capture_journeys: bool = False,
    backend: str = "windows",
    max_non_text: float = 0.005,
    max_burst: float = 0.02,
    browser: bool = False,
    browser_audio: bool = False,
    dense: bool = False,
) -> dict:
    """Compare all cached (and optionally newly captured) original recordings against the port."""
    out_dir = (output_dir or (game.work / "ref-audit" / "latest")).resolve()
    if not out_dir.is_relative_to(game.root / "build"):
        raise ValueError("reference audit output contains game imagery; keep it under build/")
    out_dir.mkdir(parents=True, exist_ok=True)

    from .routes import verified_build

    verified_build(game)
    ref_root = game.work / "reference"
    captures = discover_reference_captures(ref_root, include_boot=include_boot, only_ids=only_ids)

    if capture_journeys and not captures:
        from .journeys import plans

        for plan in plans(game):
            plan_out = out_dir / f"captured-{plan['name']}"
            compare_run_one(
                game,
                plan_out,
                plan["name"],
                None,
                None,
                {
                    "fps": fps,
                    "window": window,
                    "tolerance": tolerance,
                    "persist": persist,
                    "start": 0,
                    "timeout": 1800,
                    "align": align,
                    "port_audio": None,
                    "browser_capture": None,
                    "browser": browser,
                    "browser_audio": browser_audio,
                },
                backend=backend,
            )
        captures = discover_reference_captures(
            ref_root, include_boot=include_boot, only_ids=only_ids
        )

    if not captures:
        raise ValueError(
            f"no reference captures found under {ref_root}; "
            f"run `director64 compare --game {game.slug} --journey all --backend {backend}` "
            f"or pass --capture-journeys"
        )

    def _run_one_capture(cap: dict) -> tuple[dict, dict | None, str | None]:
        cap_id = cap["id"]
        safe = "".join(c if c.isalnum() or c in "-_" else "_" for c in cap_id)
        sub_out = out_dir / safe
        if sub_out.exists():
            shutil.rmtree(sub_out)
        sub_out.mkdir(parents=True, exist_ok=True)
        try:
            rep = compare_capture(
                game,
                cap["capture_dir"],
                sub_out,
                fps=fps,
                window=window,
                tolerance=tolerance,
                persist=persist,
                start=start,
                align=align,
                timeout=1800,
                browser=browser,
                browser_audio=browser_audio,
                dense=dense,
            )
            return cap, rep, None
        except Exception as exc:
            return cap, None, str(exc)

    per_capture: list[dict] = []
    ranked_movies: list[dict] = []
    errors: list[dict] = []
    uncovered = []

    with ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        futs = [pool.submit(_run_one_capture, cap) for cap in captures]
        for fut in as_completed(futs):
            cap, rep, err = fut.result()
            if err or rep is None:
                errors.append({"capture_id": cap["id"], "error": err or "unknown error"})
                continue
            safe = "".join(c if c.isalnum() or c in "-_" else "_" for c in cap["id"])
            per_capture.append(
                {
                    "capture_id": cap["id"],
                    "capture_dir": str(cap["capture_dir"]),
                    "environment": rep.get("environment"),
                    "native_windows_validated": rep.get("native_windows_validated", False),
                    "offset_s": rep.get("offset_s"),
                    "event_peak": max(
                        (row["fraction"] for row in rep.get("event_samples", [])), default=0
                    ),
                    "dense": rep.get("dense", False),
                    "audio": rep.get("audio"),
                    "saves": rep.get("saves"),
                    "report": str(out_dir / safe / "report.json"),
                }
            )
            if not rep.get("movies") or rep.get("unmatched_samples"):
                uncovered.append(
                    {
                        "capture": cap["id"],
                        "reason": "missing comparisons",
                        "samples": rep.get("unmatched_samples", []),
                    }
                )
            for m in rep.get("movies", []):
                if m.get("status") != "compared":
                    uncovered.append(
                        {
                            "capture": cap["id"],
                            "movie": m["movie"],
                            "visit": m.get("visit"),
                            "reason": m.get("status"),
                        }
                    )
                    continue
                cls = classify_movie_result(m, max_non_text=max_non_text, max_burst=max_burst)
                overview_rel = f"{safe}/{m['image']}" if m.get("image") else None
                burst_rel = f"{safe}/{m['burst_image']}" if m.get("burst_image") else None
                response_image = m.get("input_response", {}).get("image")
                ranked_movies.append(
                    {
                        "capture_id": cap["id"],
                        "movie": m["movie"],
                        "visit": m.get("visit", 1),
                        "frames": m["frames"],
                        "verdict": cls["verdict"],
                        "reasons": cls["reasons"],
                        "score": cls["score"],
                        "persistent_fraction": m.get("persistent_fraction", 0.0),
                        "persistent_non_text_fraction": m.get("persistent_non_text_fraction", 0.0),
                        "persistent_text_fraction": m.get("persistent_text_fraction", 0.0),
                        "input_response": m.get("input_response"),
                        "burst_diff_fraction": m.get("burst_diff_fraction", 0.0),
                        "pacing_ratio": m.get("pacing_ratio", 1.0),
                        "dtw_mean_cost": m.get("dtw_mean_cost", 0.0),
                        "motion_status": (m.get("motion") or {}).get("status", "unknown"),
                        "overview_image": overview_rel,
                        "burst_image": burst_rel,
                        "response_image": f"{safe}/{response_image}" if response_image else None,
                        "regions": m.get("regions", [])[:6],
                        "burst_regions": m.get("burst_regions", [])[:6],
                    }
                )

    # Deduplicate by (capture_id, movie) and sort worst-first.
    ranked_movies.sort(key=lambda x: (-x["score"], x["movie"], x["capture_id"]))
    counts: dict[str, int] = {}
    for item in ranked_movies:
        counts[item["verdict"]] = counts.get(item["verdict"], 0) + 1
    audio_counts: dict[str, int] = {}
    save_counts: dict[str, int] = {}
    for cap in per_capture:
        a_st = str((cap.get("audio") or {}).get("status", "unobserved"))
        s_st = str((cap.get("saves") or {}).get("status", "unobserved"))
        audio_counts[a_st] = audio_counts.get(a_st, 0) + 1
        save_counts[s_st] = save_counts.get(s_st, 0) + 1

    # Build per-movie summary preferring valid in-sync comparisons over sync-errors.
    worst_by_movie = summarize_by_movie(ranked_movies)
    unique_movies = sorted({item["movie"] for item in ranked_movies})

    report = {
        "schema_version": 2,
        "game": game.slug,
        "source": game.source["id"],
        "generated_at": datetime.now(UTC).isoformat(),
        "captures_compared": len(per_capture),
        "capture_errors": errors,
        "uncovered": uncovered,
        "counts": counts,
        "audio_counts": audio_counts,
        "save_counts": save_counts,
        "unique_movies": unique_movies,
        "worst_by_movie": worst_by_movie,
        "ranked_movies": ranked_movies,
        "captures": sorted(per_capture, key=lambda x: x["capture_id"]),
    }
    report_path = out_dir / "ref-audit-report.json"
    report_path.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    index_path = render_audit_html(report, out_dir)
    report["report_path"] = str(report_path)
    report["html_path"] = str(index_path)
    return report


def strict_failures(report, require_audio=False, require_saves=False):
    issues = []
    if not report["ranked_movies"] or report["capture_errors"] or report.get("uncovered"):
        issues.append("incomplete comparison")
    for item in report["ranked_movies"]:
        if item["verdict"] != "pass":
            issues.append(f"{item['capture_id']} {item['movie']} {item['verdict']}")
    for cap in report["captures"]:
        if cap.get("dense") and cap.get("event_peak", 0) > 0.02:
            issues.append(f"{cap['capture_id']} transient difference at an event")
        for key, require, good in (
            ("audio", require_audio, {"matched", "activity-matched", "both-silent"}),
            ("saves", require_saves, {"matched", "no-saves"}),
        ):
            status = (cap.get(key) or {}).get("status", "unobserved")
            if status not in good and (
                require or status not in {"unobserved", "missing-original-audio", "too-short"}
            ):
                issues.append(f"{cap['capture_id']} {key} {status}")
    return issues


def main(game: GameSpec, argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="director64 ref-audit")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--fps", type=float, default=2.0)
    parser.add_argument("--window", type=float, default=1.5)
    parser.add_argument("--tolerance", type=int, default=48)
    parser.add_argument("--persist", type=float, default=0.8)
    parser.add_argument("--start", type=float, default=0.0)
    parser.add_argument("--align", choices=("offset", "dtw"), default="dtw")
    parser.add_argument("--jobs", type=int, default=3)
    parser.add_argument("--include-boot", action="store_true")
    parser.add_argument("--only", action="append", help="filter to specific capture ID(s)")
    parser.add_argument("--capture-journeys", action="store_true")
    parser.add_argument("--backend", choices=("wine", "windows"), default="windows")
    parser.add_argument("--max-non-text", type=float, default=0.005)
    parser.add_argument("--max-burst", type=float, default=0.02)
    parser.add_argument(
        "--browser",
        action="store_true",
        help="replay port in real headless Chromium (actual browser fonts)",
    )
    parser.add_argument(
        "--browser-audio",
        action="store_true",
        help="replay port in real headless Chromium at 1x realtime with WebAudio PCM capture",
    )
    parser.add_argument("--dense", action="store_true")
    parser.add_argument("--strict", action="store_true")
    parser.add_argument("--require-audio", action="store_true")
    parser.add_argument("--require-saves", action="store_true")
    args = parser.parse_args(argv)

    report = run_ref_audit(
        game,
        output_dir=args.output,
        fps=args.fps,
        window=args.window,
        tolerance=args.tolerance,
        persist=args.persist,
        start=args.start,
        align=args.align,
        jobs=args.jobs,
        include_boot=args.include_boot,
        only_ids=set(args.only) if args.only else None,
        capture_journeys=args.capture_journeys,
        backend=args.backend,
        max_non_text=args.max_non_text,
        max_burst=args.max_burst,
        browser=args.browser,
        browser_audio=args.browser_audio,
        dense=args.dense,
    )
    c = report["counts"]
    print(
        f"{game.slug}: audited {report['captures_compared']} original capture(s) covering "
        f"{len(report['unique_movies'])} unique movie(s) — "
        f"fail={c.get('fail', 0)}, sync-error={c.get('sync-error', 0)}, "
        f"warn={c.get('warn', 0)}, pass={c.get('pass', 0)}"
    )
    a_counts = report.get("audio_counts") or {}
    s_counts = report.get("save_counts") or {}
    if a_counts or s_counts:
        a_str = ", ".join(f"{k}={v}" for k, v in sorted(a_counts.items())) or "none"
        s_str = ", ".join(f"{k}={v}" for k, v in sorted(s_counts.items())) or "none"
        print(f"  parity: audio[{a_str}] saves[{s_str}]")
    for item in report["worst_by_movie"]:
        top_r = (item.get("regions") or item.get("burst_regions") or [None])[0]
        who = f" top={_top_sprite_label(top_r)}" if top_r else ""
        reasons = f" [{', '.join(item['reasons'])}]" if item["reasons"] else ""
        text_str = (
            f" text={item['persistent_text_fraction']:.2%}"
            if (args.browser or args.browser_audio or item.get("persistent_text_fraction", 0.0) > 0)
            else ""
        )
        print(
            f"  [{item['verdict'].upper():10}] {item['movie']:14} ({item['capture_id']}): "
            f"non_text={item['persistent_non_text_fraction']:.2%}{text_str} "
            f"burst={item['burst_diff_fraction']:.2%} "
            f"pacing={item['pacing_ratio']:.2f}x motion={item['motion_status']}{reasons}{who}"
        )
    for cap in report.get("captures") or []:
        audio = cap.get("audio") or {}
        saves = cap.get("saves") or {}
        if audio.get("status") in {"silent-mismatch", "activity-diverged", "diverged"}:
            print(
                f"  [AUDIO     ] {cap['capture_id']}: {audio['status']} "
                f"({_format_audio_details(audio)})"
            )
        if saves.get("status") == "diverged":
            print(
                f"  [SAVES     ] {cap['capture_id']}: {saves['status']} "
                f"({_format_save_details(saves)})"
            )
    for err in report["capture_errors"]:
        print(f"  [ERROR     ] {err['capture_id']}: {err['error']}")
    print(f"report: {report['report_path']}")
    print(f"gallery: {report['html_path']}")
    if args.strict or args.require_audio or args.require_saves:
        failures = strict_failures(report, args.require_audio, args.require_saves)
        for failure in failures:
            print(f"  [STRICT] {failure}")
        return int(bool(failures))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(GameSpec.load(sys.argv[1]), sys.argv[2:]))
