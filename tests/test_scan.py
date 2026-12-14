"""Unit tests for the Layer-1 automated glitch scanner (director64 scan)."""

from __future__ import annotations

import json
from pathlib import Path

from director64.validate.scan import (
    audit_builtin_arities,
    audit_conversion,
    audit_member_constructors,
    audit_profile_gating,
    audit_program_streams,
    audit_system_properties,
    audit_system_property_setters,
    audit_typed_members_and_methods,
    detect_film_oscillations,
    detect_native_traces,
    detect_pixel_flicker,
    detect_revisit_leaks,
    detect_rewind_reversions,
    detect_sprite_dropouts,
    detect_transition_flashes,
    tile_hashes_and_luma,
)


def _solid_rgba(width: int, height: int, rgb: tuple[int, int, int]) -> bytes:
    px = bytes((rgb[0], rgb[1], rgb[2], 255))
    return px * (width * height)


def _rect_rgba(
    width: int,
    height: int,
    bg: tuple[int, int, int],
    rect: tuple[int, int, int, int],
    fg: tuple[int, int, int],
) -> bytes:
    buf = bytearray(_solid_rgba(width, height, bg))
    left, top, right, bottom = rect
    fg_px = bytes((fg[0], fg[1], fg[2], 255))
    for y in range(max(0, top), min(height, bottom)):
        row = y * width * 4
        for x in range(max(0, left), min(width, right)):
            off = row + x * 4
            buf[off : off + 4] = fg_px
    return bytes(buf)


def test_audit_conversion_reports_problems_and_approximations(tmp_path: Path) -> None:
    model = tmp_path / "model.json"
    model.write_text(
        json.dumps(
            {
                "problems": [{"movie": "A.DXR", "detail": "broken"}],
                "approximations": [
                    {"kind": "source-palette-reference-search", "movie": "A.DXR"},
                    {"kind": "source-palette-reference-search", "movie": "B.DXR"},
                    {"kind": "text-layout", "detail": "extended paragraph layout"},
                    {"kind": "unavailable-source-font", "detail": "ignored"},
                    {"kind": "film-pose-trim"},
                ],
            }
        ),
        encoding="utf-8",
    )
    findings = audit_conversion(model)
    kinds = [(f.kind, f.severity, f.details.get("approx_kind")) for f in findings]
    assert ("conversion_problem", "error", None) in kinds
    assert ("conversion_approximation", "error", "source-palette-reference-search") in kinds
    assert ("conversion_approximation", "warning", "text-layout") in kinds
    ignored = {"unavailable-source-font", "film-pose-trim"}
    assert all(f.details.get("approx_kind") not in ignored for f in findings)


def test_detect_film_oscillations_catches_fighting_controllers_and_ignores_normal_loop() -> None:
    # Exact pattern observed in HUEHNER.DXR round 2 before the endSprite fix.
    fighting_seq = [1, 3, 2, 3, 2, 3, 2, 4, 3, 4, 3, 4]
    fighting_samples = [
        {
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "tick": i,
            "sprites": [
                {
                    "channel": 80,
                    "member": 28573713,
                    "name": "huhn_2.1",
                    "member_type": 2,
                    "visible": True,
                    "film_frame": ff,
                }
            ],
        }
        for i, ff in enumerate(fighting_seq)
    ]
    hits = detect_film_oscillations(fighting_samples, "huehner_r2")
    assert len(hits) == 1
    assert hits[0].kind == "film_oscillation"
    assert hits[0].details["channel"] == 80

    # Normal 10 fps film loop (6 ticks per frame, wrapping 20 -> 0 -> 1) must not trigger.
    normal_seq = [18] * 6 + [19] * 6 + [20] * 6 + [0] * 6 + [1] * 6
    normal_samples = [
        {
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "tick": i,
            "sprites": [
                {
                    "channel": 80,
                    "member": 28573713,
                    "name": "huhn_2.1",
                    "member_type": 2,
                    "visible": True,
                    "film_frame": ff,
                }
            ],
        }
        for i, ff in enumerate(normal_seq)
    ]
    assert detect_film_oscillations(normal_samples, "huehner_normal") == []

    # Transient multi-updateStage burst + FilmschleifenObjekt restore (2 jumps, 0 A-B-A)
    # as seen during HUEHNER slideRods must not false-positive.
    burst_seq = [8, 16, 10, 17, 8, 9, 10, 11]
    burst_samples = [
        {
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "tick": i,
            "sprites": [
                {
                    "channel": 82,
                    "member": 28573719,
                    "name": "huhn_3.0",
                    "member_type": 2,
                    "visible": True,
                    "film_frame": ff,
                }
            ],
        }
        for i, ff in enumerate(burst_seq)
    ]
    assert detect_film_oscillations(burst_samples, "huehner_sliderods") == []


def test_detect_sprite_dropouts() -> None:
    sp = {
        "channel": 42,
        "member": 1001,
        "name": "hen",
        "member_type": 1,
        "visible": True,
        "rect": [10, 20, 110, 120],
    }
    # Sprite blinks out for 1 tick twice while staying on the same score frame.
    samples = [
        {"movie": "M.DXR", "frame": 10, "sprites": [sp]},
        {"movie": "M.DXR", "frame": 10, "sprites": []},
        {"movie": "M.DXR", "frame": 10, "sprites": [sp]},
        {"movie": "M.DXR", "frame": 10, "sprites": []},
        {"movie": "M.DXR", "frame": 10, "sprites": [sp]},
    ]
    hits = detect_sprite_dropouts(samples, "dropout_test")
    assert len(hits) == 1
    assert hits[0].kind == "sprite_dropout"
    assert hits[0].details["dropouts"] == 2

    # Steady sprite has zero dropouts.
    steady = [{"movie": "M.DXR", "frame": 10, "sprites": [sp]} for _ in range(6)]
    assert detect_sprite_dropouts(steady, "steady") == []


def test_detect_pixel_flicker_and_text_caret_exclusion() -> None:
    w, h = 160, 120
    frame_a = _solid_rgba(w, h, (200, 180, 160))
    frame_b = _rect_rgba(w, h, (200, 180, 160), (0, 0, 40, 40), (20, 20, 240))
    ha, _, _ = tile_hashes_and_luma(frame_a, w, h)
    hb, _, _ = tile_hashes_and_luma(frame_b, w, h)

    tile_series = [ha, hb, ha, hb, ha, hb, ha, hb]
    samples = [
        {
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "text_pending": False,
            "sprites": [
                {
                    "channel": 78,
                    "member": 1,
                    "name": "huhn_1.1",
                    "visible": True,
                    "rect": [0, 0, 80, 80],
                }
            ],
        }
        for _ in tile_series
    ]
    hits = detect_pixel_flicker(tile_series, samples, w, h, "flicker_ctx")
    assert len(hits) == 1
    assert hits[0].kind == "pixel_flicker"
    assert "ch78:huhn_1.1" in hits[0].details["sprites"]

    # Text-entry caret blinking (text_pending=True) must not be flagged.
    text_samples = [dict(s, text_pending=True) for s in samples]
    assert detect_pixel_flicker(tile_series, text_samples, w, h, "text_ctx") == []


def test_detect_transition_flashes_catches_black_abdecker_and_ignores_smooth_wipe() -> None:
    w, h = 160, 120
    bright = _solid_rgba(w, h, (200, 180, 140))
    black = _solid_rgba(w, h, (0, 0, 0))
    # 1-tick black flash sandwiched between bright frames (exact HOF f40 bug).
    frames = [bright, bright, black, bright, bright]
    samples = [{"movie": "HOF.DXR", "frame": 40} for _ in frames]
    hits = detect_transition_flashes(frames, samples, w, h, "hof_exit")
    assert len(hits) == 1
    assert hits[0].kind == "transition_flash"
    assert hits[0].details["black_flash"] is True

    # Smooth progressive Edges-In wipe to black must not trigger.
    wipe_frames = [
        _rect_rgba(
            w,
            h,
            (0, 0, 0),
            (step * 12, step * 9, w - step * 12, h - step * 9),
            (200, 180, 140),
        )
        for step in range(7)
    ]
    wipe_samples = [{"movie": "HOF.DXR", "frame": 40} for _ in wipe_frames]
    assert detect_transition_flashes(wipe_frames, wipe_samples, w, h, "smooth_wipe") == []


def test_detect_revisit_leaks() -> None:
    leaking = [
        {
            "session": "s1",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 500,
            "heap_bytes": 10,
            "idle_count": 30,
        },
        {
            "session": "s1",
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "object_handles": 600,
            "heap_bytes": 12,
            "idle_count": 7,
        },
        {
            "session": "s1",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 650,
            "heap_bytes": 14,
            "idle_count": 37,
        },
        {
            "session": "s1",
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "object_handles": 700,
            "heap_bytes": 16,
            "idle_count": 7,
        },
        {
            "session": "s1",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 800,
            "heap_bytes": 18,
            "idle_count": 44,
        },
    ]
    hits = detect_revisit_leaks(leaking)
    kinds = {h.kind for h in hits}
    assert "idle_registry_leak" in kinds
    assert "object_handle_leak" in kinds

    # Consecutive snapshots in one continuous stay (no intervening movie) must not false-positive.
    same_stay = [
        {"session": "s1", "movie": "HOF.DXR", "frame": 20, "object_handles": 500, "idle_count": 30},
        {"session": "s1", "movie": "HOF.DXR", "frame": 20, "object_handles": 900, "idle_count": 30},
        {
            "session": "s1",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 1500,
            "idle_count": 30,
        },
    ]
    assert detect_revisit_leaks(same_stay) == []

    # Independent sessions must never be compared against each other.
    cross_session = [
        {"session": "s1", "movie": "HOF.DXR", "frame": 20, "object_handles": 500, "idle_count": 30},
        {"session": "s2", "movie": "HOF.DXR", "frame": 20, "object_handles": 900, "idle_count": 30},
        {
            "session": "s3",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 1500,
            "idle_count": 30,
        },
    ]
    assert detect_revisit_leaks(cross_session) == []

    clean = [
        {
            "session": "s1",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 500,
            "heap_bytes": 10,
            "idle_count": 30,
        },
        {
            "session": "s1",
            "movie": "HUEHNER.DXR",
            "frame": 10,
            "object_handles": 510,
            "heap_bytes": 10,
            "idle_count": 7,
        },
        {
            "session": "s1",
            "movie": "HOF.DXR",
            "frame": 20,
            "object_handles": 505,
            "heap_bytes": 10,
            "idle_count": 30,
        },
    ]
    assert detect_revisit_leaks(clean) == []


def test_audit_program_streams_expands_random_and_catches_missing(tmp_path: Path) -> None:
    program = tmp_path / "program.json"
    streams = tmp_path / "streams.json"
    model = tmp_path / "model.json"
    model.write_text(
        json.dumps(
            {
                "movies": [
                    {"name": "WINTERTO.DXR", "path": "DATA/WISSENSB/WINTERTO.DXR"},
                    {"name": "FANGEN.DXR", "path": "DATA/TAG6/FANGEN.DXR"},
                ]
            }
        ),
        encoding="utf-8",
    )
    streams.write_text(
        json.dumps(
            {
                "wissensb/sounds/ws_04_10": [0, 10],
                "wissensb/sounds/ws_04_11": [10, 10],
                "tag6/sounds_lf/lf_01_01": [20, 10],
                "tag6/sounds_lf/lf_01_02": [30, 10],
                "tag6/sounds_lf/lf_01_03": [40, 10],
            }
        ),
        encoding="utf-8",
    )
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "WINTERTO.DXR",
                        "member": 34,
                        "name": "exitframe",
                        "body": [
                            {
                                "line": 197,
                                "op": "call",
                                "value": [
                                    "call",
                                    "sound_playfile",
                                    [
                                        ["number", 4],
                                        [
                                            "binary",
                                            "&",
                                            ["string", "@:sounds:WS_04_"],
                                            ["call", "random", [["number", 10], ["number", 11]]],
                                        ],
                                    ],
                                ],
                            }
                        ],
                    },
                    {
                        "movie": "FANGEN.DXR",
                        "member": 33,
                        "name": "exitframe",
                        "body": [
                            {
                                "line": 302,
                                "op": "call",
                                "value": [
                                    "call",
                                    "sound_playfile",
                                    [
                                        ["number", 4],
                                        [
                                            "binary",
                                            "&",
                                            ["string", "@:SOUNDS_LF:LF_01_0"],
                                            ["call", "random", [["number", 5]]],
                                        ],
                                    ],
                                ],
                            }
                        ],
                    },
                ]
            }
        ),
        encoding="utf-8",
    )
    findings = audit_program_streams(
        program, streams, model, media_root="DATA", stream_paths=True
    )
    assert len(findings) == 1
    assert findings[0].kind == "missing_stream"
    assert findings[0].movie == "FANGEN.DXR"
    assert findings[0].details["missing"] == [
        "tag6/sounds_lf/lf_01_04",
        "tag6/sounds_lf/lf_01_05",
    ]


def test_audit_builtin_arities_catches_invalid_and_allows_valid_or_overridden(
    tmp_path: Path,
) -> None:
    program = tmp_path / "program.json"
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "PAINTBOX.DXR",
                        "member": 10,
                        "name": "mousedrag",
                        "body": [
                            # Valid 0-arg rollover, 3-arg add, 2-arg alert, 2-arg member.duplicate
                            {
                                "line": 10,
                                "op": "set",
                                "target": ["variable", "ch"],
                                "value": ["call", "rollover", []],
                            },
                            {
                                "line": 11,
                                "op": "call",
                                "value": [
                                    "call",
                                    "add",
                                    [["variable", "lst"], ["number", 1], ["number", 42]],
                                ],
                            },
                            {
                                "line": 12,
                                "op": "set",
                                "target": ["variable", "res"],
                                "value": ["call", "alert", [["variable", "x"], ["proplist", []]]],
                            },
                            {
                                "line": 13,
                                "op": "call",
                                "value": [
                                    "method",
                                    "duplicate",
                                    ["reference", "member", ["string", "HG"], None],
                                    [["number", 100]],
                                ],
                            },
                            # Invalid call arities (both statement and expression) + method arity
                            {
                                "line": 20,
                                "op": "set",
                                "target": ["variable", "bad1"],
                                "value": ["call", "rollover", [["number", 1], ["number", 2]]],
                            },
                            {
                                "line": 21,
                                "op": "call",
                                "value": [
                                    "call",
                                    "random",
                                    [["number", 1], ["number", 2], ["number", 3]],
                                ],
                            },
                            {
                                "line": 22,
                                "op": "call",
                                "value": [
                                    "method",
                                    "getat",
                                    ["variable", "lst"],
                                    [["number", 1], ["number", 2]],
                                ],
                            },
                            # Overridden by user handler `on marker` below -> ignored
                            {
                                "line": 23,
                                "op": "call",
                                "value": ["call", "marker", [["number", 1], ["number", 2]]],
                            },
                        ],
                    },
                    {
                        "movie": "PAINTBOX.DXR",
                        "member": 11,
                        "name": "marker",
                        "body": [],
                    },
                ]
            }
        ),
        encoding="utf-8",
    )
    findings = audit_builtin_arities(program)
    got = [
        (f.kind, f.severity, f.details["builtin"], f.details["argc"], f.details["line"])
        for f in findings
    ]
    assert got == [
        ("builtin_arity", "error", "rollover", 2, 20),
        ("builtin_arity", "error", "random", 3, 21),
        ("builtin_arity", "error", "getat", 3, 22),
    ]


def test_audit_system_properties_and_typed_members(tmp_path: Path) -> None:
    program = tmp_path / "program.json"
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "TEST.DXR",
                        "member": 5,
                        "name": "exitFrame",
                        "body": [
                            # Supported `the` properties and authoring-only allowlist -> clean
                            {
                                "line": 1,
                                "op": "set",
                                "target": ["variable", "a"],
                                "value": ["the", "labelList"],
                            },
                            {
                                "line": 2,
                                "op": "set",
                                "target": ["variable", "b"],
                                "value": ["the", "frameScript"],
                            },
                            {
                                "line": 3,
                                "op": "set",
                                "target": ["variable", "c"],
                                "value": ["the", "activeCastLib"],
                            },
                            # Unknown `the` property -> flagged
                            {
                                "line": 4,
                                "op": "set",
                                "target": ["variable", "d"],
                                "value": ["the", "bogusSystemProp"],
                            },
                            # Supported typed props & methods -> clean
                            {
                                "line": 5,
                                "op": "call",
                                "value": [
                                    "method",
                                    "playNext",
                                    ["call", "sound", [["number", 1]]],
                                    [],
                                ],
                            },
                            {
                                "line": 6,
                                "op": "set",
                                "target": ["variable", "e"],
                                "value": ["get", "drawRect", ["the", "stage"]],
                            },
                            # Unsupported typed property, unknown method, wrong arity -> flagged
                            {
                                "line": 10,
                                "op": "set",
                                "target": ["variable", "f"],
                                "value": ["get", "unknownProp", ["call", "sound", [["number", 1]]]],
                            },
                            {
                                "line": 11,
                                "op": "call",
                                "value": [
                                    "method",
                                    "bogusMethod",
                                    ["call", "window", [["string", "w"]]],
                                    [],
                                ],
                            },
                            {
                                "line": 12,
                                "op": "call",
                                "value": [
                                    "method",
                                    "play",
                                    ["call", "sound", [["number", 1]]],
                                    [["number", 1], ["number", 2]],
                                ],
                            },
                        ],
                    }
                ]
            }
        ),
        encoding="utf-8",
    )
    sys_hits = audit_system_properties(program)
    assert [(h.kind, h.details["property"], h.details["line"]) for h in sys_hits] == [
        ("unknown_system_property", "bogussystemprop", 4)
    ]

    typed_hits = audit_typed_members_and_methods(program)
    assert [
        (h.kind, h.details["receiver"], h.details["target"], h.details["line"])
        for h in typed_hits
    ] == [
        ("unknown_typed_member", "sound", ".unknownprop", 10),
        ("unknown_typed_member", "window", ".bogusmethod()", 11),
        ("unknown_typed_member", "sound", ".play(2)", 12),
    ]


def test_detect_rewind_reversions_catches_placeholder_collapse_and_ignores_distinct_scene() -> None:
    before = {
        "movie": "SCHIESSB.DXR",
        "frame": 824,
        "sprites": [
            {"channel": 100, "member": 501, "name": "ziel_1", "visible": True},
            {"channel": 101, "member": 502, "name": "ziel_2", "visible": True},
            {"channel": 102, "member": 503, "name": "ziel_3", "visible": True},
            {"channel": 103, "member": 504, "name": "ziel_4", "visible": True},
        ],
    }
    collapsed = {
        "movie": "SCHIESSB.DXR",
        "frame": 176,
        "sprites": [
            {"channel": 100, "member": 12, "name": "dumdum", "visible": True},
            {"channel": 101, "member": 12, "name": "dumdum", "visible": True},
            {"channel": 102, "member": 12, "name": "dumdum", "visible": True},
            {"channel": 103, "member": 12, "name": "dumdum", "visible": True},
        ],
    }
    hits = detect_rewind_reversions([before, collapsed], "help_click")
    assert len(hits) == 1
    assert hits[0].kind == "rewind_placeholder_reversion"
    assert hits[0].details["target_name"] == "dumdum"
    assert hits[0].details["reverted_count"] == 4

    # Normal scene jump to distinct members must not trigger.
    distinct = {
        "movie": "SCHIESSB.DXR",
        "frame": 176,
        "sprites": [
            {"channel": 100, "member": 601, "name": "other_1", "visible": True},
            {"channel": 101, "member": 602, "name": "other_2", "visible": True},
            {"channel": 102, "member": 603, "name": "other_3", "visible": True},
            {"channel": 103, "member": 604, "name": "other_4", "visible": True},
        ],
    }
    assert detect_rewind_reversions([before, distinct], "distinct_scene") == []


def test_audit_system_setters_member_image_and_profile_gating(tmp_path: Path) -> None:
    program = tmp_path / "program.json"
    model = tmp_path / "model.json"
    model.write_text(
        json.dumps(
            {
                "version": 1,
                "extendedD6": False,
                "fullEngine": False,
                "movies": [{"name": "TEST.DXR", "directorVersion": 600}],
            }
        ),
        encoding="utf-8",
    )
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "TEST.DXR",
                        "member": 2,
                        "name": "exitFrame",
                        "body": [
                            # Valid setter & member/image ops
                            {
                                "line": 1,
                                "op": "set",
                                "target": ["the", "timeoutList"],
                                "value": ["list", []],
                            },
                            {
                                "line": 2,
                                "op": "call",
                                "value": [
                                    "method",
                                    "floodFill",
                                    ["get", "image", ["call", "member", [["string", "bg"]]]],
                                    [["number", 1], ["number", 2], ["number", 0]],
                                ],
                            },
                            # Invalid setter -> flagged
                            {
                                "line": 5,
                                "op": "set",
                                "target": ["the", "mouseH"],
                                "value": ["number", 10],
                            },
                            # Unknown image method -> flagged
                            {
                                "line": 6,
                                "op": "call",
                                "value": [
                                    "method",
                                    "blurImage",
                                    ["get", "image", ["call", "member", [["string", "bg"]]]],
                                    [],
                                ],
                            },
                        ],
                    }
                ]
            }
        ),
        encoding="utf-8",
    )
    setter_hits = audit_system_property_setters(program)
    assert [(h.kind, h.details["property"], h.details["line"]) for h in setter_hits] == [
        ("unknown_system_setter", "mouseh", 5)
    ]

    typed_hits = audit_typed_members_and_methods(program)
    got_typed = [
        (h.details["receiver"], h.details["target"], h.details["line"]) for h in typed_hits
    ]
    assert got_typed == [("image", ".blurimage()", 6)]

    # On D6 (ver=600, fullEngine=False), `set the timeoutList` and `.image`/`.floodFill` mismatch!
    profile_hits = audit_profile_gating(program, model)
    feats = {(h.details["feature"], h.details["line"]) for h in profile_hits}
    assert ("set:the:timeoutlist", 1) in feats
    assert ("get:.image", 2) in feats
    assert ("method:.floodfill", 2) in feats


def test_audit_typed_setters_legacy_properties_and_sprite_rules(tmp_path: Path) -> None:
    program = tmp_path / "program.json"
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "M.DXR",
                        "member": 1,
                        "name": "startMovie",
                        "script_type": "MovieScript",
                        "properties": ["pCustomProp"],
                        "body": [
                            # Valid typed setters, legacy properties, color/image/member methods.
                            {
                                "line": 1,
                                "op": "set",
                                "target": ["get", "name", ["call", "window", [["string", "w"]]]],
                                "value": ["string", "popup"],
                            },
                            {
                                "line": 2,
                                "op": "set",
                                "target": ["property", "rtf", "member", ["number", 1]],
                                "value": ["string", "hi"],
                            },
                            {
                                "line": 3,
                                "op": "set",
                                "target": [
                                    "get",
                                    "pCustomProp",
                                    ["call", "sprite", [["number", 5]]],
                                ],
                                "value": ["number", 1],
                            },
                            {
                                "line": 4,
                                "op": "set",
                                "target": ["variable", "hx"],
                                "value": [
                                    "method",
                                    "hexString",
                                    ["call", "rgb", [["number", 1], ["number", 2], ["number", 3]]],
                                    [],
                                ],
                            },
                            {
                                "line": 5,
                                "op": "set",
                                "target": ["variable", "tr"],
                                "value": [
                                    "method",
                                    "trimWhiteSpace",
                                    ["get", "image", ["call", "member", [["number", 1]]]],
                                    [],
                                ],
                            },
                            {
                                "line": 6,
                                "op": "set",
                                "target": ["variable", "ln"],
                                "value": [
                                    "method",
                                    "locVToLinePos",
                                    ["call", "member", [["number", 1]]],
                                    [["number", 10]],
                                ],
                            },
                            # Invalid typed setter, legacy property, unknown sprite property.
                            {
                                "line": 20,
                                "op": "set",
                                "target": ["get", "bogus", ["call", "window", [["string", "w"]]]],
                                "value": ["number", 1],
                            },
                            {
                                "line": 21,
                                "op": "set",
                                "target": ["property", "bogusProp", "member", ["number", 1]],
                                "value": ["number", 1],
                            },
                            {
                                "line": 22,
                                "op": "set",
                                "target": ["variable", "bad"],
                                "value": [
                                    "get",
                                    "notASpriteProp",
                                    ["call", "sprite", [["number", 1]]],
                                ],
                            },
                        ],
                    },
                    # Shadowed MovieScript startMovie without pass in earlier handler -> skipped
                    {
                        "movie": "M.DXR",
                        "member": 2,
                        "name": "startMovie",
                        "script_type": "MovieScript",
                        "body": [
                            {
                                "line": 30,
                                "op": "set",
                                "target": [
                                    "get",
                                    "visibility",
                                    ["call", "sprite", [["number", 18]]],
                                ],
                                "value": ["number", 0],
                            }
                        ],
                    },
                    # Handler using Flash AVM1 bridge allows sprite.<avmProp> = ...
                    {
                        "movie": "M.DXR",
                        "member": 3,
                        "name": "loadHighscore",
                        "script_type": "MovieScript",
                        "body": [
                            {
                                "line": 40,
                                "op": "call",
                                "value": [
                                    "method",
                                    "newObject",
                                    ["call", "sprite", [["number", 2]]],
                                    [["string", "Array"]],
                                ],
                            },
                            {
                                "line": 41,
                                "op": "set",
                                "target": ["get", "hs_array", ["call", "sprite", [["number", 2]]]],
                                "value": ["variable", "arr"],
                            },
                        ],
                    },
                ]
            }
        ),
        encoding="utf-8",
    )
    hits = audit_typed_members_and_methods(program)
    got = [(h.details["receiver"], h.details["target"], h.details["line"]) for h in hits]
    assert got == [
        ("window", "set:.bogus", 20),
        ("member", "set:.bogusprop", 21),
        ("sprite", ".notaspriteprop", 22),
    ]


def test_audit_member_constructors_and_d85_profile_gating(tmp_path: Path) -> None:
    program = tmp_path / "program.json"
    model_d6 = tmp_path / "model_d6.json"
    model_d10 = tmp_path / "model_d10.json"
    model_d6.write_text(
        json.dumps(
            {
                "extendedD6": False,
                "fullEngine": False,
                "movies": [{"name": "A.DXR", "directorVersion": 600}],
            }
        ),
        encoding="utf-8",
    )
    model_d10.write_text(
        json.dumps(
            {
                "extendedD6": True,
                "fullEngine": False,
                "movies": [{"name": "A.DXR", "directorVersion": 1000}],
            }
        ),
        encoding="utf-8",
    )
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "A.DXR",
                        "member": 1,
                        "name": "build",
                        "body": [
                            {
                                "line": 1,
                                "op": "call",
                                "value": ["call", "new", [["symbol", "bitmap"]]],
                            },
                            {
                                "line": 2,
                                "op": "call",
                                "value": [
                                    "call",
                                    "new",
                                    [["symbol", "bitmap"], ["number", 1], ["number", 2]],
                                ],
                            },
                            {
                                "line": 3,
                                "op": "set",
                                "target": ["variable", "sd"],
                                "value": ["the", "systemDate"],
                            },
                            {
                                "line": 4,
                                "op": "set",
                                "target": ["variable", "hl"],
                                "value": ["get", "hyperlinks", ["call", "member", [["number", 1]]]],
                            },
                            {
                                "line": 5,
                                "op": "call",
                                "value": ["call", "vList_register", [["string", "k"]]],
                            },
                            {
                                "line": 6,
                                "op": "call",
                                "value": ["call", "printFrom", [["number", 1]]],
                            },
                        ],
                    }
                ]
            }
        ),
        encoding="utf-8",
    )
    # On D6, 1-arg new(#bitmap) lacks D10 and 3-arg new(#bitmap, 1, 2) has bad arity.
    d6_ctor = audit_member_constructors(program, model_d6)
    assert [(h.details["member_type"], h.details["line"]) for h in d6_ctor] == [
        ("bitmap", 1),
        ("bitmap", 2),
    ]
    # On D10, 1-arg new(#bitmap) is valid; only 3-arg new(#bitmap, 1, 2) fails.
    d10_ctor = audit_member_constructors(program, model_d10)
    assert [(h.details["member_type"], h.details["line"]) for h in d10_ctor] == [("bitmap", 2)]

    # On D10 (ver=1000, not D8.5), D8.5-only features must be flagged while D10 printFrom passes.
    d10_gate = audit_profile_gating(program, model_d10)
    d10_feats = {(h.details["feature"], h.details["line"]) for h in d10_gate}
    assert ("get:the:systemdate", 3) in d10_feats
    assert ("get:member.hyperlinks", 4) in d10_feats
    assert ("call:vlist_register", 5) in d10_feats
    assert ("call:printfrom", 6) not in d10_feats

    # On D6, D10-only printFrom is also flagged.
    d6_gate = audit_profile_gating(program, model_d6)
    assert ("call:printfrom", 6) in {(h.details["feature"], h.details["line"]) for h in d6_gate}


def test_audit_program_streams_relative_paths_and_dcr_stem_matching(tmp_path: Path) -> None:
    analysis = tmp_path / "analysis" / "dumps"
    analysis.mkdir(parents=True)
    (analysis / "plan.json").write_text(
        json.dumps({"dumps": [{"input": "DATA/SUB/GAME.DCR"}]}),
        encoding="utf-8",
    )
    program = tmp_path / "program.json"
    streams = tmp_path / "streams.json"
    model = tmp_path / "model.json"
    model.write_text(json.dumps({"movies": [{"name": "GAME.DXR"}]}), encoding="utf-8")
    streams.write_text(
        json.dumps({"sub/audio/ok": [0, 10], "global/sfx": [10, 10]}), encoding="utf-8"
    )
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "GAME.DXR",
                        "member": 1,
                        "name": "play",
                        "body": [
                            {
                                "line": 1,
                                "op": "call",
                                "value": [
                                    "call",
                                    "sound_playfile",
                                    [["number", 1], ["string", "audio/ok.wav"]],
                                ],
                            },
                            {
                                "line": 2,
                                "op": "call",
                                "value": [
                                    "call",
                                    "sound_playfile",
                                    [["number", 1], ["string", "/global\\sfx.swa"]],
                                ],
                            },
                            {
                                "line": 3,
                                "op": "call",
                                "value": [
                                    "call",
                                    "sound_playfile",
                                    [["number", 1], ["string", "audio/missing.wav"]],
                                ],
                            },
                        ],
                    }
                ]
            }
        ),
        encoding="utf-8",
    )
    hits = audit_program_streams(program, streams, model, media_root="DATA", stream_paths=True)
    assert len(hits) == 1
    assert hits[0].details["missing"] == ["sub/audio/missing"]


def test_detect_native_traces_filters_actionable_anomalies() -> None:
    stderr = "\n".join(
        [
            "unrelated log line",
            "NATIVE_TRACE PRINT_FROM 1 1",
            "NATIVE_TRACE LABEL_UNKNOWN foo",
            "NATIVE_TRACE LABEL_UNKNOWN foo",
            "NATIVE_TRACE BEHAVIOR_MEMBER_ABSENT 42",
            "NATIVE_TRACE VOID_PROPERTY_WRITE",
            "NATIVE_TRACE SOUND_PLAY_EMPTY",
        ]
    )
    hits = detect_native_traces(stderr, "route:intro", movie="MAIN.DXR", frame=10)
    got = [(h.kind, h.details["token"], h.details["count"]) for h in hits]
    assert got == [
        ("runtime_trace_anomaly", "LABEL_UNKNOWN", 2),
        ("runtime_trace_anomaly", "BEHAVIOR_MEMBER_ABSENT", 1),
        ("runtime_trace_anomaly", "VOID_PROPERTY_WRITE", 1),
        ("runtime_trace_anomaly", "SOUND_PLAY_EMPTY", 1),
    ]


def test_audit_dataflow_verify_runs_rust_verifier(tmp_path: Path) -> None:
    from director64.validate.scan import audit_dataflow_verify

    model = tmp_path / "model.json"
    program = tmp_path / "program.json"
    model.write_text(
        json.dumps(
            {
                "extendedD6": True,
                "fullEngine": False,
                "movies": [{"name": "A.DXR", "directorVersion": 850}],
            }
        ),
        encoding="utf-8",
    )
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "A.DXR",
                        "member": 3,
                        "cast": "Internal",
                        "script_type": "ScoreScript",
                        "name": "beginSprite",
                        "parameters": ["me"],
                        "properties": ["pColor"],
                        "line": 1,
                        "body": [
                            {
                                "line": 2,
                                "op": "set",
                                "target": ["variable", "pcolor"],
                                "value": [
                                    "call",
                                    "rgb",
                                    [["number", 1], ["number", 2], ["number", 3]],
                                ],
                            }
                        ],
                    },
                    {
                        "movie": "A.DXR",
                        "member": 3,
                        "cast": "Internal",
                        "script_type": "ScoreScript",
                        "name": "exitFrame",
                        "parameters": ["me"],
                        "properties": ["pColor"],
                        "line": 10,
                        "body": [
                            {
                                "line": 11,
                                "op": "set",
                                "target": ["get", "red", ["variable", "pcolor"]],
                                "value": ["number", 255],
                            },
                            {
                                "line": 12,
                                "op": "set",
                                "target": ["get", "bogusChannel", ["variable", "pcolor"]],
                                "value": ["number", 1],
                            },
                        ],
                    },
                ]
            }
        ),
        encoding="utf-8",
    )
    hits, obligations = audit_dataflow_verify(program, model)
    assert obligations is not None
    assert obligations["dataflow_resolved_sites"] >= 2
    assert [(h.kind, h.details["line"], h.details["via_dataflow"]) for h in hits] == [
        ("unknown_typed_setter", 12, True)
    ]


def test_detect_blank_stage_and_expanded_native_traces() -> None:
    from director64.validate.scan import detect_blank_stage

    w, h = 16, 16
    solid = bytes([0, 0, 0, 255] * (w * h))
    samples = [{"movie": "M.DXR", "frame": 5, "sprites": []} for _ in range(12)]
    hits = detect_blank_stage([solid] * 12, samples, w, h, "room:active")
    assert len(hits) == 1 and hits[0].kind == "blank_stage" and hits[0].severity == "error"

    # A visible sprite or non-uniform frame suppresses blank_stage.
    samples_with_sprite = [
        {"movie": "M.DXR", "frame": 5, "sprites": [{"channel": 1, "visible": True}]}
        for _ in range(12)
    ]
    assert detect_blank_stage([solid] * 12, samples_with_sprite, w, h, "room:active") == []

    stderr = "\n".join(
        [
            "NATIVE_TRACE MOVIE_MISSING GONE.DXR",
            "NATIVE_TRACE MISSING_SOUND intro.wav",
            "NATIVE_TRACE VOID_PROPERTY_READ bogusProp",
            "NATIVE_TRACE DATA_FILE_MISSING prefs.ini",
        ]
    )
    traces = detect_native_traces(stderr, "journey:boot", movie="START.DXR", frame=1)
    by_tok = {f.details["token"]: f.severity for f in traces}
    assert by_tok == {
        "MOVIE_MISSING": "error",
        "MISSING_SOUND": "error",
        "VOID_PROPERTY_READ": "warning",
        "DATA_FILE_MISSING": "warning",
    }


def test_audit_profile_gating_allows_d5_quicktimepresent(tmp_path: Path) -> None:
    model = tmp_path / "model.json"
    program = tmp_path / "program.json"
    model.write_text(
        json.dumps({"movies": [{"name": "INTRO.DXR", "directorVersion": 500}]}),
        encoding="utf-8",
    )
    program.write_text(
        json.dumps(
            {
                "handlers": [
                    {
                        "movie": "INTRO.DXR",
                        "member": 1,
                        "name": "startMovie",
                        "body": [
                            {
                                "line": 2,
                                "op": "set",
                                "target": ["variable", "ok"],
                                "value": ["the", "quicktimepresent"],
                            }
                        ],
                    }
                ]
            }
        ),
        encoding="utf-8",
    )
    assert audit_profile_gating(program, model) == []
