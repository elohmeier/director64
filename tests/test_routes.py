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
