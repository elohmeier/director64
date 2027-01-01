"""Visit coverage and outcome checks have independent acceptance criteria."""

import json
from types import SimpleNamespace

import pytest

from director64.validate import breadth


def row(*movies, drawn=(), alerts=(), error=None, expectation=None, shortcut=False):
    return dict(
        movies=movies,
        drawn=drawn,
        alerts=alerts,
        error=error,
        expectation=expectation,
        shortcut=shortcut,
        handlers=["A.DXR/Internal/4/MovieScript/startmovie", "unmapped"],
    )


def test_diagnostics_require_execution_or_drawing():
    features = [
        "span/B.DXR/12",
        "draw/C.DXR/Shared/42",
        "handler/Shared.CXT/Cast/2/CastScript/x",
        "draw/B.DXR/D.DXR/6",
        "asset/E.DXR",
        "window-picture/HIDDEN.DXR",
        "peek/F.DXR",
    ]
    state = {"movie": "A.DXR", "diagnostics": {"features": features, "incomplete": False}}
    primary, handlers, drawn, pictures = set(), set(), set(), set()
    breadth.observe(state, primary, handlers, drawn, pictures)
    assert primary == {"A.DXR", "B.DXR"}
    assert drawn == {"B.DXR", "C.DXR"}
    assert pictures == {"HIDDEN.DXR"}
    assert handlers == {"Shared.CXT/Cast/2/CastScript/x"}
    state["diagnostics"]["incomplete"] = True
    with pytest.raises(ValueError, match="incomplete"):
        breadth.observe(state, primary, handlers, drawn, pictures)


def test_counts_are_per_game_and_per_identity():
    handlers = {"A.DXR/Internal/4/MovieScript/startmovie"}
    rows = [
        row("A.DXR", "Shared.CXT", drawn=["A.DXR", "B.DXR"], expectation=True),
        row("B.DXR", "C.DXR", alerts=["bad property"], shortcut=True),
        row("D.DXR", error="expected frame", expectation=False),
    ]
    summary = breadth.summarize({"A.DXR", "B.DXR", "C.DXR", "D.DXR"}, handlers, rows)
    assert summary["clean"] == 2 and summary["visited"] == 4
    assert summary["failures"] == 2
    assert summary["expectations_passed"] == summary["expectations_failed"] == 1
    assert summary["shortcut_only"] == ["C.DXR"]
    assert summary["drawn_only"] == []
    total = breadth.score({"a": summary, "b": summary}, 95, 95)
    assert total["clean_required"] == 8 and not total["clean_coverage_met"]
    assert total["coverage_met"] and not total["passing"]
    assert total["handlers"] == 2 and total["visited"] == 8


def test_gate_rounds_up_and_requires_a_replay_for_every_game():
    movies = {str(i) for i in range(744)}
    below = breadth.summarize(movies, set(), [row(*map(str, range(706)))])
    assert not breadth.score({"a": below}, 95)["coverage_met"]
    target = breadth.summarize(movies, set(), [row(*map(str, range(706)), drawn=["706"])])
    total = breadth.score({"a": target}, 95, 95)
    assert total["clean_required"] == 707 and total["clean_coverage_met"]
    strict = breadth.score({"a": target}, 95, 96)
    assert strict["coverage_met"] and not strict["passing"]
    assert total["required"] == 707 and total["passing"] and total["drawn_only"] == 1
    empty = breadth.summarize({"A.DXR"}, set(), [])
    assert not breadth.score({"a": target, "missing": empty}, 90)["coverage_met"]
    assert not breadth.score({}, 0)["passing"]


@pytest.mark.parametrize(
    "changes",
    [
        {"commands": ["step 2 3 4 0\nreboot"]},
        {"commands": ["state"]},
        {"commands": ["movie secret"]},
        {"seed": True},
        {"shortcut": "false"},
        {"expect": {}},
        {"expect": ["movie"]},
        {"source": "other"},
    ],
)
def test_private_replays_reject_nonplayer_inputs_before_startup(tmp_path, changes):
    game = SimpleNamespace(source={"sha256": "edition"})
    path = tmp_path / "input.json"
    path.write_text(json.dumps({"commands": [], "date": "2027-01-01"} | changes))
    with pytest.raises(ValueError):
        breadth.replay(game, path, tmp_path / "session.log")


def test_catalogued_breadth_cases_have_assertions():
    paths = sorted(breadth.repository().glob("games/*/breadth.json"))
    assert paths
    for path in paths:
        game = breadth.GameSpec.load(path.parent.name)
        for plan in breadth.journeys.plans(game, path.name):
            assert any(s.get("expect") and s.get("label") for s in plan["steps"])


def test_authored_controller_session_preserves_shortcut_tag(tmp_path, monkeypatch):
    folder = tmp_path / "build"
    folder.mkdir()
    game = SimpleNamespace(root=tmp_path, directory=tmp_path, source={"sha256": "edition"})
    plan = {"name": "controller", "covers": ["keyboard-shortcut"]}
    steps = [
        {"command": "state", "expected": {"movie": "START.DXR", "frame": 1, "tick": 0}},
        {"command": "key 59 0 1", "expected": {"movie": "START.DXR", "frame": 1, "tick": 1}},
    ]
    monkeypatch.setattr(breadth.journeys, "plans", lambda game: [plan])

    def run(game, plan, output, **kwargs):
        output.mkdir(parents=True)

    monkeypatch.setattr(breadth.journeys, "run_script", run)
    monkeypatch.setattr(breadth.routes, "recorded_sessions", lambda plan, folder: [steps])
    paths, failures = breadth.authored(game, folder, "2027-01-01")
    assert not failures
    assert json.loads(paths[0].read_text())["shortcut"] is True


def test_script_alerts_preserve_multiple_errors_between_observations(tmp_path):
    log = tmp_path / "session.log"
    log.write_bytes(
        b"NATIVE_TRACE SCRIPT_ERROR first\n"
        b"NATIVE_TRACE OTHER SCRIPT_ERROR ignored\n"
        b"NATIVE_TRACE SCRIPT_ERROR second\n"
    )
    assert list(breadth.script_alerts(log)) == ["first", "second"]
