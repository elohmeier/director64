"""Gameplay qualification must preserve the journey's input and destination."""

import json

import pytest

from director64.validate import routes


@pytest.mark.parametrize("verb", ["step", "pad"])
@pytest.mark.parametrize("ticks", [0, 1, 2, 11, 33, 1800])
def test_sampling_is_inside_original_input(verb, ticks):
    cmd = f"{verb} {ticks} 23 14 1"
    prefix, count, advance = routes.split_tail(cmd, 8, 4)
    commands = [prefix] + [advance] * (count - 1)
    assert sum(int(c.split()[1]) for c in commands) == ticks
    assert {tuple(c.split()[2:]) for c in commands} == {("23", "14", "1")}
    assert 1 <= count <= 8


def test_replay_rejects_drift_alerts_and_missing_checkpoints():
    state = {"movie": "ROOM", "tick": 100, "frame": 42, "globals": {"score": "2"}}
    record = {
        "commands": ["step 100 0 0 0"],
        "states": [{}, state],
        "checkpoints": [{"label": "room", "state": 1}],
    }
    step = routes.from_journey(record)[1]
    routes.verify_step(state, step)
    for change in ({"movie": "INTRO"}, {"tick": 101}, {"globals": {}}, {"script_errors": 1}):
        with pytest.raises(RuntimeError):
            routes.verify_step(state | change, step)
    with pytest.raises(ValueError):
        routes.from_journey(record | {"checkpoints": []})
    with pytest.raises(ValueError):
        routes.from_journey(record | {"error": "failed"})


def test_legacy_recording_keeps_boot_and_reboot_but_drops_inspections(tmp_path):
    p = tmp_path / "session.jsonl"
    commands = ["boot", "inspect a", "step 10 4 5 0", "reboot"]
    p.write_text(
        "\n".join(
            json.dumps({"command": c, "movie": "A", "frame": 1, "tick": i})
            for i, c in enumerate(commands)
        )
    )
    replay = routes.from_metrics(p)
    assert [s["command"] for s in replay] == ["state", commands[2], "reboot"]
    assert replay[-1]["label"] == "complete"
    assert replay[-1]["expected"]["tick"] == 3


def test_allocation_serial_drift_preserves_aliases_and_identity():
    from director64.validate import routes

    ids = routes.InstanceIds()
    step = {"expected": {"globals": {"a": "<instance 5>", "b": "<instance 5>"}}}
    routes.verify_step({"globals": {"a": "<instance 8>", "b": "<instance 8>"}}, step, ids)
    with pytest.raises(RuntimeError):
        routes.verify_step({"globals": {"a": "<instance 9>", "b": "<instance 9>"}}, step, ids)
    with pytest.raises(RuntimeError):
        routes.verify_step({"globals": {"a": "<instance 8>", "b": "<instance 9>"}}, step)


def test_verify_replay_checks_each_boot_and_reports_the_first_difference(tmp_path, monkeypatch):
    from types import SimpleNamespace

    game = SimpleNamespace(data={"port": {"entry_movie": "ROOM"}}, source={"sha256": "edition"})
    monkeypatch.setattr(routes.web, "probe_path", lambda _: "fake")
    metrics = tmp_path / "metrics"
    metrics.mkdir()
    record = [{"command": "boot", "movie": "ROOM", "tick": 0},
              {"command": "step 5 1 1 0", "movie": "ROOM", "tick": 5}]
    for i in range(2):
        (metrics / f"{i}.jsonl").write_text("\n".join(map(json.dumps, record)))
    # Legacy scripts can write their own replay.json with an unrelated format.
    (tmp_path / "replay.json").write_text("[]")
    plan = {"legacy": "script"}

    class Probe:
        tick = 5

        def __init__(self, path, movie, stderr, env, timeout):
            assert env["DIRECTOR64_PROBE_DIAGNOSTICS"] == "coverage"
            self.stderr_file = SimpleNamespace(closed=False)

        def receive(self, timeout):
            return {"diagnostics": {}, "movie": "ROOM", "tick": 0}

        def send(self, command, ticks):
            assert command == record[1]["command"] and ticks == 5
            return {"diagnostics": {}, "movie": "ROOM", "tick": self.tick}

        def close(self):
            self.stderr_file.closed = True
            return SimpleNamespace(kind="ok")

        kill = close

    monkeypatch.setattr(routes, "Probe", Probe)
    sessions = routes.verify_sessions(game, plan, tmp_path, "2026-03-04", 5)
    assert [s["boundaries"] for s in sessions] == [2, 2]
    assert json.loads((tmp_path / "verified-2.json").read_text())["steps"][1]["label"] == "complete"
    Probe.tick += 1
    with pytest.raises(ValueError, match="session 1, command 1 .*tick"):
        routes.verify_sessions(game, plan, tmp_path, "2026-03-04", 5)


def test_inherited_save_or_seed_cannot_change_qualified_boot(monkeypatch):
    monkeypatch.setenv("DIRECTOR64_PROBE_SEED", "123")
    with pytest.raises(ValueError, match="seed"):
        routes.verified_build(None)
    monkeypatch.setenv("DIRECTOR64_PROBE_SEED", "42")
    monkeypatch.setenv("DIRECTOR64_PROBE_FLASH", "old.bin")
    with pytest.raises(ValueError, match="flash"):
        routes.verified_build(None)
