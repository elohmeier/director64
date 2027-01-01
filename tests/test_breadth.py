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


def test_action_replay_retains_boundaries_and_discriminates_controls(tmp_path, monkeypatch):
    from director64.validate import routes

    game = SimpleNamespace(slug="test", directory=tmp_path, source={"sha256": "edition"},
                           data={"port": {"entry_movie": "ROOM"}})
    monkeypatch.setattr(breadth.web, "probe_path", lambda game: "fake")
    mode = "normal"

    class FakeProbe:
        def __init__(self, path, movie, log, env, timeout):
            self.stderr_file = log.open("w")
            self.score = 0

        def receive(self, timeout):
            return dict(movie="ROOM", frame=1, score=self.score, tick=0,
                        diagnostics=dict(incomplete=False, features=[]))

        def send(self, command, ticks):
            if command.endswith(" 1") or mode == "weak":
                self.score = 1
            state = self.receive(0)
            if self.score == 0 and ticks == 1:
                if mode == "diverge":
                    state["frame"] = 2
                if mode == "missing":
                    del state["score"]
                if mode == "alert":
                    state["script_errors"] = 1
            return state

        def close(self):
            self.stderr_file.close()
            return SimpleNamespace(kind="ok")

        kill = close

    monkeypatch.setattr(breadth, "Probe", FakeProbe)
    commands = ["step 2 3 4 0", "step 3 3 4 1", "step 2 5 6 1", "step 1 5 6 0"]
    check = dict(before=0, at=4, expect={"score": {"change": "increased"}},
                 label="drag", control="score")
    assert breadth.omit_press(commands, check) == [
        "step 2 3 4 0", "step 3 3 4 0", "step 2 5 6 0", "step 1 5 6 0"
    ]
    record = dict(commands=commands, states=[dict(movie="ROOM", frame=1, tick=0)] * 5,
                  checkpoints=[dict(label="drag", state=4)], checks=[check])
    steps = routes.from_journey(record)
    monkeypatch.setattr(routes, "resolve", lambda *a, **kw: ([("drag", steps)], []))
    paths, _ = breadth.authored(game, tmp_path, "2027-01-01")
    assert json.loads(paths[0].read_text())["checks"] == [check]
    for mode in ("normal", "weak", "diverge", "missing", "alert"):
        result = breadth.replay(game, paths[0], tmp_path / "test.log")
        assert result["expectation"] is (mode == "normal")
        assert bool(result["controls"][0]["error"]) == (mode != "normal")
    mode = "normal"
    item = json.loads(paths[0].read_text())
    check = item["checks"][0]
    check["expect"]["frame"] = 1
    check["control_expect"] = {"score": 0, "frame": 2}
    paths[0].write_text(json.dumps(item))
    assert not breadth.replay(game, paths[0], tmp_path / "test.log")["expectation"]
    mode = "diverge"
    assert breadth.replay(game, paths[0], tmp_path / "test.log")["expectation"]
    check["control_expect"]["score"] = -1
    paths[0].write_text(json.dumps(item))
    assert not breadth.replay(game, paths[0], tmp_path / "test.log")["expectation"]
    mode = "normal"
    item["checks"].insert(0, dict(before=0, at=1, label="early", expect={"score": 1}))
    paths[0].write_text(json.dumps(item))
    result = breadth.replay(game, paths[0], tmp_path / "test.log")
    assert result["failed_command"] == 1 and "early" in result["error"]
    assert not result["controls"]


@pytest.mark.parametrize("change", [{"at": 3}, {"at": False}, {"before": -1},
                                    {"before": 1}, {"control": "missing"}, {"expect": {}},
                                    {"control_expect": {}},
                                    {"control_expect": {"score": 0, "tick": 2}},
                                    {"control_expect": {"other": 1, "score": 0}}])
def test_bad_action_checks_are_rejected_before_launch(tmp_path, change):
    check = dict(before=0, at=2, label="test", control="score", expect={"score": 1})
    raw = json.dumps(dict(date="2027-01-01", checks=[check | change],
                          commands=["step 1 2 3 1", "step 1 2 3 0"]))
    with pytest.raises(ValueError):
        breadth.replay_input(SimpleNamespace(source={"sha256": "edition"}), tmp_path, raw)


def test_control_omits_one_complete_input_and_preserves_motion_and_boundaries():
    move = "step 120 400 320 0"
    keys = ["key 126 30 1", move, "key 126 30 0"]
    check = dict(before=1, at=4)
    assert breadth.omit_press([move, *keys, move], check) == [move, "state", move, "state"]
    pad = ["pad 3 0 1 4", "pad 6 1 1 4", "pad 2 0 0 0"]
    assert breadth.omit_press([move, *pad], check) == [
        move, "pad 3 0 1 0", "pad 6 1 1 0", "pad 2 0 0 0"]
    for commands in ([keys[0], *keys], [move, *keys[:2], "key 125 30 0"],
                     [move, keys[0], "step 1 0 0 1", keys[2]], [pad[0], *pad],
                     [move, "pad 3 0 1 5", *pad[1:]], [move, pad[0], "pad 1 0 0 2", pad[2]]):
        with pytest.raises(ValueError):
            breadth.omit_press(commands, check)
