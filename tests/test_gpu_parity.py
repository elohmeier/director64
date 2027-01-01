"""Unit tests for the Layer-2 headless Mesa GLES3 vs CPU parity module."""

from __future__ import annotations

from director64.validate.gpu_parity import ParityMismatch, make_diff_rgb


def test_make_diff_rgb_highlights_mismatches_and_dims_matching_backdrop() -> None:
    w, h = 4, 2
    cpu = bytearray([100, 120, 140, 255] * (w * h))
    gpu = bytearray(cpu)
    # Introduce a 1-LSB rounding diff at pixel 0 (must stay dimmed) and a real diff at pixel 3.
    gpu[0] = 101
    gpu[3 * 4 + 0] = 200  # dr = 100
    gpu[3 * 4 + 1] = 120
    gpu[3 * 4 + 2] = 140

    diff = make_diff_rgb(bytes(cpu), bytes(gpu), w, h)
    assert len(diff) == w * h * 3
    # Matching / 1-LSB pixel is dimmed grayscale (< 80).
    assert diff[0] == diff[1] == diff[2] < 80
    # Real mismatch at pixel 3 is brightly highlighted in red/magenta.
    assert diff[3 * 3 + 0] == 255
    assert diff[3 * 3 + 1] == 0
    assert diff[3 * 3 + 2] >= 64


def test_parity_mismatch_serializes_cleanly() -> None:
    m = ParityMismatch(
        context="explore/HUEGEL.DXR:play_f0",
        movie="HUEGEL.DXR",
        frame=67,
        tick=11403,
        gpu_rendered=True,
        scene_mismatched=26,
        scene_max_diff=157,
        present_mismatched=26,
        present_max_diff=157,
        rect=[203, 484, 204, 536],
        first_xy=[203, 484],
        first_cpu="0xff1b5975",
        first_gpu="0xff216b8c",
        sprites=["ch15:grosserMuck"],
        artifacts={"diff": "/tmp/diff.png"},
    )
    d = m.to_dict()
    assert d["movie"] == "HUEGEL.DXR"
    assert d["scene_mismatched"] == 26
    assert d["sprites"] == ["ch15:grosserMuck"]


def test_reject_broken_playback_even_when_pixels_match():
    import pytest

    from director64.validate.gpu_parity import require_playback, sample_kind

    state = {"movie": "LOADER", "frame": 40, "script_errors": 7, "last_script_error": "XML"}
    with pytest.raises(RuntimeError, match="LOADER frame 40.*XML"):
        require_playback(state, "step")
    assert sample_kind({"gpu_rendered": True, "skipped_reason": "hold"}) == "skipped:hold"
    assert sample_kind({"gpu_rendered": False}) == "cpu_fallback"
    assert sample_kind({"gpu_rendered": True}) == "gpu"
