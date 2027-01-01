"""Unit tests for the Layer-3 reference audit (ref_audit.py) and compare.py helpers."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

from director64.validate import compare, ref_audit


def _write_capture(root: Path, dirname: str, replay_id: str, duration_ms: int = 5000) -> Path:
    d = root / dirname
    d.mkdir(parents=True)
    (d / "replay.json").write_text(
        json.dumps({"id": replay_id, "duration_ms": duration_ms, "actions": []}),
        encoding="utf-8",
    )
    (d / "original.mkv").write_bytes(b"fake-mkv")
    return d


def test_discover_reference_captures_latest_boot_and_filter(tmp_path: Path):
    _write_capture(tmp_path, "20260101T000000Z-demo-boot", "demo-boot", 2000)
    _write_capture(tmp_path, "20260101T000001Z-demo-hof", "demo-hof", 4000)
    latest_hof = _write_capture(tmp_path, "20260102T000001Z-demo-hof", "demo-hof", 8000)
    _write_capture(tmp_path, "20260102T000002Z-demo-attic", "demo-attic", 6000)
    # Incomplete and malformed directories are ignored.
    (tmp_path / "20260103T000000Z-incomplete").mkdir()
    (tmp_path / "20260103T000000Z-incomplete" / "replay.json").write_text("{}", encoding="utf-8")
    bad = tmp_path / "20260103T000001Z-badjson"
    bad.mkdir()
    (bad / "replay.json").write_text("{not-json", encoding="utf-8")
    (bad / "original.mkv").write_bytes(b"x")

    found = ref_audit.discover_reference_captures(tmp_path)
    assert [c["id"] for c in found] == ["demo-attic", "demo-hof"]
    hof = next(c for c in found if c["id"] == "demo-hof")
    assert hof["capture_dir"] == latest_hof
    assert hof["duration_s"] == 8.0

    with_boot = ref_audit.discover_reference_captures(tmp_path, include_boot=True)
    assert [c["id"] for c in with_boot] == ["demo-attic", "demo-boot", "demo-hof"]

    filtered = ref_audit.discover_reference_captures(tmp_path, only_ids={"demo-attic"})
    assert [c["id"] for c in filtered] == ["demo-attic"]


def test_classify_movie_result_verdicts_and_scoring():
    skipped = ref_audit.classify_movie_result({"status": "too-few-frames"})
    assert skipped["verdict"] == "skip"
    assert skipped["score"] == 0.0

    clean = ref_audit.classify_movie_result(
        {
            "status": "compared",
            "dtw_mean_cost": 4.2,
            "persistent_non_text_fraction": 0.0,
            "burst_diff_fraction": 0.005,
            "pacing_ratio": 1.0,
            "motion": {"status": "ok"},
        }
    )
    assert clean["verdict"] == "pass"
    assert clean["reasons"] == []

    warn_burst = ref_audit.classify_movie_result(
        {
            "status": "compared",
            "dtw_mean_cost": 8.0,
            "persistent_non_text_fraction": 0.0,
            "burst_diff_fraction": 0.05,
            "pacing_ratio": 1.0,
            "motion": {"status": "ok"},
        }
    )
    assert warn_burst["verdict"] == "warn"
    assert any("burst=" in r for r in warn_burst["reasons"])

    warn_motion = ref_audit.classify_movie_result(
        {
            "status": "compared",
            "dtw_mean_cost": 8.0,
            "persistent_non_text_fraction": 0.0,
            "burst_diff_fraction": 0.0,
            "pacing_ratio": 0.5,
            "motion": {"status": "frozen-port"},
        }
    )
    assert warn_motion["verdict"] == "warn"
    assert "motion=frozen-port" in warn_motion["reasons"]
    assert "pacing=0.50x" in warn_motion["reasons"]

    fail = ref_audit.classify_movie_result(
        {
            "status": "compared",
            "dtw_mean_cost": 12.0,
            "persistent_non_text_fraction": 0.03,
            "burst_diff_fraction": 0.04,
            "pacing_ratio": 1.0,
            "motion": {"status": "ok"},
        }
    )
    assert fail["verdict"] == "fail"
    assert fail["score"] > warn_burst["score"] > clean["score"]

    sync_err = ref_audit.classify_movie_result(
        {
            "status": "compared",
            "dtw_mean_cost": 60.0,
            "persistent_non_text_fraction": 0.5,
            "burst_diff_fraction": 0.6,
            "pacing_ratio": 0.2,
            "motion": {"status": "ok"},
        }
    )
    assert sync_err["verdict"] == "sync-error"
    assert any("dtw_cost=" in r for r in sync_err["reasons"])


def test_summarize_by_movie_prefers_in_sync_captures():
    items = [
        {"movie": "HOF.DXR", "capture_id": "bad-sync", "verdict": "sync-error", "score": 110.0},
        {"movie": "HOF.DXR", "capture_id": "clean-a", "verdict": "pass", "score": 0.1},
        {"movie": "HOF.DXR", "capture_id": "warn-b", "verdict": "warn", "score": 2.4},
        {"movie": "ONLYSYNC.DXR", "capture_id": "bad-only", "verdict": "sync-error", "score": 90.0},
        {"movie": "SCHATTEN.DXR", "capture_id": "play", "verdict": "fail", "score": 7.5},
    ]
    summary = ref_audit.summarize_by_movie(items)
    assert [m["movie"] for m in summary] == ["SCHATTEN.DXR", "HOF.DXR", "ONLYSYNC.DXR"]
    hof = next(m for m in summary if m["movie"] == "HOF.DXR")
    assert hof["capture_id"] == "warn-b"
    assert hof["verdict"] == "warn"
    only_sync = next(m for m in summary if m["movie"] == "ONLYSYNC.DXR")
    assert only_sync["verdict"] == "sync-error"


def test_render_audit_html_writes_summary_and_details(tmp_path: Path):
    entry = {
        "capture_id": "cap-1",
        "movie": "HOF.DXR",
        "verdict": "warn",
        "reasons": ["burst=5.0%>=2.0%"],
        "score": 1.0,
        "persistent_non_text_fraction": 0.0,
        "burst_diff_fraction": 0.05,
        "pacing_ratio": 1.01,
        "motion_status": "ok",
        "overview_image": "cap-1/HOF.DXR.png",
        "burst_image": "cap-1/HOF.DXR-burst.png",
        "regions": [],
        "burst_regions": [
            {
                "rect": [10, 20, 100, 120],
                "pixels": 900,
                "is_text": False,
                "sprites": [{"channel": 12, "name": "hen<1>", "ink": 36}],
            }
        ],
    }
    report = {
        "game": "findus-ghosts",
        "generated_at": "2026-12-13T00:00:00+00:00",
        "captures_compared": 1,
        "unique_movies": ["HOF.DXR"],
        "counts": {"warn": 1},
        "audio_counts": {"activity-matched": 1},
        "save_counts": {"matched": 1},
        "captures": [
            {
                "capture_id": "cap-1",
                "environment": "wine",
                "audio": {
                    "status": "activity-matched",
                    "source": "probe-channel-activity",
                    "original_audible_s": 12.0,
                    "port_audible_s": 11.5,
                    "activity_iou": 0.91,
                    "sounds_started": 5,
                },
                "saves": {"status": "matched", "matched": ["SCORE/pfScore.dat"]},
            }
        ],
        "worst_by_movie": [entry],
        "ranked_movies": [entry],
    }
    out = ref_audit.render_audit_html(report, tmp_path)
    text = out.read_text(encoding="utf-8")
    assert "Capture Audio &amp; Save Parity" in text
    assert "activity-matched" in text
    assert "SCORE/pfScore.dat" in text
    assert "Per-Movie Summary" in text
    assert "All Capture Segments" in text
    assert "cap-1/HOF.DXR-burst.png" in text
    assert "ch12:hen&lt;1&gt; (ink 36)" in text


def test_port_frames_forwards_printable_keys_to_editable_sprite(monkeypatch, tmp_path: Path):
    sent: list[str] = []
    field_text = [""]

    class FakeProbe:
        def __init__(self, _exe, _movie, _stderr, env, **_kwargs):
            self.frames_dir = Path(env["DIRECTOR64_PROBE_CAPTURE"])

        def _state(self) -> dict:
            return {
                "movie": "LOGIN.DXR",
                "frame": 1,
                "tick": 0,
                "stage": [4, 4],
                "sounds": 2,
                "channel_busy": [True, False],
                "channel_volumes": [255, 255],
                "saves": {"pfscore.dat": "ANNA\r\n"},
                "sprites": [
                    {
                        "id": 7,
                        "channel": 7,
                        "editable": True,
                        "visible": True,
                        "text": field_text[0],
                        "rect": [0, 0, 4, 4],
                    }
                ],
            }

        def receive(self, **_kwargs) -> dict:
            return self._state()

        def send(self, command: str, _ticks: int = 0) -> dict:
            sent.append(command)
            if command.startswith("text 7 "):
                field_text[0] = command[len("text 7 ") :]
            elif command.startswith("capture "):
                (self.frames_dir / command.split(" ", 1)[1]).write_bytes(bytes(4 * 4 * 4))
            return self._state()

        def close(self) -> None:
            pass

    monkeypatch.setattr(compare, "Probe", FakeProbe)
    monkeypatch.setattr(compare, "probe_path", lambda _g: tmp_path / "probe")
    game = type("Game", (), {"data": {"port": {"entry_movie": "LOGIN.DXR"}}})()
    commands = [
        "key 0 65 1",
        "key 0 65 0",
        "key 45 78 1",
        "key 45 78 0",
        "key 51 8 1",
        "key 51 8 0",
        "step 30 0 0 0",
    ]
    frames, samples = compare.port_frames(
        game, commands, duration_ms=500, fps=2.0, scratch=tmp_path, timeout=30.0
    )
    assert frames.shape == (1, 4, 4, 3)
    assert samples[0]["audio_active"] is True
    assert samples[0]["sounds_started"] == 2
    assert "pfscore.dat" in samples[-1]["save_hashes"]
    assert sent[sent.index("key 0 65 1") + 1] == "text 7 A"
    assert sent[sent.index("key 45 78 1") + 1] == "text 7 AN"
    assert sent[sent.index("key 51 8 1") + 1] == "text 7 A"
    assert sent[-1] == "step 30 0 0 0"  # Final saves include the unsampled tail.
    # Key-up events must not emit redundant text commands.
    assert not sent[sent.index("key 0 65 0") + 1].startswith("text ")
    sent.clear()
    (tmp_path / "authored").mkdir()
    compare.port_frames(game, commands, duration_ms=500, fps=2.0, scratch=tmp_path / "authored",
                        timeout=30.0, translate_keys=False)
    assert not any(command.startswith("text ") for command in sent)


def test_cli_ref_audit_help():
    res = subprocess.run(
        [sys.executable, "-m", "director64", "ref-audit", "--help"],
        capture_output=True,
        text=True,
    )
    assert res.returncode == 0
    assert "ref-audit" in res.stdout
    assert "--align" in res.stdout
    assert "--capture-journeys" in res.stdout


def test_strict_audit_requires_real_coverage_and_no_media_drift():
    small = ref_audit.classify_movie_result(
        {"status": "compared", "largest_non_text_region": 16 * 16,
         "persistent_non_text_fraction": 256 / (800 * 600)})
    assert small["verdict"] != "pass"
    clean = {"ranked_movies": [{"verdict": "pass"}], "capture_errors": [],
             "captures": [{"capture_id": "a", "saves": {"status": "matched"}}]}
    assert not ref_audit.strict_failures(clean)
    assert ref_audit.strict_failures(clean, require_audio=True)
    for partial in ({"uncovered": ["intro"]}, {"ranked_movies": []},
                    {"captures": [{"capture_id": "a", "saves": {"status": "diverged"}}]},
                    {"captures": [{"capture_id": "a", "audio": {"status": "silent-mismatch"}}]}):
        assert ref_audit.strict_failures(clean | partial)
