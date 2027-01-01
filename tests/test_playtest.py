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
