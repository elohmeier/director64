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


def review(*items, profile="extended", scripts=(), player=()):
    handlers = {h.identity(item): item for item in items}
    owners = dict.fromkeys(handlers, 3)
    return h.dispatch.audit(handlers, (profile, set(scripts), owners), player)


def test_dispatch_overapproximates_names_across_casts_and_follows_indirect_calls():
    entry = handler(
        name="startmovie",
        body=[
            {
                "op": "call",
                "value": ["call", "sendsprite", [["number", 1], ["symbol", "Activate"]]],
            },
            {"op": "set", "target": ["the", "keydownscript"], "value": ["string", "onKey"]},
        ],
    )
    activate = handler(
        name="activate",
        body=[
            {
                "op": "call",
                "value": [
                    "method",
                    "new",
                    ["call", "timeout", [["string", "timer"]]],
                    [["number", 60], ["symbol", "wake"], ["variable", "me"]],
                ],
            }
        ],
    )
    dead = handler(name="unused", body=[{"op": "call", "value": ["call", "unused", []]}])
    items = [
        entry,
        activate,
        handler(name="activate", cast="Elsewhere"),
        handler(name="wake"),
        handler(name="onkey"),
        dead,
    ]
    result = review(*items)
    assert result == dict(no_path=[h.identity(dead)], no_score=[], unresolved=[], conflicts=[])
    observed = review(*items, player={h.identity(dead)})
    assert observed["conflicts"] == [h.identity(dead)] and not observed["no_path"]


def test_dispatch_skips_entire_package_on_unknown_reachable_selector():
    author = {
        "op": "case",
        "selector": ["the", "runmode"],
        "branches": [
            {
                "values": [["string", "Author"]],
                "body": [{"op": "call", "value": ["call", "do", [["variable", "code"]]]}],
            }
        ],
    }
    entry = handler(name="mouseup", body=[author])
    other = handler(name="unused")
    assert review(entry, other)["no_path"] == [h.identity(other)]
    result = review(entry, other, profile="other")
    assert result["unresolved"] == ["mouseup"] and not result["no_path"]
    entry["body"] = [
        {"op": "set", "target": ["the", "mouseupscript"], "value": ["variable", "empty"]}
    ]
    assert review(entry, other)["no_path"] == [h.identity(other)]
    assert review(entry, other, handler(script_globals=["empty"]))["unresolved"] == ["mouseup"]


def test_only_plain_d6_score_script_absence_without_explicit_calls_is_used():
    exit_frame = handler(name="exitframe", script_type="BehaviorScript")
    assert not review(exit_frame)["no_score"]
    assert review(exit_frame, profile="plain")["no_score"] == [h.identity(exit_frame)]
    assert not review(exit_frame, profile="plain", scripts=[(3, 7)])["no_score"]
    caller = handler(
        name="beginSprite",
        body=[
            {"op": "call", "value": ["call", "call", [["symbol", "exitFrame"], ["variable", "me"]]]}
        ],
    )
    assert not review(exit_frame, caller, profile="plain")["no_score"]


def test_dispatch_inventory_and_score_keep_original_denominator():
    rows = ["plain", "3\t7", "", "3\tkey"]
    assert h.dispatch.inventory(rows) == ("plain", {(3, 7)}, {"key": 3})
    with pytest.raises(ValueError, match="duplicate"):
        h.dispatch.inventory([*rows, rows[-1]])
    summary = h.summarize({"key": []}, set())
    summary["dispatch"] = dict(no_path=1, no_score=0, unresolved=0, conflicts=0)
    total = h.score({"game": summary}, 95, "player")
    assert total["inventory"] == total["required"] == 1
    assert total["player_upper_bound"] == 0 and not total["passing"]


def test_dispatch_handles_selector_buffers_and_nested_primary_edits():
    target = handler(name="a" * 23)
    entry = handler(
        name="startmovie",
        body=[
            {
                "op": "call",
                "value": [
                    "method",
                    "new",
                    ["call", "timeout", []],
                    [["number", 30], ["symbol", "a" * 24]],
                ],
            }
        ],
    )
    assert not review(entry, target)["no_path"]
    entry["body"] = [
        {
            "op": "set",
            "target": ["chunk", "char", ["the", "mouseupscript"]],
            "value": ["string", "A"],
        }
    ]
    assert review(entry, target)["unresolved"] == ["startmovie"]


def test_reachable_score_keeps_witness_target_independent_of_new_hits():
    sample = h.summarize({str(i): [] for i in range(100)}, set(map(str, range(80))))
    sample.update(witnessed=21, reachable=19, new_player=61)
    total = h.score({"a": sample}, 95, "reachable")
    assert total["denominator"] == 21 and total["required"] == 20
    assert total["player"] == 80 and total["inventory"] == 100
    assert not total["passing"]
    assert h.score({"a": sample | dict(reachable=20, new_player=60)}, 95, "reachable")["passing"]
    assert not h.score({"a": sample}, 95, "player")["passing"]
    assert not h.score({}, 0, "reachable")["passing"]


def test_reachable_requires_separate_reports_and_checks_every_witness(tmp_path, monkeypatch):
    game = SimpleNamespace(slug="demo", source={"sha256": "source"})
    monkeypatch.setattr(h.routes, "verified_build", lambda g: "build")
    case = tmp_path / "input.json"
    item = dict(date="2027-01-01", commands=["step 1 32 32 0"], expect={"frame": 1})
    case.write_text(json.dumps(item))
    session = dict(
        game="demo",
        date=item["date"],
        commands=1,
        seed=42,
        shortcut=False,
        input=str(case),
        sha256=h.web.sha256(case),
        source="source",
        alerts=[],
        error=None,
        expectation=True,
        handlers=["A", "B", "synthetic"],
    )

    def report(name, *sessions):
        folder = tmp_path / name / game.slug
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "report.json").write_text(json.dumps(dict(build="build", sessions=sessions)))
        return folder.parent

    inventory = {"A", "B", "C", "D", "E"}
    old = report("prior", session, session | dict(error="early stop", handlers=["C"]))
    now = report(
        "now",
        session | dict(handlers=["A", "D"]),
        session | dict(alerts=["alert"]),
        session | dict(expectation=None, handlers=["C"]),
        session | dict(expectation=False, handlers=["B"]),
    )
    player, data = h.reachability(game, [now], [old, old], inventory)
    assert player == {"A", "D"}
    assert data["witnessed"] == ["A", "B", "C"]
    assert data["missing"] == ["B", "C"] and data["new_player"] == ["D"]
    with pytest.raises(ValueError, match="independently"):
        h.reachability(game, [old], [old], inventory)
    with pytest.raises(ValueError, match="empty player witness"):
        h.reachability(game, [now], [old], {"E"})
    with pytest.raises(ValueError, match="missing current"):
        h.reachability(game, [], [old], inventory)
    changed = report("wrong", session | dict(seed=23))
    with pytest.raises(ValueError, match="differs from input"):
        h.reachability(game, [now], [changed], inventory)
    case.write_text(json.dumps(item | dict(commands=["goto somewhere"])))
    injected = report("injected", session | dict(sha256=h.web.sha256(case), error="failed"))
    with pytest.raises(ValueError, match="cannot inject"):
        h.reachability(game, [now], [injected], inventory)
