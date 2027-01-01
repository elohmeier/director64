import time
from types import SimpleNamespace

import pytest

from director64.validate import fuzz, playtest


def test_boot_save_and_edition():
    game = SimpleNamespace(slug="test")
    build = {"profile": {"source": "a", "save_bytes": 4}, "package": {"sha256": "p"}}
    report = {"game": "test", "package": "p", "platform": "web", "source": "a",
              "schema_version": 1, "recording": {"incomplete": False, "flash_bytes": 4,
              "flash": [[1, "4142"]], "commands": ["edit 2 2020", "step 5 0 0 1"]}}
    flash, commands = playtest.restore(report, build, game)
    assert flash == b"\xffAB\xff" and commands == report["recording"]["commands"]
    with pytest.raises(ValueError):
        playtest.restore(report | {"source": "b"}, build, game)
    report["recording"]["incomplete"] = True
    with pytest.raises(ValueError):
        playtest.restore(report, build, game)


def test_divergence_and_typed_minimization():
    trace = {"events": ["1 handler/A", "2 seek 2 3"], "dropped": 0, "features": []}
    a = {"diagnostics": trace, "frame_trace": ["a"], "frame_sha256": "x", "audio_events": []}
    b = a | {"diagnostics": trace | {"events": ["1 handler/A"]}}
    assert playtest.first_difference(a, b)["index"] == 1
    assert playtest.first_difference(a, a | {"frame_trace": ["b"]})["kind"] == "frame_trace"
    assert playtest.first_difference(a, {}, False) is None
    assert not playtest.matches({"saves": {"a": 1}}, {"saves": {"a": True}})
    assert fuzz.minimize_commands(["hover", "play", "release"], lambda c: "play" in c,
                                  time.monotonic() + 1) == ["play"]


def test_recorded_simulation_tail_and_exact_input_boundaries():
    held = list(playtest.trace_parts("step 91 23 0 1"))
    assert held == ["step 30 23 0 1"] * 3 + ["step 1 23 0 1"]
    assert list(playtest.trace_parts("pad 0 1 2 0")) == ["pad 0 1 2 0"]
    assert list(playtest.trace_parts("key 1 5 1")) == ["key 1 5 1"]
    data = {"events": ["1 handler/A", "1 scene 42", "2 seek 2 3"], "dropped": 7}
    observed = list(playtest.simulation_events(
        ["0 boot", "1 draw/ROOM/1/2", "1 handler/A", "1 span/ROOM/2", "2 seek 2 3"]))
    assert playtest.recorded_difference(data, observed) is None
    assert playtest.recorded_difference(data | {"dropped": 0}, observed)["replayed"] == "0 boot"
    assert playtest.recorded_difference(data, observed[:-1] + ["2 seek 2 4"])["recorded"] == (
        "2 seek 2 3")


def test_fixed_build_preserves_prior_reproduction_and_regression_evidence(tmp_path):
    import json

    for reproduced, caught in ((True, False), (True, True), (False, False)):
        playtest.track(tmp_path, "same", reproduced, caught)
    assert json.loads((tmp_path / "same.json").read_text()) == {"reproduced": True, "caught": True}
