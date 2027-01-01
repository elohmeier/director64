"""Checked exploration keeps the original actions, baselines and failure witnesses."""

import json
from types import SimpleNamespace

import pytest

from director64.validate import breadth, explore


def prefix(label="ready"):
    return dict(commands=["step 1 0 0 0"],
                checks=[dict(before=0, at=1, label=label, expect={"movie": "PLAY"})])


def scenario():
    return dict(name="repeat", route="journey:play", through="ready", cycles=[2, 2],
                setup=[dict(label="start", commands=["step 1 2 3 0"], expect={"frame": 4})],
                steps=[dict(label="press", commands=["key 126 30 1", "step 5..60 2 3 0",
                                                     "key 126 30 0"],
                            expect={"score": {"change": "increased"}}, control="score")],
                finish=[dict(label="save", commands=["reboot"], expect={"score": 2})])


def test_all_scenarios_resolve_and_generate_replayable_commands():
    paths = sorted(explore.repository().glob("games/*/explore.json"))
    assert paths
    for path in paths:
        game = explore.GameSpec.load(path.parent.name)
        for spec in explore.scenarios(game):
            plan = explore.opening(game, spec)
            label = spec["through"]
            assert plan["steps"][-1]["label"] == label
            for index in range(3):
                case = explore.generate(game, spec, plan, prefix(label), "2026-12-24", 42, index)
                breadth.replay_input(game, path, json.dumps(case).encode())
                assert case["checks"][-1]["at"] == len(case["commands"])
                assert case["cycles"] >= spec["cycles"][0]
                if "game_seed" in spec:
                    assert case["seed"] == spec["game_seed"]


def test_repeated_controls_omit_only_the_current_press():
    game = SimpleNamespace(slug="test", source={"sha256": "edition"})
    start = prefix()
    args = game, scenario(), {"covers": ["keyboard-shortcut"]}, start, "2026-12-24", 9
    case = explore.generate(*args, 3)
    assert case == explore.generate(*args, 3)
    assert case["commands"] != explore.generate(*args, 4)["commands"]
    assert start == prefix()
    assert case["shortcut"]
    assert [(c["label"], c["before"], c["at"]) for c in case["checks"]] == [
        ("ready", 0, 1), ("setup/start", 1, 2), ("1/press", 2, 5),
        ("2/press", 5, 8), ("finish/save", 8, 9)]
    commands = case["commands"]
    assert all(5 <= int(commands[i].split()[1]) <= 60 for i in [3, 6])
    assert breadth.omit_press(commands, case["checks"][3]) == [
        *commands[:5], "state", commands[6], "state"]
    with pytest.raises(ValueError, match="did not reach"):
        explore.generate(game, scenario(), {}, prefix("skipped"), "2026-12-24", 9, 0)


@pytest.mark.parametrize("changes", [
    {"cycles": [0, 1]}, {"cycles": [True, 1]}, {"game_seed": -1}, {"steps": []},
    {"steps": [dict(label="idle", commands=["step 10 0 0 0"], expect={"movie": "PLAY"})]},
    {"steps": [dict(label="start", commands=["reboot"], expect={"score": 2})]},
    {"steps": [dict(label="end", commands=["reboot"], expect={"score": 2}, when={"frame": 1})]},
])
def test_bad_recipes_cannot_skip_gameplay(tmp_path, changes):
    game = SimpleNamespace(directory=tmp_path)
    (tmp_path / "explore.json").write_text(json.dumps(
        dict(schema_version=1, scenarios=[scenario() | changes])))
    with pytest.raises(ValueError):
        explore.scenarios(game)


@pytest.mark.parametrize("bad", ["step 10..1 1 2 0", "pad 1..100001 0 0 1", "inspect score"])
def test_duration_ranges_and_player_commands_are_checked(bad, tmp_path):
    game = SimpleNamespace(slug="test", source={"sha256": "edition"})
    spec = scenario()
    spec["setup"][0]["commands"] = [bad]
    with pytest.raises(ValueError):
        case = explore.generate(game, spec, {"covers": []}, prefix(), "2026-12-24", 42, 0)
        breadth.replay_input(game, tmp_path / "case.json", json.dumps(case).encode())


@pytest.mark.parametrize("matches", [True, False])
def test_failure_prefix_must_reproduce_same_symptom(tmp_path, monkeypatch, matches):
    game = SimpleNamespace(slug="test", source={"sha256": "edition"})
    case = explore.generate(game, scenario(), {"covers": []}, prefix(), "2026-12-24", 42, 0)
    row = dict(failed_command=5, error="wrong score", alerts=[])
    folder = tmp_path / "test"
    folder.mkdir()

    def replay(game, path, log):
        item, commands, _, _ = breadth.replay_input(game, path, path.read_bytes())
        assert commands == case["commands"][:5]
        assert item["checks"] == case["checks"][:3]
        return dict(row, error="wrong score" if matches else "unexpected quit")

    monkeypatch.setattr(breadth, "replay", replay)
    explore.save_failure(game, folder, tmp_path / "input.json", case, row)
    saved = json.loads((tmp_path / "failures/test/input.json").read_bytes())
    assert ("reproduced_prefix" in row) == matches
    assert saved["commands"] == case["commands"][:5 if matches else 9]


def test_missing_checks_controls_and_script_alerts_cannot_pass(tmp_path):
    case = dict(cycles=1, checks=[dict(label="press", control="score")])
    result = dict(sha256="digest", expectation=True, alerts=[], error=None, failed_command=None,
                  controls=[dict(label="press", field="score", error=None)])
    path = tmp_path / "input.json"
    assert explore.outcome(path, case, result)["passed"]
    for change in [dict(controls=[]), dict(expectation=None), dict(alerts=["bad property"]),
                   dict(controls=[dict(label="another", field="score", error=None)])]:
        assert not explore.outcome(path, case, result | change)["passed"]
