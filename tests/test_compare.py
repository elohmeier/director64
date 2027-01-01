"""Source-free checks of the original/port image comparison (director64 compare)."""

import numpy as np
import pytest

from director64.validate.compare import BLOCK, best_offset, closest, overlaps, panel, regions

H, W = 96, 128


def scene(t: int, *, sheet: bool = True, phase: int = 0) -> np.ndarray:
    """A background, a bar moving with time and a static white 'sheet'."""
    frame = np.zeros((H, W, 3), np.uint8)
    frame[:, :] = (30, 40, 50)
    x = (t * 6 + phase) % (W - 16)
    frame[10:20, x:x + 16] = (200, 120, 40)
    if sheet:
        frame[60:84, 90:110] = (255, 255, 255)
    return frame


def recording(count: int, shift: int = 0, **kwargs) -> np.ndarray:
    return np.stack([scene(t + shift, **kwargs) for t in range(count)])


def persistent(port: np.ndarray, original: np.ndarray, offset: int, reach: int) -> np.ndarray:
    counts = np.zeros((H // BLOCK, W // BLOCK), np.int32)
    frames = 0
    for i in range(len(port)):
        lo, hi = i + offset - reach, i + offset + reach + 1
        if lo < 0 or hi > len(original):
            continue
        difference, _ = closest(port[i], original[lo:hi])
        bad = difference > 48
        counts += bad.reshape(H // BLOCK, BLOCK, W // BLOCK, BLOCK).mean(axis=(1, 3)) > 0.5
        frames += 1
    return counts >= 0.8 * frames


def test_offset_is_recovered():
    original = recording(60)
    port = recording(50, shift=4)  # the port starts 4 frames into the original
    assert best_offset(port, original, range(50), range(-3, 10)) == 4


def test_phase_jitter_and_motion_are_not_differences():
    original = recording(60)
    port = recording(50, shift=4)
    # A one-frame lag inside the window must not be reported either.
    lagging = recording(50, shift=3)
    assert not persistent(port, original, 4, 2).any()
    assert not persistent(lagging, original, 4, 2).any()


def test_missing_static_content_is_one_region():
    original = recording(60)
    port = recording(50, shift=4, sheet=False)
    found = regions(persistent(port, original, 4, 2), minimum=4)
    assert len(found) == 1
    left, top, right, bottom, blocks = found[0]
    # The sheet spans 90..110 x 60..84; half-covered edge blocks do not count.
    assert 88 <= left <= 92 and top == 60 and 108 <= right <= 112 and bottom == 84
    assert blocks * BLOCK * BLOCK >= 16 * 24
    assert overlaps([95, 70, 100, 75], found[0]) and not overlaps([0, 0, 10, 10], found[0])


def test_panel_shapes():
    frame = scene(0)
    mask = np.zeros((H, W), bool)
    assert panel(frame, frame, mask, None).shape == (H, W * 3 + 12, 3)
    crop = panel(frame, frame, mask, (60, 40, 80, 60, 4))
    # A 20-pixel box with 40-pixel margins, clipped to the 96-pixel stage.
    assert crop.shape == (96, 3 * 100 + 12, 3)


def test_journey_becomes_the_same_timed_input():
    from director64.validate.compare import journey_replay, replay_commands

    record = {
        "commands": ["step 600 400 300 0", "step 12 120 80 0", "step 4 120 80 1",
                     "step 600 120 80 0", "text 60 ANNA", "step 12 50 60 0"],
        "states": [{"tick": 0}, {"tick": 600}, {"tick": 612}, {"tick": 616},
                   {"tick": 1216}, {"tick": 1216}, {"tick": 1228}],
        "checkpoints": [{"label": "name-entry", "state": 4}],
    }
    replay, commands = journey_replay("findus-ghosts-player-yard", record)
    actions = replay["actions"]
    assert [a["type"] for a in actions if a["type"] in ("button_down", "button_up")] == [
        "button_down", "button_up"]
    press = next(a for a in actions if a["type"] == "button_down")
    assert press["at_ms"] == round(612 * 1000 / 60)
    keys = [a for a in actions if a["type"] == "key"]
    assert "".join(a["key"] for a in keys) == "ANNA"
    # Typed just before the dialog's text arrives, in order.
    assert keys[-1]["at_ms"] < round(1216 * 1000 / 60)
    assert [a["at_ms"] for a in keys] == sorted(a["at_ms"] for a in keys)
    assert {"at_ms": round(1216 * 1000 / 60), "type": "checkpoint", "id": "name-entry"} in actions
    assert commands[:-1] == record["commands"]
    # The original's replay played on the port keeps the input timeline.
    replayed = replay_commands(replay)
    pressed = [c for c in replayed if c.startswith("step") and c.endswith(" 1")]
    assert sum(int(c.split()[1]) for c in pressed) == 4
    assert sum(int(c.split()[1]) for c in replayed if c.startswith("step")) == round(
        replay["duration_ms"] * 60 / 1000)


def test_each_segment_finds_its_own_offset():
    # Input resynchronizes the original: its lag differs before and after a click.
    original = recording(70)
    port = np.concatenate([recording(25, shift=4), recording(25, shift=33)])
    assert best_offset(port, original, range(25), range(-3, 12)) == 4
    assert best_offset(port, original, range(25, 50), range(-3, 12)) == 8


def test_dtw_align_recovers_pacing_slope_and_handles_pause():
    from director64.validate.compare import dtw_align

    # Original advances through the same scene with a 4-frame stall in the middle.
    base = [scene(t) for t in range(30)]
    original = np.stack(base[:12] + [base[12]] * 4 + base[12:])
    port = np.stack(base)
    aligned = dtw_align(port, original, list(range(len(port))), offset=0, band=10, fps=5.0)
    assert aligned["mean_cost"] < 1.0
    assert 0.9 <= aligned["pacing_ratio"] <= 1.3
    assert aligned["mapping"][25] >= 28


def test_motion_metrics_detects_frozen_port_vs_matching_motion():
    from director64.validate.compare import motion_metrics

    moving = recording(20)
    frozen = np.stack([scene(0)] * 20)
    pairs = [(i, i) for i in range(20)]
    ok = motion_metrics(moving, moving, pairs)
    assert ok["status"] == "ok"
    assert ok["original_motion_mean"] > 0.5

    bad = motion_metrics(frozen, moving, pairs)
    assert bad["port_motion_mean"] == 0.0
    assert bad["motion_ratio"] == 0.0


def test_compare_audio_matches_identical_tone_and_flags_silence_or_pitch(tmp_path):
    import wave

    from director64.validate.compare import compare_audio

    rate = 16000
    t = np.arange(rate * 2, dtype=np.float32) / rate
    # Modulated 440 Hz tone (active for 1s, silent for 1s).
    envelope = (t < 1.0).astype(np.float32)
    wave_440 = 0.25 * np.sin(2 * np.pi * 440 * t) * envelope
    wave_3500 = 0.25 * np.sin(2 * np.pi * 3500 * t) * envelope
    silence = np.zeros_like(t)

    def write_wav(path, mono):
        pcm = np.clip(mono * 32767.0, -32768, 32767).astype("<i2")
        stereo = np.stack([pcm, pcm], axis=1).reshape(-1)
        with wave.open(str(path), "wb") as handle:
            handle.setnchannels(2)
            handle.setsampwidth(2)
            handle.setframerate(rate)
            handle.writeframes(stereo.tobytes())

    orig_wav = tmp_path / "original.wav"
    port_same = tmp_path / "port_same.f32"
    port_silent = tmp_path / "port_silent.f32"
    port_high = tmp_path / "port_high.f32"
    write_wav(orig_wav, wave_440)
    np.stack([wave_440, wave_440], axis=1).astype("<f4").tofile(port_same)
    np.stack([silence, silence], axis=1).astype("<f4").tofile(port_silent)
    np.stack([wave_3500, wave_3500], axis=1).astype("<f4").tofile(port_high)

    same = compare_audio(orig_wav, port_same, port_rate=rate, port_channels=2)
    assert same["status"] == "matched"
    assert same["spectral_cosine"] > 0.99
    assert same["activity_iou"] > 0.9

    muted = compare_audio(orig_wav, port_silent, port_rate=rate, port_channels=2)
    assert muted["status"] == "silent-mismatch"

    shifted = compare_audio(orig_wav, port_high, port_rate=rate, port_channels=2)
    assert shifted["status"] == "diverged"
    assert shifted["spectral_cosine"] < 0.2


def test_compare_saves_and_text_region_classification():
    from director64.validate.compare import compare_saves, is_text_region

    assert compare_saves({"A.TXT": "11"}, {"a.txt": "11"})["status"] == "matched"
    diff = compare_saves({"A.TXT": "11", "B.TXT": "22"}, {"a.txt": "99", "c.txt": "33"})
    assert diff["status"] == "diverged"
    assert diff["differs"][0]["file"] == "A.TXT"
    assert diff["missing_in_port"] == ["B.TXT"]
    assert diff["extra_in_port"] == ["c.txt"]

    assert is_text_region([{"member_type": 3, "visible": True}])
    assert is_text_region(
        [{"member_type": 12, "visible": True}, {"member_type": 1, "visible": True}]
    )
    assert not is_text_region([{"member_type": 1, "visible": True}])


def test_journey_replay_rejects_relative_pad_and_supports_special_keys():
    from director64.validate.compare import journey_replay, replay_commands

    record = {
        "commands": [
            "pad 30 100 200 0",
            "pad 6 100 200 1",
            "key 36 13 1",
            "key 36 13 0",
            "key 18 49 1",
            "key 18 49 0",
            "step 30 100 200 0",
        ],
        "states": [
            {"tick": 0},
            {"tick": 30},
            {"tick": 36},
            {"tick": 36},
            {"tick": 36},
            {"tick": 36},
            {"tick": 36},
            {"tick": 66},
        ],
        "checkpoints": [{"label": "done", "state": 7}],
    }
    with pytest.raises(ValueError, match="pad sample"):
        journey_replay("pad-keys", record)
    record["commands"] = [c.replace("pad ", "step ") for c in record["commands"]]
    replay, _ = journey_replay("pointer-keys", record)
    keys = [a["key"] for a in replay["actions"] if a["type"] == "key"]
    assert keys == ["Return", "1"]
    cmds = replay_commands(replay)
    assert "key 36 13 1" in cmds and "key 18 49 1" in cmds


def test_journey_replay_rejects_partial_multi_launch_capture():
    from director64.validate.compare import journey_replay

    record = {
        "commands": ["step 60 10 20 0", "reboot", "step 60 30 40 0"],
        "states": [{"tick": 0}, {"tick": 60}, {"tick": 60}, {"tick": 120}],
        "checkpoints": [{"label": "first", "state": 1}, {"label": "after-reboot", "state": 3}],
    }
    with pytest.raises(ValueError, match="separate projector launches"):
        journey_replay("multi-launch", record)


def test_compare_audio_probe_activity_modes(tmp_path):
    import wave

    from director64.validate.compare import compare_audio

    rate = 16000
    t = np.arange(rate * 4, dtype=np.float32) / rate
    # Active for 0..2s, silent for 2..4s.
    tone = 0.25 * np.sin(2 * np.pi * 440 * t) * (t < 2.0).astype(np.float32)
    silence = np.zeros_like(t)

    def write_wav(path, mono):
        pcm = np.clip(mono * 32767.0, -32768, 32767).astype("<i2")
        stereo = np.stack([pcm, pcm], axis=1).reshape(-1)
        with wave.open(str(path), "wb") as handle:
            handle.setnchannels(2)
            handle.setsampwidth(2)
            handle.setframerate(rate)
            handle.writeframes(stereo.tobytes())

    orig_tone = tmp_path / "tone.wav"
    orig_silent = tmp_path / "silent.wav"
    write_wav(orig_tone, tone)
    write_wav(orig_silent, silence)

    # 2 fps -> 8 samples over 4 seconds: first 4 active, last 4 silent.
    matched_samples = [
        {"audio_active": i < 4, "sounds_started": 1 if i >= 0 else 0} for i in range(8)
    ]
    matched = compare_audio(
        orig_tone, None, port_samples=matched_samples, sample_fps=2.0
    )
    assert matched["status"] == "activity-matched"
    assert matched["source"] == "probe-channel-activity"
    assert matched["activity_iou"] >= 0.9

    # Delayed by 0.5s (1 sample) still aligns via lag search.
    lagged_samples = [{"audio_active": 1 <= i < 5, "sounds_started": 2} for i in range(8)]
    lagged = compare_audio(orig_tone, None, port_samples=lagged_samples, sample_fps=2.0)
    assert lagged["status"] == "activity-matched"
    assert lagged["activity_iou"] >= 0.9

    # Port silent while original has tone -> silent-mismatch.
    silent_samples = [{"audio_active": False, "sounds_started": 0} for _ in range(8)]
    missing = compare_audio(orig_tone, None, port_samples=silent_samples, sample_fps=2.0)
    assert missing["status"] == "silent-mismatch"

    # Both silent -> both-silent.
    both_quiet = compare_audio(orig_silent, None, port_samples=silent_samples, sample_fps=2.0)
    assert both_quiet["status"] == "both-silent"

    # Original WAV silent (e.g. muted Wine capture) while port plays audio -> original-silent.
    orig_muted = compare_audio(orig_silent, None, port_samples=matched_samples, sample_fps=2.0)
    assert orig_muted["status"] == "original-silent"

    # Disjoint activity (original 0..2s, port 2..4s) -> activity-diverged.
    disjoint_samples = [{"audio_active": i >= 6, "sounds_started": 1} for i in range(8)]
    diverged = compare_audio(orig_tone, None, port_samples=disjoint_samples, sample_fps=2.0)
    assert diverged["status"] == "activity-diverged"


def test_compare_saves_normalizes_paths_associated_and_untouched():
    from director64.validate.compare import _decode_probe_save_bytes, compare_saves

    # Folder-qualified Windows save matches bare port save name; __associated__ ignored.
    res = compare_saves(
        {
            "SCORE/pfScore.dat": "abc123",
            "__associated__/SCORE/PFSCORE.DAT": "resfork",
            "SPIEL/SCORE/generalSettings.dat": "init00",
        },
        {"pfscore.dat": "abc123"},
        initial_reference_saves={
            "SCORE/PFSCORE.DAT": "empty0",
            "__associated__/SCORE/PFSCORE.DAT": "resfork",
            "SPIEL/SCORE/generalSettings.dat": "init00",
        },
    )
    assert res["status"] == "matched"
    assert res["matched"] == ["SCORE/pfScore.dat"]
    assert res["missing_in_port"] == []
    assert res["extra_in_port"] == []
    assert res["unchanged_reference"] == ["SPIEL/SCORE/generalSettings.dat"]

    # When neither side wrote any save (only untouched CD placeholder existed), report no-saves.
    empty = compare_saves(
        {"SCORE/PFSCORE.DAT": "e3b0"},
        {},
        initial_reference_saves={"SCORE/PFSCORE.DAT": "e3b0"},
    )
    assert empty["status"] == "no-saves"
    assert empty["unchanged_reference"] == ["SCORE/PFSCORE.DAT"]

    # Reverse of d64_json_quote preserves ASCII, NUL, cp1252 high bytes, and Latin-1 umlauts.
    decoded = _decode_probe_save_bytes("A\x00\u20ac\x81ä\xff")
    assert decoded == b"A\x00\x80\x81\xe4\xff"


def test_wine_snapshot_saves_matches_globs_digits_and_aliases(tmp_path):
    from director64.validate.reference_runner import snapshot_saves

    orig = tmp_path / "Original"
    (orig / "SCORE").mkdir(parents=True)
    (orig / "SCORE" / "pfScore.dat").write_bytes(b"score")
    (orig / "SCORE" / "001.sav").write_bytes(b"slot1")
    (orig / "SCORE" / "abc.sav").write_bytes(b"not-digits")
    (orig / "USER.USR").write_bytes(b"usr")
    (orig / "data.cst").write_bytes(b"cst")
    (orig / "__associated__" / "SCORE").mkdir(parents=True)
    (orig / "__associated__" / "SCORE" / "pfScore.dat").write_bytes(b"resfork")

    extra = tmp_path / "ProgramData"
    (extra / "terzio" / "advent").mkdir(parents=True)
    (extra / "terzio" / "advent" / "Adventskalender.usr").write_bytes(b"pref")
    win = tmp_path / "windows"
    (win / "system32").mkdir(parents=True)
    (win / "LOEWE_3.INI").write_bytes(b"ini")
    (win / "system32" / "LOEWE_3.INI").write_bytes(b"nested-ignored")

    found = snapshot_saves(
        orig,
        ["pfscore.dat", "###.sav", "*.usr", "data.cxt|data.cst", "Loewe_3.ini"],
        extra_roots=[("ProgramData", extra)],
        shallow_roots=[("windows", win)],
    )
    assert set(found) == {
        "SCORE/pfScore.dat",
        "SCORE/001.sav",
        "USER.USR",
        "data.cst",
        "ProgramData/terzio/advent/Adventskalender.usr",
        "windows/LOEWE_3.INI",
    }


def test_prerequisites_accepts_optional_wizard(tmp_path):
    import hashlib

    from director64.validate.reference import prerequisites

    exe = tmp_path / "QT32.EXE"
    exe.write_bytes(b"MZ-fake")
    digest = hashlib.sha256(b"MZ-fake").hexdigest()
    parsed = prerequisites(
        tmp_path,
        [
            {
                "path": "QT32.EXE",
                "sha256": digest,
                "arguments": [],
                "wizard": {"busy_windows": ["Installing Files", "=Setup"]},
            }
        ],
    )
    assert parsed == [
        {
            "path": "QT32.EXE",
            "arguments": [],
            "wizard": {"busy_windows": ["Installing Files", "=Setup"], "key": "Return"},
        }
    ]


def test_frame_match_never_synthesizes_missing_or_duplicate_objects():
    original = np.zeros((2, 600, 800, 3), dtype=np.uint8)
    original[0, 100:164, 100:164] = 255
    original[1, 200:264, 200:264] = 255
    for frame in (np.zeros_like(original[0]), original.max(axis=0)):
        diff, _ = closest(frame, original)
        assert np.count_nonzero(diff) == 4096
    assert not closest(original[1], original)[0].any()


def test_repeat_visits_and_interaction_anchors():
    from director64.validate.compare import anchored_window, visits

    parts, keys = visits([{"movie": m, "index": i} for i, m in enumerate("AABA")])
    assert list(parts.values()) == [[0, 1], [2], [3]]
    assert keys[-1] == ("A", 2)
    assert anchored_window(4, 20, 3, [5, 10], 2, 4, 30) == (4, 7)
    assert anchored_window(6, 3, 10, [5, 10], 2, 9, 30) == (9, 12)


def test_event_windows_include_score_and_media_edges():
    from director64.validate.compare import event_windows

    states = [{"movie": "A", "frame": 1 + i, "index": i} for i in range(12)]
    states[4]["frame"] = 1
    states[6]["video_playing"] = True
    states[9]["movie"] = "B"
    events, windows = event_windows(states, [2], 4)
    assert events[2] == ["input"] and events[4] == ["rewind"]
    assert events[6] == events[7] == ["video_playing"]
    assert events[9] == ["movie"] and {1, 2, 3, 10} <= windows


def test_stalled_reference_requires_sustained_inactivity_and_port_progress():
    from director64.validate.compare import check_reference_progress

    meta = {"checkpoints": [
        {"id": name, "at_ms": ms, "sha256": "same"}
        for name, ms in zip(("first", "middle", "last"), (1000, 8000, 15000), strict=True)
    ]}
    actions = [{"type": "button_down", "at_ms": ms} for ms in (1200, 8200)]
    samples = [{"movie": "one" if i < 10 else "two", "index": i} for i in range(16)]
    original = np.zeros((16, 20, 20), dtype=np.float32)
    original[3, :2, :2] = 255  # pointer
    port = original.copy()
    port[10:] = 160

    def check():
        check_reference_progress(meta, {"actions": actions}, 1, original, port, samples)

    with pytest.raises(ValueError, match="stalled reference.*first"):
        check()
    original[5] = 200  # returned to the hub between identical screenshots
    check()
    original[5] = 0
    actions.pop()
    check()
    actions.append({"type": "key", "at_ms": 8200})
    port[:] = 0
    check()


@pytest.mark.parametrize("fps", [5, 30])
@pytest.mark.parametrize("cue", ["reference", "port", "shifted", "identical"])
def test_short_input_response_survives_alignment(tmp_path, monkeypatch, fps, cue):
    import json
    from types import SimpleNamespace

    from director64.validate import assess, compare, ref_audit

    n = 6 * fps
    start = 2 * fps
    samples = [dict(movie="TEST", tick=i * 60 // fps, index=i, frame=i + 1, sprites=[])
               for i in range(n)]
    replay = dict(duration_ms=6000, actions=[dict(type="button_down", at_ms=2000)])
    (tmp_path / "replay.json").write_text(json.dumps(replay))
    port = np.zeros((n, H, W, 3), np.uint8)
    for i in range(n):
        port[i] = [i // 2, i % 2, i // 2]
    ref = port.copy()
    if cue != "port":
        ref[start:start + fps, 32:52, 48:72] = 255
    if cue != "reference":
        j = start + (cue == "shifted")
        port[j:j + fps, 32:52, 48:72] = 255

    monkeypatch.setattr(compare, "port_frames", lambda *a, **kw: (port, samples))
    monkeypatch.setattr(compare, "original_frames", lambda *a: ref)
    monkeypatch.setattr(compare, "recording_rate", lambda *a: fps)
    report = compare.compare(
        SimpleNamespace(slug="test", source={"id": "test"}), tmp_path, tmp_path / "out",
        fps=fps, window=1.5, tolerance=48, persist=.8, start=0, timeout=60,
        commands=["step 360 0 0 0"], dense=fps == 30,
    )
    movie = report["movies"][0]
    response = movie["input_response"]
    verdict = assess.classify_comparison(report)["bucket"]
    if cue in ("shifted", "identical"):
        assert response["fraction"] == 0
        assert verdict == "pass"
    else:
        assert verdict == "unconfirmed-wine-divergence"
        assert response["by_direction"][cue] == response["fraction"] > .02
        assert response["rect"] == [48, 32, 72, 52]
        assert (tmp_path / "out" / response["image"]).is_file()
        assert ref_audit.classify_movie_result(movie)["verdict"] == "warn"
        if fps == 5 and cue == "reference":
            assert response["skipped_reference"] > 0
            assert movie["burst_diff_fraction"] == 0


def test_response_needs_sustained_non_text_difference_and_reference_coverage():
    from director64.validate.compare import input_response

    port = np.zeros((12, H, W, 3), np.uint8)
    ref = port.copy()
    samples = [dict(sprites=[]) for _ in port]

    def response():
        return input_response(port, ref, samples, [(i, i) for i in range(len(port))],
                              [4, 10], 0, 5, 48, 3)

    ref[4, 32:52, 48:72] = 255
    assert response()["fraction"] == 0
    ref[4:8, 32:52, 48:72] = 255
    for sample in samples:
        sample["sprites"] = [dict(member_type=3, rect=[48, 32, 72, 52])]
    assert response()["fraction"] == 0
    ref = ref[:10]
    assert response()["unobserved"] == [10, 11]


def test_static_scene_preserves_input_timing_when_offsets_tie():
    frames = np.zeros((40, H, W, 3), np.uint8)
    assert best_offset(frames, frames, range(40), range(-20, 20)) == 0
    assert best_offset(frames, frames, range(40), range(-20, 20), preferred=4) == 4
