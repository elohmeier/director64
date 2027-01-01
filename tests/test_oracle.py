"""Source-free tests for the automated differential Lingo micro-oracle suite."""

from pathlib import Path

from director64.project import repository
from director64.validate.oracle import (
    compare_outputs,
    normalize_lingo_literal,
    probe_source_to_lingo_movie,
    reference_cache_path,
    run_probe_in_port,
)


def test_normalize_lingo_literal_collapses_only_cosmetic_spacing():
    assert normalize_lingo_literal("[#a: 1, #b: 2]") == "[#a:1,#b:2]"
    assert normalize_lingo_literal('[ 1, "keep  spaces", 2 ]') == '[1,"keep  spaces",2]'
    assert normalize_lingo_literal("[1, 0]") != normalize_lingo_literal("[1, 1]")


def test_compare_outputs_distinguishes_exact_format_and_semantic_diffs():
    exact = compare_outputs("a\n[1, 2]\nDIRECTOR64_PROBE_COMPLETE\n", "a\r\n[1, 2]\r\n")
    assert exact["status"] == "exact-match"
    assert exact["exact_mismatch_count"] == 0
    assert exact["semantic_mismatch_count"] == 0

    fmt = compare_outputs("[#a: 1, #b: 2]\n", "[#a:1,#b:2]\n")
    assert fmt["status"] == "format-only-diff"
    assert fmt["exact_mismatch_count"] == 1
    assert fmt["semantic_mismatch_count"] == 0

    sem = compare_outputs("[1, 0]\n[2, 1]\n", "[1, 1]\n[2, 1]\n")
    assert sem["status"] == "diverged"
    assert sem["semantic_mismatch_count"] == 1
    assert sem["semantic_mismatches"][0]["line"] == 1


def test_probe_source_wrapping_hoists_globals_and_spaces_compact_syntax():
    body = (
        "global out\n"
        'out=new(xtra("fileio"))\n'
        'out.createFile("C:\\demo.txt")\n'
        'out.openFile("C:\\demo.txt",2)\n'
        "set x = 1\n"
        "repeat with n=1 to 2\n"
        '  out.writeString(string(n) & RETURN)\n'
        "end repeat\n"
        "out.closeFile()\n"
    )
    wrapped = probe_source_to_lingo_movie(body)
    lines = wrapped.splitlines()
    assert lines[1].strip() == "global out"
    assert lines[2].strip() == "on startup"
    assert 'out = new(xtra("fileio"))' in wrapped
    assert "set x to 1" in wrapped
    assert "repeat with n = 1 to 2" in wrapped
    assert "DIRECTOR64_PROBE_COMPLETE" in wrapped


def test_real_port_executes_tools_reference_probes_end_to_end():
    root = repository()
    cases = (
        ("string-bytes-dsix", 600, True),
        ("idle-handler-defaults", 700, False),
        ("idle-handler-defaults", 850, False),
        ("idle-handler-defaults", 1000, False),
        ("list-relations", 850, False),
        ("list-relations-extra", 850, False),
        ("chunk-expansion", 850, False),
    )
    for probe_name, version, extended_d6 in cases:
        source = (root / "tools/reference" / f"{probe_name}.lingo").read_text(encoding="ascii")
        result = run_probe_in_port(
            source, director_version=version, extended_d6=extended_d6, root=root
        )
        assert result["ok"], f"{probe_name} (D{version}) failed: {result['error']}"
        assert result["complete"], f"{probe_name} (D{version}) missing completion sentinel"
        assert len(result["output"].splitlines()) >= 6


def test_reference_cache_path_keys_on_probe_and_backend(tmp_path):
    p1 = reference_cache_path(
        tmp_path,
        probe_name="list-relations",
        probe_sha256="a" * 64,
        game_slug="findus-birthday",
        source_sha256="b" * 64,
        backend="wine",
        windows_version="win7",
    )
    p2 = reference_cache_path(
        tmp_path,
        probe_name="list-relations",
        probe_sha256="a" * 64,
        game_slug="findus-birthday",
        source_sha256="b" * 64,
        backend="windows",
        windows_version="win7",
    )
    assert p1 != p2
    assert p1.is_relative_to(Path(tmp_path) / "build/validation/oracles/cache")


def test_synthetic_score_value_type_and_side_effect_contracts():
    expected = {
        "list-types-dfive": ["[3, 3]", "[2, 2]"],
        "score-event-order": [
            '["prepare", 1]', '["enter", 1]', '["exit", 1]', '["prepare", 2]',
            '["stage", 2]', '["enter", 2]', '["exit", 2]'],
        "geometry-readback": [
            "point(80, 90)", "rect(1, 2, 80, 90)",
            "[point(80, 90), rect(1, 2, 80, 90), [80, 90], [1, 2, 80, 90]]"],
        "puppet-readback": [
            '["original", 0, point(0, 0)]', '["before", point(80, 90), 0]',
            '["after", point(80, 90), 0]', '["release", point(80, 90), 1, 0]'],
        "puppet-reentry": [
            '["prepare", 1, 1, point(81, 91), 0]',
            '["enter", 1, 1, point(81, 91), 0]',
            '["exit", 1, 1, point(81, 91), 0]',
            '["prepare", 2, 1, point(81, 91), 0]',
            '["stage", 2]',
            '["enter", 2, 0, point(81, 91), 0]',
            '["exit", 2, 0, point(81, 91), 0]',
            '["prepare", 3, 0, point(0, 0), 0]',
            '["enter", 3, 0, point(0, 0), 0]',
            '["exit", 3, 0, point(0, 0), 0]'],
        "color-argument": ["[42, 34, 30]"],
        "color-alias": [
            "[91, 91, 91, 91, 91, 12]", "[19, 19, 19]", "[30, 30, 30]", '[0, 1, "#5B131E"]'],
        "color-storage": [
            "[91, 91, 91, 12]", "[71, 12, 91]",
            *[f"[{v}, {v}]" for v in (18, 19, 19, 20, 128, 255)]],
        "window-defaults": [
            f"[{kind}, {visible if kind == -1 else 1}, {kind}]"
            for kind in (-1, 0, 1, 2, 4, -1) for visible in (0, 1)],
        "window-flags": [
            '["CONTROL", 1, -1]', '["CONTROL", 0, -1]', '["Before", 0, 1]', '["Before", 0, 4]',
            *[f"[{kind}, 0, {kind}]" for kind in range(5)],
            '["After", 0, 4]', '["CONTROL", 1, -1]'],
        "window-reopen": [
            '["CONTROL", 1, -1]', '["CONTROL", 1, 4]', '["Renamed", 1, 1]', '["Renamed", 1, 1]'],
        "stream-switch": [
            '[1, "playing", 1, 0]', '[1, "empty", 1, 0]', '[1, "stopped", 0, 0]',
            '[2, "playing", 0, 1]', '[2, "empty", 0, 1]', '[2, "stopped", 0, 0]',
            '["overlap", 1, 1]', '["remaining", 1, 0]', '["done", 0, 0]'],
        "idle-clock": [
            "[1, 34, -25, 0, 1, 1, 1]", "[2, 74, -10, 0, 1, 1, 1]",
            "[8, 255, 80, 0, 1, 1, 1]"] * 2,
        "channel-fraction": [f"[{v}, -{v}]" for v in (18, 19, 19, 20, 81)],
        "cast-name-collision": ['["first", 1, 0]', '["renamed", 1]'],
        "sound-channel-release": [
            f'["{action}", {channel}, 0]' for channel in (1, 2, 8)
            for action in ("initial", "break", "stop")],
    }
    for name, lines in expected.items():
        source = (repository() / "tools/reference" / f"{name}.lingo").read_text()
        version = 500 if name.endswith("dfive") else 850
        result = run_probe_in_port(source, director_version=version, extended_d6=version == 850)
        assert result["ok"], result["error"]
        assert result["output"].splitlines() == [*lines, "DIRECTOR64_PROBE_COMPLETE"]


def test_ink_recomputes_cached_verdict_using_raw_observations(monkeypatch):
    from director64.validate import oracle, reference

    spec = next(spec for spec in oracle.DEFAULT_ORACLES if spec.kind == "ink-precision")
    record = {"ok": True, "output": "observations", "ink_comparison": {"status": "passing"}}
    monkeypatch.setattr(oracle, "run_probe_in_reference", lambda *args, **kwargs: record)

    def fresh(game, text, modules, *, native_windows):
        assert text == "observations" and not native_windows
        return {"status": "failed"}

    monkeypatch.setattr(reference, "compare_precision", fresh)
    assert oracle.evaluate_oracle(spec)["status"] == "diverged"


def test_port_only_cannot_pass_on_skipped_ink_alone(tmp_path, monkeypatch):
    import json

    from director64.validate import oracle

    output = tmp_path / "build" / "evidence"
    monkeypatch.setattr(oracle, "repository", lambda: tmp_path)
    monkeypatch.setattr(oracle, "evaluate_oracle", lambda spec, **kw: {
        "status": "skipped" if spec.kind == "ink-precision" else "port-ok"})
    args = ["--output", str(output), "--port-only", "--probe", "ink-precision"]
    assert oracle.main(None, args) == 1
    assert oracle.main(None, [*args, "--probe", "geometry-readback"]) == 0
    report = json.loads((output / "matrix.json").read_text())
    assert (report["passed"], report["skipped"], report["failed"]) == (1, 1, 0)


def test_keyboard_focus_full_profiles_match_projector_release():
    source = (repository() / "tools/reference/keyboard-focus.lingo").read_text()
    for version in (700, 800):
        result = run_probe_in_port(
            source, director_version=version, extended_d6=True, full_engine=True
        )
        assert result["ok"], result["error"]
        assert result["output"].splitlines() == ["-1", "-1", "DIRECTOR64_PROBE_COMPLETE"]


def test_d8_marker_positions_match_original_projector():
    source = (repository() / "tools/reference/marker-positions.lingo").read_text()
    result = run_probe_in_port(source, director_version=800, extended_d6=True, full_engine=True)
    assert result["ok"], result["error"]
    assert result["output"].splitlines() == [
        "[1, 0, 1, 1]", "[23, 1, <Void>, 2]", "[40, 0, 2, 2]",
        "[100, 1, <Void>, 4]", "DIRECTOR64_PROBE_COMPLETE",
    ]


def test_fractional_sprite_positions_match_three_projectors():
    from director64.validate import oracle

    # Direct locH/locV and a point assigned to loc, positive and negative.
    expected = [f"[{v}, -{v}, {v}, -{v}]" for v in (18, 19, 19, 20, 128, 255)]
    for name in ("rounding-seven", "rounding-eight", "coordinate-rounding"):
        spec = next(s for s in oracle.DEFAULT_ORACLES if s.name == name)
        result = oracle.evaluate_oracle(spec, port_only=True)
        assert result["status"] == "port-ok", result
        assert result["port"]["output"].splitlines() == [*expected, "DIRECTOR64_PROBE_COMPLETE"]
