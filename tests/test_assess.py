"""Source-free tests for cross-game assessment triage and HTML scorecard generation."""

from director64.validate.assess import (
    classify_comparison,
    evaluate_report_issues,
    render_scorecard_html,
)


def _sample_report(
    *,
    native: bool = False,
    non_text: float = 0.0,
    text: float = 0.0,
    dtw_cost: float = 4.0,
    pacing: float = 1.0,
    motion_status: str = "ok",
    audio_status: str = "matched",
    save_status: str = "matched",
) -> dict:
    return {
        "schema_version": 2,
        "game": "findus-birthday",
        "native_windows_validated": native,
        "audio": {"status": audio_status},
        "saves": {"status": save_status},
        "movies": [
            {
                "movie": "R0021.DXR",
                "frames": 50,
                "status": "compared",
                "dtw_mean_cost": dtw_cost,
                "pacing_ratio": pacing,
                "persistent_fraction": non_text + text,
                "persistent_non_text_fraction": non_text,
                "persistent_text_fraction": text,
                "motion": {"status": motion_status},
            }
        ],
    }


def test_triage_distinguishes_pass_sync_wine_only_and_confirmed_port_bugs():
    # Clean Wine pass (text-only diff under node probe does not fail non-text gate).
    assert classify_comparison(_sample_report(text=0.02))["bucket"] == "pass"

    # High DTW descriptor cost classifies as sync-error rather than an engine bug.
    assert (
        classify_comparison(_sample_report(dtw_cost=60.0, non_text=0.3))["bucket"] == "sync-error"
    )

    # Wine failure without Windows run -> unconfirmed-wine-divergence.
    wine_bad = _sample_report(native=False, non_text=0.05)
    assert classify_comparison(wine_bad)["bucket"] == "unconfirmed-wine-divergence"

    # Escalating to native Windows that passes -> wine-only!
    win_ok = _sample_report(native=True, non_text=0.0)
    triage = classify_comparison(wine_bad, windows_report=win_ok)
    assert triage["bucket"] == "wine-only"
    assert triage["native_windows_validated"] is True

    # Escalating to native Windows that also fails -> confirmed-port-divergence!
    win_bad = _sample_report(native=True, motion_status="frozen-port")
    triage_confirmed = classify_comparison(wine_bad, windows_report=win_bad)
    assert triage_confirmed["bucket"] == "confirmed-port-divergence"
    assert any("frozen-port" in issue for issue in triage_confirmed["windows"]["issues"])


def test_evaluate_report_flags_audio_pacing_and_save_divergences():
    res = evaluate_report_issues(
        _sample_report(pacing=2.1, audio_status="silent-mismatch", save_status="diverged")
    )
    assert not res["sync_error"]
    joined = " | ".join(res["issues"])
    assert "pacing ratio" in joined
    assert "silent-mismatch" in joined
    assert "save files diverged" in joined


def test_render_scorecard_html_includes_oracles_and_journeys():
    scorecard = {
        "created_utc": "2026-12-12T12:00:00+00:00",
        "backend": "wine",
        "summary": {
            "oracles_total": 1,
            "oracles_passed": 1,
            "journeys_total": 1,
            "journeys_passed": 1,
        },
        "oracles": [
            {
                "probe": "list-relations",
                "director_version": 850,
                "game": "findus-birthday",
                "backend": "wine",
                "status": "exact-match",
            }
        ],
        "journeys": [
            {
                "game": "findus-birthday",
                "journey": "player-registration",
                "audio_status": "matched",
                "triage": classify_comparison(_sample_report()),
            }
        ],
    }
    doc = render_scorecard_html(scorecard)
    assert "list-relations" in doc
    assert "player-registration" in doc
    assert "exact-match" in doc


def test_assessment_cannot_pass_partial_visits_small_controls_or_audio_only_failures():
    report = _sample_report()
    report["movies"].append({"movie": "BRIEF", "status": "too-few-frames"})
    assert classify_comparison(report)["bucket"] == "sync-error"
    report = _sample_report()
    report["movies"][0]["largest_non_text_region"] = 256
    assert classify_comparison(report)["bucket"] == "unconfirmed-wine-divergence"
    for status in ("activity-diverged", "extra-port-audio", "original-silent"):
        assert evaluate_report_issues(_sample_report(audio_status=status))["issues"]
