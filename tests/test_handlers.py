"""Accounting and outcome contracts for isolated production VM calls."""

import json
from types import SimpleNamespace

import pytest

from director64.validate import handlers as h


def handler(**overrides):
    return (
        dict(
            movie="TEST.DXR",
            cast="Internal",
            member=7,
            script_type="MovieScript",
            name="demo",
            parameters=[],
            properties=[],
            script_globals=[],
            body=[],
        )
        | overrides
    )


def test_handler_protocol_checks_the_invocation_and_step_evidence():
    assert h.request(handler(parameters=["me", "num"]), "placement", ["n:7"]) == (
        "TEST.DXR\tInternal\t7\tMovieScript\tdemo\t1\tplacement\tn:7\n"
    )
    for field in ("s:a\tb", "y:a\n", "s:\0"):
        with pytest.raises(ValueError):
            h.request(handler(), "first", [field])
    for line in ["returned\t0\t0\t\t", "missing\t1\t0\t\t", "unexpected\t1\t0\t\t"]:
        with pytest.raises(ValueError):
            h.decode(line)


def test_unit_coverage_counts_executed_targets_once_and_reports_distinct_outcomes():
    finished = h.decode("returned\t1\t2\t6f6b\t")
    assert finished["value"] == "ok"
    error = h.decode("script_error\t4\t0\t\t626164")
    assert error["diagnostic"] == "bad"
    attempts = {
        "A": [error, finished, finished],
        "B": [h.decode("yielded\t5\t0\t\t")],
        "C": [error],
        "D": [h.decode("setup\t0\t0\t\t")],
    }
    game = h.summarize(attempts, {"D", "uncompiled"})
    assert game["executed"] == 3 and game["returned"] == 1
    assert game["other_executed"] == game["yielded_only"] == game["player"] == 1
    assert game["combined"] == 4 and game["unexecuted"] == ["D"]
    assert game["player_or_returned"] == 2
    total = h.score({"a": game, "b": game}, 95)
    assert total["required"] == 8 and total["executed"] == 6 and not total["coverage_met"]
    assert h.score({"a": game}, 75)["passing"]
    for metric in ("player", "returned"):
        assert not h.score({"a": game}, 75, metric)["passing"]
        assert h.score({"a": game}, 25, metric)["passing"]
    assert not h.score({}, 0)["passing"]


def test_gate_rejects_signals_unchecked_required_returns_and_mismatches():
    crash = h.decode("signal\t0\t0\t11\t")
    good = h.decode("returned\t1\t1\t42\t")
    for rows, required in [
        ([good, crash], set()),
        ([good], {"a"}),
        ([good | {"matched": False}], {"a"}),
    ]:
        report = h.summarize({"a": rows}, set(), required)
        total = h.score({"slug": report}, 95)
        assert total["coverage_met"] and not total["passing"]


def test_failure_groups_keep_first_execution_and_distinct_player_overlap():
    setup = dict(status="setup", steps=0, diagnostic="startup failed")
    void = dict(
        status="script_error",
        steps=5,
        diagnostic="ACT.DXR:1:init:42: unimplemented method: show (receiver 0)",
    )
    budget = dict(status="budget", steps=50000)
    calls = {
        "A": [setup, void, budget, setup],
        "B": [void, dict(status="returned", steps=2)],
        "C": [budget, budget],
        "D": [setup],
    }
    game = h.summarize(calls, {"A", "B"})
    assert game["other_in_player"] == 1
    assert game["failure_groups"] == {
        "method on VOID": dict(count=1, player=1, example="A"),
        "budget": dict(count=1, player=0, example="C"),
    }
    total = h.score({"one": game, "two": game}, 95)
    assert sum(g["count"] for g in total["failure_groups"].values()) == total["other_executed"]
    assert total["failure_groups"]["method on VOID"] == dict(count=2, player=2, example="one/A")


def test_independent_scalar_and_collection_shape_checks():
    def expected(expr, **overrides):
        return h.expected(handler(body=[{"op": "return", "value": expr}], **overrides))

    assert h.expected(handler()) == (h.VOID, None)
    assert expected(["variable", "true"], properties=["true"]) is None
    assert expected(["call", "do", []]) is None
    text = ["binary", "&&", ["string", "ok"], ["variable", "quote"]]
    assert expected(text) == (h.STRING, 'ok "')
    assert h.matches(h.decode("returned\t3\t3\t4142\t"), expected(["symbol", "ab"]))
    assert not h.matches(h.decode("returned\t3\t2\t6162\t"), expected(["symbol", "ab"]))
    assert h.matches(h.decode("returned\t3\t6\t1\t"), expected(["proplist", [["x", 1]]]))
    assert not h.matches(h.decode("returned\t3\t5\t1\t"), expected(["list", []]))


def test_player_results_require_clean_routes_matching_build_and_input(tmp_path, monkeypatch):
    folder = tmp_path / "demo"
    folder.mkdir()
    game = SimpleNamespace(slug="demo", source={"sha256": "source"})
    path = folder / "case.json"
    path.write_text("{}")
    monkeypatch.setattr(h.routes, "verified_build", lambda g: "build")
    case = dict(
        alerts=[],
        error=None,
        expectation=True,
        input=str(path),
        source="source",
        sha256=h.web.sha256(path),
        handlers=["A"],
    )
    rows = [
        case,
        case | {"handlers": ["B"], "alerts": ["alert"]},
        case | {"handlers": ["C"], "expectation": False},
    ]
    report = folder / "report.json"
    report.write_text(json.dumps(dict(build="build", sessions=rows)))
    assert h.player_hits(game, [tmp_path]) == {"A"}
    path.write_text("changed")
    with pytest.raises(ValueError, match="changed"):
        h.player_hits(game, [tmp_path])
    monkeypatch.setattr(h.routes, "verified_build", lambda g: "new")
    with pytest.raises(ValueError, match="stale"):
        h.player_hits(game, [tmp_path])
