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
