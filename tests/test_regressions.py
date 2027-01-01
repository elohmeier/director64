"""Private defect replays must survive re-imports and rebuilds."""

import json
from types import SimpleNamespace

import pytest

from director64.validate import regressions


def test_regression_history_requires_checked_effects(tmp_path, monkeypatch):
    game = SimpleNamespace(slug="test", source={"sha256": "edition"})
    root = tmp_path / "runs"
    inputs = tmp_path / "original" / game.slug
    inputs.mkdir(parents=True)
    case = dict(commands=["step 1 4 5 0"], date="2027-01-01", error="missing stroke")
    path = inputs / "first.json"
    path.write_text(json.dumps(case))
    duplicate = inputs / "second.json"
    duplicate.write_text(json.dumps(case | {"seed": 42, "error": "blank page"}))
    result = dict(sha256="digest", expectation=None, alerts=[], error="bad paint",
                  controls=[], failed_command=1, final_movie="ROOM")
    monkeypatch.setattr(regressions.routes, "verified_build", lambda g: {"build": 1})
    monkeypatch.setattr(regressions.breadth, "replay", lambda *args: result)

    def verify(status, sources=()):
        assert regressions.run(game, root, sources, 1) == (status == "asserted")
        report = json.loads((root / game.slug / "latest.json").read_text())
        assert report["counts"] == {status: 1}
        record, = report["cases"].values()
        assert record["reported"] == ["blank page", "missing stroke"]
        assert record["failed_command"] == result["failed_command"]

    verify("failing", [inputs.parent])
    result.update(error=None, failed_command=None)
    verify("unverified")
    path.write_text(json.dumps(case | {"expect": {"movie": "ROOM"}}))
    result.update(expectation=True)
    verify("unverified", [inputs.parent])
    checks = [dict(before=0, at=1, label="draw", expect={"score": 1})]
    path.write_text(json.dumps(case | {"checks": checks}))
    verify("asserted", [inputs.parent])
    result.update(alerts=["alert"], failed_command=1)
    verify("regressed")
    verify("regressed")
    assert len(list((root / game.slug).glob("*/report.json"))) == 6
    duplicate.write_text(json.dumps(case | {"expect": {"movie": "ELSEWHERE"}}))
    with pytest.raises(ValueError, match="conflicting"):
        regressions.run(game, root, [inputs.parent], 1)
