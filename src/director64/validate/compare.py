"""Compare the port's rendering, pacing, motion, audio, and saves with the
original Windows Director projector (under Wine or a dedicated Lima Windows VM).

One timed input replay drives both: the original capture (`director64
reference`, or an existing capture directory) and the port (the fast web probe,
or an optional real Chromium capture for true font/audio fidelity). Because the
original runs in real time and clocks start at different moments, the
comparison:

1. samples both at FPS and finds the best global and per-movie alignment
   (either per-movie linear offset or banded Dynamic Time Warping),
2. compares each port frame against one intact frame from its anchored time window,
   separating text-sprite regions from non-text compositing regressions,
3. measures temporal motion-energy correlation (catching frozen animations and
   missing video overlays),
4. measures DTW pacing slope/drift (catching speed/timer divergences),
5. compares lossless `original.wav` against port PCM audio when available
   (activity IoU, RMS ratio, envelope correlation, 8-band spectral similarity),
6. compares save-file hashes when both sides record them.

    uv run --locked director64 compare --game findus-ghosts \\
      --original build/findus-ghosts/<source>/reference/<capture> --start 60
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import re
import subprocess
import wave
from bisect import bisect_right
from collections import deque
from datetime import UTC, datetime
from fractions import Fraction
from pathlib import Path

import numpy as np

from ..web import probe_path
from .fuzz import Probe, ProbeFailure
from .visual import read_png, write_png

BLOCK = 4  # Persistence is judged per 4x4 block, ignoring isolated pixels.
MIN_FRAMES = 10  # Fewer sampled frames of a movie give no verdict.
# Director cast member types rendered as text/controls: 3=field, 7=button, 12=rich text.
TEXT_MEMBER_TYPES: frozenset[int] = frozenset({3, 7, 12})


def ticks_at(ms: float) -> int:
    return round(ms * 60 / 1000)


def run_original(
    game, replay: Path, *, backend: str = "wine", windows_version: str | None = None
) -> Path:
    """A fresh original capture of REPLAY; returns its capture directory."""
    cmd = [
        "uv",
        "run",
        "--locked",
        "director64",
        "reference",
        "--game",
        game.slug,
        "--source",
        game.source["id"],
        "--backend",
        backend,
        "--replay",
        str(replay),
    ]
    if windows_version:
        cmd += ["--windows-version", windows_version]
    completed = subprocess.run(cmd, capture_output=True, text=True, check=False, cwd=game.root)
    lines = completed.stdout.strip().splitlines()
    if completed.returncode or not lines or not lines[-1].endswith("capture.json"):
        raise ValueError("original capture failed:\n" + completed.stdout + completed.stderr)
    return Path(lines[-1]).parent


def original_frames(
    capture: Path, fps: float, width: int, height: int, scratch: Path
) -> np.ndarray:
    """The original recording at FPS as (frames, height, width, 3) RGB."""
    raw = scratch / "original.rgb"
    subprocess.run(
        [
            "ffmpeg",
            "-v",
            "error",
            "-y",
            "-i",
            str(capture / "original.mkv"),
            "-vf",
            f"fps={fps},scale={width}:{height}:flags=neighbor",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            str(raw),
        ],
        check=True,
    )
    frames = np.memmap(raw, dtype=np.uint8, mode="r")
    return frames.reshape(-1, height, width, 3)


STEP = re.compile(r"(?:step|pad) (\d+) (-?\d+) (-?\d+) ([01])\Z")
KEY_CMD = re.compile(r"key (\d+) (\d+) ([01])\Z")
# Macintosh virtual key codes of typed letters (runtime/session/keyboard.inc).
LETTERS = (
    0,
    11,
    8,
    2,
    14,
    3,
    5,
    4,
    34,
    38,
    40,
    37,
    46,
    45,
    31,
    35,
    12,
    15,
    1,
    17,
    32,
    9,
    13,
    7,
    16,
    6,
)
# Macintosh virtual key codes for digits 0-9.
DIGITS = (29, 18, 19, 20, 21, 23, 22, 26, 28, 25)
# Special key names accepted by reference_runner.read_replay -> (mac_code, ascii_char).
SPECIAL_KEYS: dict[str, tuple[int, int]] = {
    "Return": (36, 13),
    "Escape": (53, 27),
    "space": (49, 32),
    "Tab": (48, 9),
    "BackSpace": (51, 8),
    "Left": (123, 28),
    "Right": (124, 29),
    "Up": (126, 30),
    "Down": (125, 31),
}
SPECIAL_BY_CODE: dict[int, str] = {code: name for name, (code, _) in SPECIAL_KEYS.items()}


def replay_commands(replay: dict) -> list[str]:
    """A timed original-projector replay as probe commands."""
    commands, x, y, down, tick = [], 0, 0, 0, 0
    for action in replay["actions"]:
        due = ticks_at(action["at_ms"])
        if due > tick:
            commands.append(f"step {due - tick} {x} {y} {down}")
            tick = due
        if action["type"] == "pointer":
            x, y = action["x"], action["y"]
        elif action["type"] in ("button_down", "button_up") and action["button"] == "left":
            down = int(action["type"] == "button_down")
        elif action["type"] == "key":
            key = action["key"]
            if key in SPECIAL_KEYS:
                code, char = SPECIAL_KEYS[key]
                commands += [f"key {code} {char} 1", f"key {code} {char} 0"]
            elif len(key) == 1 and key.isascii() and key.isalpha():
                code = LETTERS[ord(key.upper()) - ord("A")]
                commands += [f"key {code} {ord(key)} 1", f"key {code} {ord(key)} 0"]
            elif len(key) == 1 and key.isascii() and key.isdigit():
                code = DIGITS[ord(key) - ord("0")]
                commands += [f"key {code} {ord(key)} 1", f"key {code} {ord(key)} 0"]
            else:
                raise ValueError(f"the comparison cannot replay key {key!r} yet")
    end = ticks_at(replay["duration_ms"])
    if end > tick:
        commands.append(f"step {end - tick} {x} {y} {down}")
    return commands


def journey_replay(name: str, record: dict) -> tuple[dict, list[str]]:
    """A port journey's recorded probe commands and the same input as a timed
    original-projector replay. Text entry, which the TV's dialog delivers to
    the field at once, becomes letters typed just before that moment.

    One projector replay covers a single launch and absolute pointer input.
    """
    if "reboot" in record["commands"]:
        raise ValueError("a reboot requires separate projector launches with preserved saves")
    if any(c.startswith("pad ") for c in record["commands"]):
        raise ValueError("a pad sample cannot be replayed as an absolute projector click")
    actions, x, y, down, tick = [], None, None, 0, 0
    for command in record["commands"]:
        step = STEP.match(command)
        if step:
            ticks, nx, ny, ndown = (int(v) for v in step.groups())
            at = round(tick * 1000 / 60)
            if (nx, ny) != (x, y):
                actions.append({"at_ms": at, "type": "pointer", "x": nx, "y": ny})
                x, y = nx, ny
            if ndown != down:
                kind = "button_down" if ndown else "button_up"
                actions.append({"at_ms": at, "type": kind, "button": "left"})
                down = ndown
            tick += ticks
        elif command.startswith("text "):
            text = command.split(" ", 2)[2]
            if not text.isascii() or not text.isalnum():
                raise ValueError(f"cannot type {text!r} into the original")
            at = round(tick * 1000 / 60)
            for i, character in enumerate(text):
                actions.append(
                    {
                        "at_ms": max(0, at - 150 * (len(text) - i)),
                        "type": "key",
                        "key": character,
                    }
                )
        elif KEY_CMD.match(command):
            code, char, pressed = (int(v) for v in KEY_CMD.match(command).groups())
            if pressed:
                at = round(tick * 1000 / 60)
                if code in SPECIAL_BY_CODE:
                    actions.append({"at_ms": at, "type": "key", "key": SPECIAL_BY_CODE[code]})
                elif 32 < char < 127 and chr(char).isalnum():
                    actions.append({"at_ms": at, "type": "key", "key": chr(char)})
                else:
                    raise ValueError(f"journey key has no original equivalent: {command}")
        else:
            raise ValueError(f"journey command has no original equivalent: {command}")
    states = record["states"]
    max_at_ms = round(tick * 1000 / 60)
    for checkpoint in record["checkpoints"]:
        at = round(states[checkpoint["state"]]["tick"] * 1000 / 60)
        if at <= max_at_ms:
            actions.append({"at_ms": at, "type": "checkpoint", "id": checkpoint["label"]})
    if not any(a["type"] == "checkpoint" for a in actions):
        actions.append({"at_ms": max_at_ms, "type": "checkpoint", "id": "end"})
    actions.sort(key=lambda a: a["at_ms"])
    duration = max_at_ms + 1000
    if duration > 600_000:
        raise ValueError("the journey exceeds the original runner's ten-minute limit")
    replay = {
        "schema_version": 1,
        "id": re.sub(r"[^A-Za-z0-9_-]", "-", name)[:48],
        "clock": "host_monotonic_ms",
        "duration_ms": duration,
        "actions": actions,
    }
    return replay, [*record["commands"], f"step 60 {x or 0} {y or 0} 0"]


_JSON_HIGH_TO_BYTE: dict[int, int] = {
    codepoint: 128 + idx
    for idx, codepoint in enumerate(
        (
            0x20AC,
            0x81,
            0x201A,
            0x192,
            0x201E,
            0x2026,
            0x2020,
            0x2021,
            0x2C6,
            0x2030,
            0x160,
            0x2039,
            0x152,
            0x8D,
            0x17D,
            0x8F,
            0x90,
            0x2018,
            0x2019,
            0x201C,
            0x201D,
            0x2022,
            0x2013,
            0x2014,
            0x2DC,
            0x2122,
            0x161,
            0x203A,
            0x153,
            0x9D,
            0x17E,
            0x178,
        )
    )
}


def _decode_probe_save_bytes(text: str) -> bytes:
    """Reverse runtime/session/json_text.h d64_json_quote back to raw save bytes."""
    out = bytearray()
    for ch in text:
        cp = ord(ch)
        if cp < 256:
            out.append(cp)
        elif cp in _JSON_HIGH_TO_BYTE:
            out.append(_JSON_HIGH_TO_BYTE[cp])
        else:
            out.extend(ch.encode("utf-8"))
    return bytes(out)


def _probe_save_hashes(state: dict) -> dict[str, str] | None:
    """Hash raw save contents from a probe state reply, or None if unobserved."""
    saves = state.get("saves")
    if not isinstance(saves, dict):
        return None
    return {
        str(name): hashlib.sha256(_decode_probe_save_bytes(str(content))).hexdigest()
        for name, content in saves.items()
    }


def mapped_frames(directory, samples, stage):
    """Bound heap usage for dense comparisons. Only a single frame is copied at once."""
    if not samples:
        raise ValueError("no port frames captured")
    frames = np.memmap(
        directory / "frames.rgb",
        dtype=np.uint8,
        mode="w+",
        shape=(len(samples), stage[1], stage[0], 3),
    )
    for index, sample in enumerate(samples):
        path = directory / f"{sample['index']:05}.rgba"
        frame = np.fromfile(path, dtype=np.uint8).reshape(stage[1], stage[0], 4)
        frames[index] = frame[:, :, :3]
        path.unlink()
    return frames


def port_frames(
    game, commands: list[str], duration_ms: int, fps: float, scratch: Path, timeout: float,
    *, translate_keys: bool = True,
) -> tuple[np.ndarray, list[dict]]:
    """Run COMMANDS in the web probe, capturing the stage every 1/FPS s. Steps
    are split at sample ticks; a split step is the same input."""
    frames_dir = scratch / "port"
    frames_dir.mkdir()
    env = os.environ | {"DIRECTOR64_PROBE_CAPTURE": str(frames_dir), "DIRECTOR64_PROBE_STRICT": "1"}
    probe = Probe(
        probe_path(game),
        game.data["port"]["entry_movie"],
        scratch / "probe.stderr",
        env,
        timeout=timeout,
    )
    try:
        state = probe.receive(timeout=300)
    except BaseException:
        probe.kill()
        raise
    pending = deque(commands)
    tick, samples = 0, []
    prev_sounds = int(state.get("sounds", 0))
    count = int(duration_ms * fps / 1000)
    try:
        # Consume the final fraction of a sample interval for save and exit
        # checks without scoring an image beyond the recording.
        for index in range(count + 1):
            target = ticks_at(duration_ms if index == count else index * 1000 / fps)
            while pending:
                step = STEP.match(pending[0])
                if not step:
                    cmd = pending.popleft()
                    key_m = KEY_CMD.match(cmd)
                    state = probe.send(cmd)
                    if key_m and translate_keys:
                        _code, ch, pressed = (int(v) for v in key_m.groups())
                        if pressed:
                            editable = [
                                sp
                                for sp in state.get("sprites", ())
                                if sp.get("editable") and sp.get("visible", True)
                            ]
                            if editable:
                                sp = editable[0]
                                cur_text = str(sp.get("text", ""))
                                if ch == 8:
                                    new_text = cur_text[:-1]
                                elif 32 <= ch < 127:
                                    new_text = cur_text + chr(ch)
                                else:
                                    new_text = cur_text
                                if new_text != cur_text:
                                    state = probe.send(f"text {sp['id']} {new_text}")
                    continue
                ticks, x, y, down = (int(v) for v in step.groups())
                verb = pending[0].split(" ", 1)[0]
                if tick + ticks <= target:
                    pending.popleft()
                elif tick < target:
                    pending[0] = f"{verb} {tick + ticks - target} {x} {y} {down}"
                    ticks = target - tick
                else:
                    break
                state = probe.send(f"{verb} {ticks} {x} {y} {down}", ticks)
                tick += ticks
            if tick < target or (index == count and pending):
                raise ValueError("command stream and capture duration disagree")
            if index == count:
                if state.get("quit") or state.get("script_errors"):
                    raise ValueError(state.get("last_script_error") or "unexpected port exit")
                break
            state = probe.send(f"capture {index:05}.rgba")
            if state.get("quit") or state.get("script_errors"):
                raise ValueError(state.get("last_script_error") or "unexpected port exit")
            sprites = probe.send("sprites").get("sprites", [])
            channel_busy = state.get("channel_busy")
            channel_volumes = state.get("channel_volumes")
            has_audio_obs = isinstance(channel_busy, list) and isinstance(channel_volumes, list)
            sounds_started = int(state.get("sounds", prev_sounds))
            active_channels = (
                [
                    ch
                    for ch, (busy, vol) in enumerate(
                        zip(channel_busy, channel_volumes, strict=False)
                    )
                    if busy and int(vol) > 0
                ]
                if has_audio_obs
                else []
            )
            video_playing = any(
                float(sp.get("video_rate", 0.0) or 0.0) != 0.0 for sp in state.get("sprites", ())
            )
            sound_triggered = sounds_started > prev_sounds
            prev_sounds = sounds_started
            sample_entry: dict = {
                "index": index,
                "tick": tick,
                "movie": state.get("movie"),
                "frame": state.get("frame"),
                "sprites": sprites,
            }
            if has_audio_obs or "sounds" in state:
                sample_entry["audio_active"] = bool(
                    active_channels or sound_triggered or video_playing
                )
                sample_entry["video_playing"] = video_playing
                sample_entry["active_channels"] = active_channels
                sample_entry["sounds_started"] = sounds_started
            samples.append(sample_entry)
        final_saves = _probe_save_hashes(state)
        if samples and final_saves is not None:
            samples[-1]["save_hashes"] = final_saves
    finally:
        outcome = probe.close()
    if outcome is not None and outcome.kind != "ok":
        raise RuntimeError(outcome.error or outcome.kind)
    stage = state["stage"]
    frames = mapped_frames(frames_dir, samples, stage)
    return frames, samples


def browser_port_frames(
    game,
    commands: list[str],
    duration_ms: float,
    fps: float,
    frames_dir: Path,
    timeout: float,
    *,
    record_audio: bool = False,
    translate_keys: bool = True,
) -> tuple[np.ndarray, list[dict], Path | None, dict]:
    """Sample real-browser Chromium frames (actual browser fonts + optional WebAudio PCM)."""
    site = game.dist / "web"
    if not (site / "validation.js").is_file():
        raise ValueError(
            f"web player lacks validation hooks; rebuild with `director64 web --game {game.slug}`"
        )
    script = game.root / "tools/validation/browser_replay.mjs"
    job_path = frames_dir / "browser-job.json"
    out_json = frames_dir / "browser-samples.json"
    audio_out = frames_dir / "browser-audio.f32" if record_audio else None
    job_path.write_text(
        json.dumps(
            {
                "commands": commands,
                "duration_ms": duration_ms,
                "fps": fps,
                "frames_dir": str(frames_dir),
                "output_json": str(out_json),
                "record_audio": record_audio,
                "translate_keys": translate_keys,
                "end_tick": ticks_at(duration_ms),
                "targets": [ticks_at(i * 1000 / fps) for i in range(int(duration_ms * fps / 1000))],
                "audio_out": str(audio_out) if audio_out else None,
                "seed": 42,
            }
        ),
        encoding="utf-8",
    )
    run_timeout = max(timeout, duration_ms / 1000.0 + 180.0) if record_audio else timeout
    completed = subprocess.run(
        ["node", str(script), str(site), str(job_path)],
        capture_output=True,
        text=True,
        timeout=run_timeout,
        check=False,
    )
    if completed.returncode != 0 or not out_json.is_file():
        detail = (completed.stderr or completed.stdout or "").strip()
        raise RuntimeError(f"browser replay failed (exit {completed.returncode}): {detail[:400]}")
    meta = json.loads(out_json.read_text(encoding="utf-8"))
    stage = meta["stage"]
    samples = meta["samples"]
    if not samples:
        raise RuntimeError("browser replay produced no frames")
    final_saves = _probe_save_hashes({"saves": meta.get("final_saves")})
    if final_saves is not None:
        samples[-1]["save_hashes"] = final_saves
    frames = mapped_frames(frames_dir, samples, stage)
    audio_path = Path(meta["audio_path"]) if meta.get("audio_path") else None
    if audio_path is not None and not (audio_path.is_file() and audio_path.stat().st_size > 0):
        audio_path = None
    audio_meta = {
        "rate": int(meta.get("audio_rate", 44100)),
        "channels": int(meta.get("audio_channels", 2)),
    }
    return frames, samples, audio_path, audio_meta


def load_browser_capture(capture_dir: Path) -> tuple[np.ndarray, list[dict], Path | None, dict]:
    """Load real-browser Chromium frames and optional PCM audio from a `visual` capture."""
    meta = json.loads((capture_dir / "capture.json").read_text(encoding="utf-8"))
    width, height = meta["stage"]
    images: list[np.ndarray] = []
    samples: list[dict] = []
    audio_path: Path | None = None
    audio_meta: dict = {}
    index = 0
    for cp in meta.get("checkpoints", []):
        movie = cp.get("state", {}).get("movie") or cp.get("label", "browser")
        frame_no = cp.get("state", {}).get("frame", 0)
        tick = cp.get("state", {}).get("tick", 0)
        for frame in cp.get("frames", []):
            if frame.get("rgba"):
                raw = (capture_dir / frame["rgba"]).read_bytes()
                rgb = np.frombuffer(raw, dtype=np.uint8).reshape(height, width, 4)[:, :, :3].copy()
            elif frame.get("png"):
                w, h, rgba_bytes = read_png(capture_dir / frame["png"])
                rgb = np.frombuffer(rgba_bytes, dtype=np.uint8).reshape(h, w, 4)[:, :, :3].copy()
            else:
                continue
            images.append(rgb)
            samples.append(
                {
                    "index": index,
                    "tick": tick,
                    "movie": movie,
                    "frame": frame_no,
                    "checkpoint": cp.get("label"),
                    "sprites": [],
                }
            )
            index += 1
        if audio_path is None and isinstance(cp.get("audio"), dict) and cp["audio"].get("pcm"):
            candidate = capture_dir / cp["audio"]["pcm"]
            if candidate.is_file():
                audio_path = candidate
                audio_meta = cp["audio"]
    if not images:
        raise ValueError(f"browser capture contains no frames: {capture_dir}")
    for cp in reversed(meta.get("checkpoints", [])):
        if isinstance(cp.get("state"), dict):
            final_saves = _probe_save_hashes(cp["state"])
            if final_saves is not None:
                samples[-1]["save_hashes"] = final_saves
            break
    return np.stack(images), samples, audio_path, audio_meta


def small(frames: np.ndarray) -> np.ndarray:
    """8x8-block grey means for fast offset and DTW alignment."""
    n, h, w, _ = frames.shape
    bh, bw = h // 8, w // 8
    out = np.empty((n, bh, bw), dtype=np.float32)
    h8, w8 = bh * 8, bw * 8
    for i in range(n):
        f = frames[i, :h8, :w8]
        out[i] = f.reshape(bh, 8, bw, 8, 3).mean(axis=(1, 3, 4), dtype=np.float32)
    return out


def best_offset(
    port: np.ndarray,
    original: np.ndarray,
    indices: range | list[int],
    search: range,
    *,
    preferred: int = 0,
    p_small: np.ndarray | None = None,
    o_small: np.ndarray | None = None,
) -> int:
    """Frames to add to a port index to reach its original counterpart: the
    offset whose single frames match best (a window would tie neighbours)."""
    p = p_small if p_small is not None else small(port)
    o = o_small if o_small is not None else small(original)
    indices = list(indices)
    best, score = 0, float("inf")
    for offset in search:
        errors = []
        for i in indices[::2]:
            if not 0 <= i + offset < len(o):
                continue
            errors.append(np.abs(o[i + offset] - p[i]).mean())
        if len(errors) < max(2, len(indices) // 8):
            continue
        # A static background can tie across the entire search range. Taking
        # the earliest match would move the input window away from the cue.
        error = float(np.median(errors))
        if (error, abs(offset - preferred)) < (score, abs(best - preferred)):
            best, score = offset, error
    if score == float("inf"):
        raise ValueError("the recordings do not overlap; lengthen the replay or --search")
    return best


def dtw_align(
    port: np.ndarray,
    original: np.ndarray,
    indices: list[int],
    offset: int,
    *,
    band: int = 25,
    fps: float = 5.0,
    p_small: np.ndarray | None = None,
    o_small: np.ndarray | None = None,
) -> dict:
    """Banded Dynamic Time Warping over 8x8 frame descriptors.

    Returns per-port-index aligned original frame indices, pacing slope
    (`d_orig / d_port`, where 1.0 is real-time lock), mean drift from linear
    pacing in seconds, and mean descriptor cost along the optimal warp path.
    """
    if not indices:
        return {
            "mapping": {},
            "pacing_ratio": 1.0,
            "mean_drift_s": 0.0,
            "mean_cost": 0.0,
        }
    p_all = p_small if p_small is not None else small(port)
    o_all = o_small if o_small is not None else small(original)
    p_seq = p_all[indices].reshape(len(indices), -1)
    n_p = len(indices)
    n_o = len(o_all)
    if n_o == 0:
        raise ValueError("original recording has zero frames")

    j_lo_global = max(0, min(indices) + offset - band)
    j_hi_global = min(n_o - 1, max(indices) + offset + band)
    if j_lo_global > j_hi_global:
        j_lo_global, j_hi_global = 0, n_o - 1
    o_slice = o_all[j_lo_global : j_hi_global + 1].reshape(j_hi_global - j_lo_global + 1, -1)
    m = len(o_slice)

    # Pairwise L1 mean error matrix (n_p x m), restricted outside the Sakoe-Chiba band.
    inf = 1e12
    dp = np.full((n_p, m), inf, dtype=np.float64)
    back = np.zeros((n_p, m), dtype=np.int8)  # 0: diag, 1: up (repeat orig), 2: left (skip orig)

    for i in range(n_p):
        center = indices[i] + offset - j_lo_global
        c_lo = max(0, center - band)
        c_hi = min(m - 1, center + band)
        if c_lo > c_hi:
            c_lo, c_hi = 0, m - 1
        diffs = np.abs(o_slice[c_lo : c_hi + 1] - p_seq[i]).mean(axis=1)
        if i == 0:
            dp[0, c_lo : c_hi + 1] = diffs
            continue
        for j in range(c_lo, c_hi + 1):
            cost = float(diffs[j - c_lo])
            best_prev = dp[i - 1, j]
            step = 1
            if j > 0 and dp[i - 1, j - 1] < best_prev:
                best_prev = dp[i - 1, j - 1]
                step = 0
            if j > 0 and dp[i, j - 1] < best_prev:
                best_prev = dp[i, j - 1]
                step = 2
            dp[i, j] = cost + best_prev
            back[i, j] = step

    # Backtrack from the best valid terminal column for the final port frame.
    j = int(np.argmin(dp[n_p - 1]))
    i = n_p - 1
    aligned = [0] * n_p
    path_costs: list[float] = []
    while True:
        aligned[i] = j_lo_global + j
        path_costs.append(float(np.abs(o_slice[j] - p_seq[i]).mean()))
        if i == 0:
            break
        step = int(back[i, j])
        if step == 0 and j > 0:
            i -= 1
            j -= 1
        elif step == 1:
            i -= 1
        elif step == 2 and j > 0:
            j -= 1
        else:
            i -= 1

    mapping = {indices[k]: aligned[k] for k in range(n_p)}
    xs = np.array(indices, dtype=np.float64)
    ys = np.array(aligned, dtype=np.float64)
    if len(xs) >= 2 and np.var(xs) > 0:
        slope = float(np.cov(xs, ys, bias=True)[0, 1] / np.var(xs))
        intercept = float(ys.mean() - slope * xs.mean())
        drift_frames = float(np.abs(ys - (slope * xs + intercept)).mean())
    else:
        slope = 1.0
        drift_frames = 0.0
    return {
        "mapping": mapping,
        "pacing_ratio": round(slope, 4),
        "mean_drift_s": round(drift_frames / max(fps, 1e-6), 4),
        "mean_cost": round(float(np.mean(path_costs)), 3),
    }


def motion_metrics(
    port: np.ndarray,
    original: np.ndarray,
    aligned_pairs: list[tuple[int, int]],
) -> dict:
    """Compare temporal frame-difference energy over aligned frame pairs.

    Detects frozen animations, dropped particle/rain updates, and missing video
    overlays that closest-frame pixel matching can silently excuse.
    """
    valid = [(p, o) for p, o in aligned_pairs if 0 <= p < len(port) and 0 <= o < len(original)]
    if len(valid) < 3:
        return {
            "status": "too-few-frames",
            "port_motion_mean": 0.0,
            "original_motion_mean": 0.0,
            "motion_ratio": 1.0,
            "motion_correlation": None,
        }
    p_energy = np.array(
        [
            float(
                np.abs(
                    port[valid[k][0]].astype(np.int16) - port[valid[k - 1][0]].astype(np.int16)
                ).mean()
            )
            for k in range(1, len(valid))
        ]
    )
    o_energy = np.array(
        [
            float(
                np.abs(
                    original[valid[k][1]].astype(np.int16)
                    - original[valid[k - 1][1]].astype(np.int16)
                ).mean()
            )
            for k in range(1, len(valid))
        ]
    )
    p_mean = float(p_energy.mean())
    o_mean = float(o_energy.mean())
    ratio = p_mean / o_mean if o_mean > 0.05 else (1.0 if p_mean <= 0.05 else float("inf"))
    corr: float | None = None
    if p_energy.std() > 1e-6 and o_energy.std() > 1e-6:
        corr = round(float(np.corrcoef(p_energy, o_energy)[0, 1]), 4)
    if o_mean > 1.5 and p_mean < 0.2:
        status = "frozen-port"
    elif o_mean > 3.0 and ratio < 0.25:
        status = "missing-motion"
    elif p_mean > 3.0 and o_mean < 0.2:
        status = "excess-port-motion"
    else:
        status = "ok"
    return {
        "status": status,
        "port_motion_mean": round(p_mean, 4),
        "original_motion_mean": round(o_mean, 4),
        "motion_ratio": round(ratio, 4) if math.isfinite(ratio) else None,
        "motion_correlation": corr,
    }


def load_audio_mono(
    path: Path, *, pcm_rate: int = 44100, pcm_channels: int = 2
) -> tuple[np.ndarray, int]:
    """Load a 16-bit WAV file or raw float32 interleaved PCM file as mono float32."""
    if path.suffix.lower() == ".wav":
        with wave.open(str(path), "rb") as wav:
            rate = wav.getframerate()
            channels = wav.getnchannels()
            width = wav.getsampwidth()
            frames = wav.readframes(wav.getnframes())
        if width != 2:
            raise ValueError(f"unsupported WAV sample width: {width * 8} bits")
        samples = np.frombuffer(frames, dtype="<i2").astype(np.float32) / 32768.0
        if channels > 1:
            samples = samples.reshape(-1, channels).mean(axis=1)
        return samples, rate
    raw = path.read_bytes()
    if len(raw) % (4 * pcm_channels):
        raise ValueError("truncated float32 PCM audio")
    samples = np.frombuffer(raw, dtype="<f4")
    if pcm_channels > 1:
        samples = samples.reshape(-1, pcm_channels).mean(axis=1)
    return samples.astype(np.float32, copy=False), pcm_rate


def _octave_spectrum(samples: np.ndarray, rate: int) -> np.ndarray:
    """Normalized 8-band octave spectral energy vector using vectorized FFT."""
    size = 512
    if len(samples) < size:
        return np.zeros(8, dtype=np.float64)
    window = np.hanning(size)
    count = min(64, max(1, len(samples) // size))
    starts = np.linspace(0, len(samples) - size, count, dtype=np.int64)
    freqs = np.fft.rfftfreq(size, d=1.0 / rate)
    edges = np.array([125, 250, 500, 1000, 2000, 4000, 8000, rate / 2 + 1], dtype=np.float64)
    band_idx = np.searchsorted(edges, freqs[1:], side="right")
    band_idx = np.clip(band_idx, 0, 7)
    energy = np.zeros(8, dtype=np.float64)
    for start in starts:
        spec = np.abs(np.fft.rfft(samples[start : start + size] * window)) ** 2
        np.add.at(energy, band_idx, spec[1:])
    total = float(energy.sum())
    return energy / total if total > 0 else energy


def _rms_envelope(samples: np.ndarray, rate: int, bin_s: float = 0.05) -> np.ndarray:
    step = max(1, int(round(rate * bin_s)))
    trimmed = len(samples) // step * step
    if trimmed == 0:
        return np.zeros(0, dtype=np.float64)
    blocks = samples[:trimmed].reshape(-1, step)
    return np.sqrt(np.mean(blocks.astype(np.float64) ** 2, axis=1))


def _compare_audio_probe_activity(
    orig: np.ndarray,
    orig_rate: int,
    orig_rms: float,
    port_samples: list[dict],
    sample_fps: float,
    *,
    offset_s: float = 0.0,
    audible_threshold: float = 0.005,
) -> dict:
    """Compare original WAV audible envelope against Node probe sound-channel activity."""
    p_act = np.array([bool(s.get("audio_active", False)) for s in port_samples], dtype=bool)
    if offset_s >= 0:
        o_start = min(len(orig), int(round(offset_s * orig_rate)))
        p_start = 0
    else:
        o_start = 0
        p_start = min(len(p_act), int(round(-offset_s * sample_fps)))
    orig_aligned = orig[o_start:]
    p_aligned = p_act[p_start:]
    o_env = _rms_envelope(orig_aligned, orig_rate, bin_s=1.0 / sample_fps)
    n_bins = min(len(o_env), len(p_aligned))
    sounds_started = max((int(s.get("sounds_started", 0)) for s in port_samples), default=0)
    if n_bins < 2:
        return {
            "status": "too-short",
            "source": "probe-channel-activity",
            "shared_duration_s": round(n_bins / sample_fps, 3),
            "original_rms": round(orig_rms, 6),
            "sounds_started": sounds_started,
        }
    o_act = o_env[:n_bins] >= audible_threshold
    p_trim = p_aligned[:n_bins]
    max_lag = min(int(round(1.5 * sample_fps)), max(0, n_bins // 4))
    best_iou = -1.0
    best_lag = 0
    best_missing = 0
    best_extra = 0
    for lag in range(-max_lag, max_lag + 1):
        if lag >= 0:
            a, b = p_trim[: n_bins - lag], o_act[lag:]
        else:
            a, b = p_trim[-lag:], o_act[: n_bins + lag]
        if len(a) < 2:
            continue
        union = int(np.logical_or(a, b).sum())
        inter = int(np.logical_and(a, b).sum())
        iou = (inter / union) if union else 1.0
        if iou > best_iou + 1e-9 or (abs(iou - best_iou) <= 1e-9 and abs(lag) < abs(best_lag)):
            best_iou = iou
            best_lag = lag
            best_missing = int(np.logical_and(b, ~a).sum())
            best_extra = int(np.logical_and(a, ~b).sum())

    orig_audible_s = int(o_act.sum()) / sample_fps
    port_audible_s = int(p_trim.sum()) / sample_fps
    orig_has_audio = orig_audible_s >= 0.5
    port_has_audio = port_audible_s >= 0.5
    if not orig_has_audio and not port_has_audio:
        status = "both-silent"
    elif orig_has_audio and not port_has_audio:
        status = "silent-mismatch"
    elif not orig_has_audio and port_has_audio:
        status = "original-silent" if orig_rms < 1e-4 else "extra-port-audio"
    elif best_iou < 0.4:
        status = "activity-diverged"
    else:
        status = "activity-matched"
    return {
        "status": status,
        "source": "probe-channel-activity",
        "shared_duration_s": round(n_bins / sample_fps, 3),
        "original_rms": round(orig_rms, 6),
        "original_audible_s": round(orig_audible_s, 3),
        "port_audible_s": round(port_audible_s, 3),
        "missing_in_port_s": round(best_missing / sample_fps, 3),
        "extra_in_port_s": round(best_extra / sample_fps, 3),
        "activity_iou": round(max(0.0, best_iou), 4),
        "best_lag_s": round(best_lag / sample_fps, 3),
        "sounds_started": sounds_started,
    }


def compare_audio(
    original_wav: Path,
    port_audio: Path | None,
    *,
    offset_s: float = 0.0,
    port_rate: int = 44100,
    port_channels: int = 2,
    audible_threshold: float = 0.005,
    port_samples: list[dict] | None = None,
    sample_fps: float | None = None,
) -> dict:
    """Compare original WAV audio against port PCM/WAV audio or probe channel activity."""
    if not original_wav.is_file():
        return {"status": "missing-original-audio"}
    orig, orig_rate = load_audio_mono(original_wav)
    orig_rms = float(np.sqrt(np.mean(orig.astype(np.float64) ** 2))) if len(orig) else 0.0
    if port_audio is None or not port_audio.is_file():
        if (
            port_samples
            and sample_fps
            and sample_fps > 0
            and any("audio_active" in s for s in port_samples)
        ):
            return _compare_audio_probe_activity(
                orig,
                orig_rate,
                orig_rms,
                port_samples,
                sample_fps,
                offset_s=offset_s,
                audible_threshold=audible_threshold,
            )
        return {
            "status": "unobserved",
            "original_duration_s": round(len(orig) / max(orig_rate, 1), 3),
            "original_rms": round(orig_rms, 6),
            "note": "port audio unavailable (use --port-audio or --browser-capture)",
        }
    port, p_rate = load_audio_mono(port_audio, pcm_rate=port_rate, pcm_channels=port_channels)
    port_rms = float(np.sqrt(np.mean(port.astype(np.float64) ** 2))) if len(port) else 0.0

    # Shift original segment by offset_s so envelopes overlap on the same timeline.
    if offset_s >= 0:
        o_start = min(len(orig), int(round(offset_s * orig_rate)))
        p_start = 0
    else:
        o_start = 0
        p_start = min(len(port), int(round(-offset_s * p_rate)))
    orig_aligned = orig[o_start:]
    port_aligned = port[p_start:]
    shared_s = min(len(orig_aligned) / max(orig_rate, 1), len(port_aligned) / max(p_rate, 1))
    orig_aligned = orig_aligned[: int(round(shared_s * orig_rate))]
    port_aligned = port_aligned[: int(round(shared_s * p_rate))]

    o_env = _rms_envelope(orig_aligned, orig_rate)
    p_env = _rms_envelope(port_aligned, p_rate)
    n_bins = min(len(o_env), len(p_env))
    o_env, p_env = o_env[:n_bins], p_env[:n_bins]

    # Search +/- 0.5 s (10 bins at 50 ms) for peak envelope alignment.
    best_corr: float | None = None
    best_iou = 0.0
    max_lag = min(10, max(0, n_bins // 4))
    for lag in range(-max_lag, max_lag + 1):
        if lag >= 0:
            a, b = p_env[: n_bins - lag], o_env[lag:]
        else:
            a, b = p_env[-lag:], o_env[: n_bins + lag]
        if len(a) < 2:
            continue
        act_a = a >= audible_threshold
        act_b = b >= audible_threshold
        union = int(np.logical_or(act_a, act_b).sum())
        inter = int(np.logical_and(act_a, act_b).sum())
        iou = (inter / union) if union else 1.0
        best_iou = max(best_iou, iou)
        if a.std() > 1e-6 and b.std() > 1e-6:
            c = float(np.corrcoef(a, b)[0, 1])
            if best_corr is None or c > best_corr:
                best_corr = c

    o_spec = _octave_spectrum(orig_aligned, orig_rate)
    p_spec = _octave_spectrum(port_aligned, p_rate)
    denom = float(np.linalg.norm(o_spec) * np.linalg.norm(p_spec))
    spectral_cosine = (
        float(np.dot(o_spec, p_spec) / denom)
        if denom > 0
        else (1.0 if orig_rms < audible_threshold and port_rms < audible_threshold else 0.0)
    )

    orig_audible = orig_rms >= audible_threshold
    port_audible = port_rms >= audible_threshold
    if orig_audible != port_audible:
        status = "silent-mismatch"
    elif not orig_audible and not port_audible:
        status = "both-silent"
    elif spectral_cosine < 0.7 or best_iou < 0.4:
        status = "diverged"
    else:
        status = "matched"

    return {
        "status": status,
        "source": "pcm-wav",
        "shared_duration_s": round(shared_s, 3),
        "original_rms": round(orig_rms, 6),
        "port_rms": round(port_rms, 6),
        "rms_ratio": round(port_rms / orig_rms, 4) if orig_rms > 1e-6 else None,
        "activity_iou": round(best_iou, 4),
        "envelope_correlation": round(best_corr, 4) if best_corr is not None else None,
        "spectral_cosine": round(spectral_cosine, 4),
    }


def _norm_save_path(name: str) -> str:
    return name.replace("\\", "/").lstrip("./").lower()


def _is_associated_save(name: str) -> bool:
    return _norm_save_path(name).startswith("__associated__/")


def compare_saves(
    reference_saves: dict[str, str],
    port_saves: dict[str, str] | None,
    *,
    initial_reference_saves: dict[str, str] | None = None,
) -> dict:
    """Compare final save-file SHA-256 digests between original and port."""
    filtered_ref = {k: v for k, v in reference_saves.items() if not _is_associated_save(k)}
    if port_saves is None:
        return {
            "status": "unobserved",
            "reference_files": sorted(filtered_ref),
        }
    ref_norm = {_norm_save_path(k): (k, v) for k, v in filtered_ref.items()}
    port_norm = {_norm_save_path(k): (k, v) for k, v in port_saves.items()}
    init_norm = (
        {
            _norm_save_path(k): v
            for k, v in initial_reference_saves.items()
            if not _is_associated_save(k)
        }
        if initial_reference_saves
        else {}
    )

    pairs: list[tuple[str, str]] = []
    unmatched_ref = set(ref_norm)
    unmatched_port = set(port_norm)
    for key in sorted(unmatched_ref & unmatched_port):
        pairs.append((key, key))
        unmatched_ref.remove(key)
        unmatched_port.remove(key)

    # Match folder-qualified Windows paths (e.g. "SCORE/pfScore.dat") against bare
    # port save names ("pfscore.dat") whenever the basename is unique on both sides.
    ref_by_base: dict[str, list[str]] = {}
    for rk in sorted(unmatched_ref):
        ref_by_base.setdefault(Path(rk).name, []).append(rk)
    port_by_base: dict[str, list[str]] = {}
    for pk in sorted(unmatched_port):
        port_by_base.setdefault(Path(pk).name, []).append(pk)
    for base in sorted(set(ref_by_base) & set(port_by_base)):
        if len(ref_by_base[base]) == 1 and len(port_by_base[base]) == 1:
            rk, pk = ref_by_base[base][0], port_by_base[base][0]
            pairs.append((rk, pk))
            unmatched_ref.remove(rk)
            unmatched_port.remove(pk)

    matched, differs, missing_in_port, extra_in_port, unchanged_reference = [], [], [], [], []
    for rk, pk in sorted(pairs):
        r_name, r_hash = ref_norm[rk]
        _p_name, p_hash = port_norm[pk]
        if r_hash == p_hash:
            matched.append(r_name)
        else:
            differs.append(
                {
                    "file": r_name,
                    "original_sha256": r_hash,
                    "port_sha256": p_hash,
                }
            )
    for rk in sorted(unmatched_ref):
        r_name, r_hash = ref_norm[rk]
        if init_norm.get(rk) == r_hash:
            unchanged_reference.append(r_name)
        else:
            missing_in_port.append(r_name)
    for pk in sorted(unmatched_port):
        extra_in_port.append(port_norm[pk][0])

    if differs or missing_in_port or extra_in_port:
        status = "diverged"
    elif matched:
        status = "matched"
    else:
        status = "no-saves"
    return {
        "status": status,
        "matched": matched,
        "differs": differs,
        "missing_in_port": missing_in_port,
        "extra_in_port": extra_in_port,
        "unchanged_reference": unchanged_reference,
    }


def closest(port: np.ndarray, candidates: np.ndarray) -> tuple[np.ndarray, int]:
    """Select one intact frame. Pixel-wise minima can erase a moving object."""
    if not len(candidates):
        raise ValueError("empty reference window")
    best_diff = None
    best_idx = 0
    best_mean = float("inf")
    for idx in range(len(candidates)):
        cand = candidates[idx]
        # Exact uint8 absolute difference per channel: max(a, b) - min(a, b).
        delta = np.maximum(cand, port)
        delta -= np.minimum(cand, port)
        ch_max = delta.max(axis=2)
        mean = float(ch_max.mean())
        if mean < best_mean:
            best_mean = mean
            best_idx = idx
            best_diff = ch_max
    return best_diff, best_idx


def regions(mask: np.ndarray, minimum: int) -> list[tuple[int, int, int, int, int]]:
    """Connected block components: (left, top, right, bottom, blocks) in pixels."""
    seen = np.zeros_like(mask)
    found = []
    for by, bx in zip(*np.nonzero(mask), strict=True):
        if seen[by, bx]:
            continue
        queue, blocks = deque([(by, bx)]), 0
        seen[by, bx] = True
        left, top, right, bottom = bx, by, bx, by
        while queue:
            cy, cx = queue.popleft()
            blocks += 1
            left, top = min(left, cx), min(top, cy)
            right, bottom = max(right, cx), max(bottom, cy)
            for ny, nx in ((cy + 1, cx), (cy - 1, cx), (cy, cx + 1), (cy, cx - 1)):
                if (
                    0 <= ny < mask.shape[0]
                    and 0 <= nx < mask.shape[1]
                    and mask[ny, nx]
                    and not seen[ny, nx]
                ):
                    seen[ny, nx] = True
                    queue.append((ny, nx))
        if blocks >= minimum:
            found.append(
                (
                    int(left) * BLOCK,
                    int(top) * BLOCK,
                    (int(right) + 1) * BLOCK,
                    (int(bottom) + 1) * BLOCK,
                    blocks,
                )
            )
    return sorted(found, key=lambda region: -region[4])


def overlaps(rect: list[int], region: tuple) -> bool:
    return (
        rect[0] < region[2] and rect[2] > region[0] and rect[1] < region[3] and rect[3] > region[1]
    )


def is_text_region(sprites: list[dict]) -> bool:
    """Whether a difference region is attributable to a top-most text/field/button sprite."""
    visible = [s for s in sprites if s.get("visible", True)]
    if not visible:
        return False
    return visible[0].get("member_type") in TEXT_MEMBER_TYPES


def rgba(image: np.ndarray) -> bytes:
    alpha = np.full(image.shape[:2] + (1,), 255, np.uint8)
    return np.concatenate([image, alpha], axis=2).tobytes()


def panel(
    port: np.ndarray, original: np.ndarray, persistent: np.ndarray, box: tuple | None
) -> np.ndarray:
    """port | closest original | persistent difference (red), box outlined."""
    heat = (original // 3).astype(np.uint8)
    heat[persistent] = (255, 40, 40)
    images = [port.copy(), original.copy(), heat]
    if box:
        x0, y0, x1, y1 = (int(v) for v in box[:4])
        for image in images:
            for edge in (
                image[y0:y1, x0 : min(x0 + 2, x1)],
                image[y0:y1, max(x1 - 2, x0) : x1],
                image[y0 : min(y0 + 2, y1), x0:x1],
                image[max(y1 - 2, y0) : y1, x0:x1],
            ):
                edge[...] = (255, 255, 0)
        images = [image[max(0, y0 - 40) : y1 + 40, max(0, x0 - 40) : x1 + 40] for image in images]
    gap = np.zeros((images[0].shape[0], 6, 3), np.uint8)
    return np.concatenate([images[0], gap, images[1], gap, images[2]], axis=1)


def _capture_environment(capture: Path) -> tuple[str, bool, dict]:
    provenance_path = capture / "provenance.json"
    capture_meta_path = capture / "capture.json"
    provenance = (
        json.loads(provenance_path.read_text(encoding="utf-8")) if provenance_path.is_file() else {}
    )
    capture_meta = (
        json.loads(capture_meta_path.read_text(encoding="utf-8"))
        if capture_meta_path.is_file()
        else {}
    )
    runner_name = provenance.get("runner", {}).get("name", "wine-xvfb")
    native_windows = runner_name == "lima-windows"
    env_label = (
        "original-projector-on-native-Windows"
        if native_windows
        else "original-projector-under-Wine"
    )
    return env_label, native_windows, capture_meta


def check_reference_progress(meta, replay, fps, original, port, samples):
    """Stop before fitting offsets to a frozen projector or capture.

    Repeated checkpoint screenshots alone are normal on a hub. Require a
    continuous static stage across multiple inputs while the port moves
    through distinct movies. The block threshold allows a moving pointer.
    """
    checkpoints = meta.get("checkpoints", [])
    if len(checkpoints) < 3 or not checkpoints[0].get("sha256"):
        return
    if len({cp.get("sha256") for cp in checkpoints}) != 1:
        return
    start, end = checkpoints[0]["at_ms"], checkpoints[-1]["at_ms"]
    inputs = [a for a in replay.get("actions", [])
              if start <= a["at_ms"] <= end and a["type"] in ("button_down", "key")]
    if end - start < 10_000 or len(inputs) < 2:
        return
    lo = math.ceil(start * fps / 1000)
    hi = math.floor(end * fps / 1000) + 1
    if hi <= lo + 1 or hi > min(len(original), len(port)):
        return
    if len({s["movie"] for s in samples if lo <= s["index"] < hi}) < 2:
        return

    def changed(frames, fraction):
        first = frames[lo]
        return any(np.count_nonzero(np.abs(frame - first) > 10) > first.size * fraction
                   for frame in frames[lo + 1:hi])

    if not changed(original, 0.01) and changed(port, 0.10):
        raise ValueError(
            f"stalled reference from {start / 1000:.1f}s to {end / 1000:.1f}s across "
            f"{len(inputs)} inputs while the port changed movies. Inspect the original "
            f"projector at checkpoint {checkpoints[0]['id']} before comparing timing."
        )


def visits(samples):
    segments = {}
    counts = {}
    keys = []
    for sample in samples:
        name = sample["movie"]
        if not keys or keys[-1][0] != name:
            counts[name] = counts.get(name, 0) + 1
        key = (name, counts[name])
        segments.setdefault(key, []).append(sample["index"])
        keys.append(key)
    return segments, keys


def anchored_window(index, center, reach, anchors, offset, previous, length):
    """Constrain matches to the same input interval on the global timeline."""
    k = bisect_right(anchors, index)
    lower = max(previous, 0, anchors[k - 1] + offset if k else 0)
    upper = min(length, anchors[k] + offset if k < len(anchors) else length)
    if center + reach < 0 or center - reach >= length or lower >= upper:
        return None
    center = max(lower, min(upper - 1, center))
    return max(lower, center - reach), min(upper, center + reach + 1)


def recording_rate(capture):
    rate = subprocess.check_output(
        [
            "ffprobe",
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=avg_frame_rate",
            "-of",
            "csv=p=0",
            str(capture / "original.mkv"),
        ],
        text=True,
    )
    fps = float(Fraction(rate.strip()))
    if fps <= 0:
        raise ValueError("invalid reference frame rate")
    return min(60.0, fps)


def event_windows(samples, anchors, fps):
    """Mark a quarter second on either side of interactions and observed state edges."""
    events = {i: {"input"} for i in anchors}
    for prev, cur in zip(samples, samples[1:], strict=False):
        reasons = set()
        if cur["movie"] != prev["movie"]:
            reasons.add("movie")
        elif (cur.get("frame") or 0) < (prev.get("frame") or 0):
            reasons.add("rewind")
        for key in ("audio_active", "active_channels", "sounds_started", "video_playing"):
            if prev.get(key) != cur.get(key):
                reasons.add(key)
        if reasons:
            events.setdefault(cur["index"], set()).update(reasons)
    reach = math.ceil(fps / 4)
    return {i: sorted(kinds) for i, kinds in events.items() if 0 <= i < len(samples)}, {
        i for n in events for i in range(max(n - reach, 0), min(n + reach + 1, len(samples)))
    }


def input_response(port, original, samples, pairs, anchors, offset, fps, tolerance, reach):
    """Check both timelines after inputs independently of the warped frame matching."""
    used = {j for _, j in pairs}
    duration = max(2, math.ceil(fps / 10))
    result = dict(samples=0, skipped_reference=0, unobserved=[], fraction=0.0,
                  by_direction={"port": 0.0, "reference": 0.0})
    if not anchors:
        return result
    histories = {side: deque(maxlen=duration) for side in ("port", "reference")}
    previous = None
    for i, _ in pairs:
        k = bisect_right(anchors, i)
        if not k or i - anchors[k - 1] >= fps / 2:
            continue
        j = i + offset
        if not 0 <= j < len(original):
            result["unobserved"].append(i)
            continue
        if previous != (i - 1, k):
            for history in histories.values():
                history.clear()
        previous = i, k
        result["samples"] += 1
        result["skipped_reference"] += j not in used
        # Keep one sample of jitter on the same side of each input edge.
        # Both candidate ranges use port indices before applying the offset.
        radius = min(1, reach)
        lo = max(pairs[0][0], anchors[k - 1], i - radius, -offset)
        hi = min(pairs[-1][0] + 1, anchors[k] if k < len(anchors) else len(port),
                 i + radius + 1, len(original) - offset)
        for side, history in histories.items():
            if side == "port":
                delta, best = closest(port[i], original[lo + offset:hi + offset])
                pi, oi = i, lo + offset + best
            else:
                delta, best = closest(original[j], port[lo:hi])
                pi, oi = lo + best, j
            # A single bad frame, scattered noise or a moving pointer should
            # not count as a sustained response in a fixed region.
            history.append(difference_blocks(delta > tolerance))
            if len(history) < duration:
                continue
            sustained = np.logical_and.reduce(history)
            peak = result["by_direction"][side]
            if sustained.mean() <= peak:
                continue
            for region in regions(sustained, minimum=4):
                fraction = region[4] / sustained.size
                if fraction <= peak:
                    break
                sprites = [s for s in reversed(samples[pi]["sprites"])
                           if overlaps(s["rect"], region)]
                if not is_text_region(sprites):
                    result["by_direction"][side] = fraction
                    if fraction <= result["fraction"]:
                        break
                    result.update(fraction=fraction, rect=list(region[:4]),
                                  port_index=pi, reference_index=oi, anchor=anchors[k - 1],
                                  duration_samples=duration)
                    break
    return result


def difference_blocks(bad):
    height, width = bad.shape
    return (
        bad[: height // BLOCK * BLOCK, : width // BLOCK * BLOCK]
        .reshape(height // BLOCK, BLOCK, width // BLOCK, BLOCK)
        .mean(axis=(1, 3))
        > 0.5
    )


def compare(
    game,
    capture: Path,
    output: Path,
    *,
    fps: float,
    window: float,
    tolerance: int,
    persist: float,
    start: float,
    timeout: float,
    commands: list[str] | None = None,
    align: str = "dtw",
    port_audio: Path | None = None,
    browser_capture: Path | None = None,
    browser: bool = False,
    browser_audio: bool = False,
    port_saves: dict[str, str] | None = None,
    dense: bool = False,
) -> dict:
    if dense:
        if browser_capture:
            raise ValueError("dense mode needs continuous playback")
        fps = recording_rate(capture)
    replay = json.loads((capture / "replay.json").read_text())
    scratch = output / "frames"
    scratch.mkdir(parents=True)
    use_browser = bool(browser or browser_audio)
    port_source = (
        "browser-audio"
        if browser_audio
        else ("browser" if (browser_capture or browser) else "node")
    )
    audio_rate, audio_channels = 44100, 2
    if browser_capture:
        port, samples, browser_audio_path, browser_audio_meta = load_browser_capture(
            browser_capture
        )
        if port_audio is None:
            port_audio = browser_audio_path
            audio_rate = int(browser_audio_meta.get("rate", 44100))
            audio_channels = int(browser_audio_meta.get("channels", 2))
    elif use_browser:
        port, samples, browser_audio_path, browser_audio_meta = browser_port_frames(
            game,
            commands or replay_commands(replay),
            replay["duration_ms"],
            fps,
            scratch,
            timeout,
            record_audio=browser_audio,
            translate_keys=commands is None,
        )
        if port_audio is None and browser_audio_path is not None:
            port_audio = browser_audio_path
            audio_rate = int(browser_audio_meta.get("rate", 44100))
            audio_channels = int(browser_audio_meta.get("channels", 2))
    else:
        port, samples = port_frames(
            game,
            commands or replay_commands(replay),
            replay["duration_ms"],
            fps,
            scratch,
            timeout,
            translate_keys=commands is None,
        )
    height, width = port.shape[1:3]
    original = original_frames(capture, fps, width, height, scratch)
    env_label, native_windows, capture_meta = _capture_environment(capture)
    reach = round(window * fps)
    first = round(start * fps)
    # The whole recording pins a first estimate (looping scenes alone are
    # ambiguous). Input-driven games then resynchronize at every click, so each
    # movie gets its own offset near that estimate plus optional DTW refinement.
    p_small = small(port)
    o_small = small(original)
    if not browser_capture:
        check_reference_progress(capture_meta, replay, fps, o_small, p_small, samples)
    offset = best_offset(
        port,
        original,
        range(len(port)),
        range(-round(5 * fps), round(30 * fps)),
        p_small=p_small,
        o_small=o_small,
    )
    segments, keys = visits(samples)
    anchors = sorted(
        {
            math.ceil(a["at_ms"] * fps / 1000)
            for a in replay.get("actions", [])
            if a["type"] in ("button_down", "button_up", "key")
        }
    )
    offsets = {
        name: best_offset(
            port,
            original,
            indices,
            range(offset - round(15 * fps), offset + round(15 * fps) + 1),
            preferred=offset,
            p_small=p_small,
            o_small=o_small,
        )
        if len(indices) >= MIN_FRAMES
        else offset
        for name, indices in segments.items()
    }
    dtw_by_movie = {
        name: dtw_align(
            port,
            original,
            indices,
            offsets[name],
            band=max(10, round(5 * fps)),
            fps=fps,
            p_small=p_small,
            o_small=o_small,
        )
        if len(indices) >= MIN_FRAMES
        else {"mapping": {}, "pacing_ratio": 1.0, "mean_drift_s": 0.0, "mean_cost": 0.0}
        for name, indices in segments.items()
    }

    events, windows = event_windows(samples, anchors, fps)
    event_diffs = []
    movies = {}
    previous = 0
    unmatched = []
    for sample in samples[first:]:
        i = sample["index"]
        name = keys[i]
        movie = movies.setdefault(
            name,
            {
                "frames": 0,
                "counts": np.zeros((height // BLOCK, width // BLOCK), np.int32),
                "samples": [],
            },
        )
        dtw_map = dtw_by_movie[name]["mapping"]
        center = dtw_map[i] if (align == "dtw" and i in dtw_map) else (i + offsets[name])
        # Keep high-rate comparisons close to the fitted pose. A second of
        # animation around a click can include a different response entirely.
        radius = min(reach, 1 if i in windows else 3) if dense else reach
        bounds = anchored_window(i, center, radius, anchors, offset, previous, len(original))
        if not bounds:
            unmatched.append(i)
            continue
        lo, hi = bounds
        difference, best = closest(port[i], original[lo:hi])
        previous = lo + best
        bad = difference > tolerance
        blocks = difference_blocks(bad)
        if i in windows:
            event_diffs.append(
                {
                    "index": i,
                    "tick": sample["tick"],
                    "reference": previous,
                    "fraction": float(bad.mean()),
                    "movie": name[0],
                    "visit": name[1],
                }
            )
        movie["frames"] += 1
        movie["counts"] += blocks
        movie["samples"].append((i, lo + best, int(blocks.sum())))

    if port_saves is None and samples and "save_hashes" in samples[-1]:
        port_saves = samples[-1]["save_hashes"]
    audio_report = compare_audio(
        capture / "original.wav",
        port_audio,
        offset_s=offset / fps,
        port_rate=audio_rate,
        port_channels=audio_channels,
        port_samples=samples,
        sample_fps=fps,
    )
    final_ref_saves = capture_meta.get("final_save_hashes")
    init_ref_saves = capture_meta.get("initial_save_hashes")
    legacy_wine_no_saves = (
        not native_windows
        and not capture_meta.get("save_snapshot_version")
        and not final_ref_saves
        and not init_ref_saves
        and bool(port_saves)
        and any(not name.lower().endswith(".txt") for name in (port_saves or ()))
    )
    if not isinstance(final_ref_saves, dict) or legacy_wine_no_saves:
        save_report = {
            "status": "unobserved",
            "port_files": sorted(port_saves or ()),
            "note": (
                "legacy Wine capture only snapshotted DATA/*.TXT; re-capture to compare saves"
                if legacy_wine_no_saves
                else "reference capture did not record final_save_hashes"
            ),
        }
    else:
        save_report = compare_saves(
            final_ref_saves,
            port_saves,
            initial_reference_saves=init_ref_saves if isinstance(init_ref_saves, dict) else None,
        )

    report = {
        "schema_version": 2,
        "game": game.slug,
        "source": game.source["id"],
        "original": str(capture),
        "environment": env_label,
        "native_windows_validated": native_windows,
        "port_source": port_source,
        "align": align,
        "fps": fps,
        "window_s": window,
        "tolerance": tolerance,
        "persist": persist,
        "offset_s": offset / fps,
        "audio": audio_report,
        "saves": save_report,
        "unmatched_samples": unmatched,
        "anchors": anchors,
        "dense": dense,
        "events": events,
        "event_samples": event_diffs,
        "movies": [],
    }
    for name, movie in movies.items():
        if movie["frames"] < MIN_FRAMES:
            report["movies"].append(
                {
                    "movie": name[0],
                    "visit": name[1],
                    "frames": movie["frames"],
                    "status": "too-few-frames",
                    "regions": [],
                }
            )
            continue
        persistent_blocks = movie["counts"] >= max(1, persist * movie["frames"])
        found = regions(persistent_blocks, minimum=4)
        index, match, _ = max(movie["samples"], key=lambda s: s[2])
        sample = samples[index]
        persistent = np.kron(persistent_blocks, np.ones((BLOCK, BLOCK), bool))
        persistent = np.pad(
            persistent,
            ((0, height - persistent.shape[0]), (0, width - persistent.shape[1])),
        )
        stem = name[0].replace("/", "_") + f"-visit{name[1]}"
        overview = panel(port[index], original[match], persistent, None)
        write_png(output / f"{stem}.png", overview.shape[1], overview.shape[0], rgba(overview))

        region_entries = []
        non_text_blocks = 0
        text_blocks = 0
        largest_non_text = 0
        for number, region in enumerate(found, 1):
            overlapping = [s for s in reversed(sample["sprites"]) if overlaps(s["rect"], region)]
            text_reg = is_text_region(overlapping)
            if text_reg:
                text_blocks += region[4]
            else:
                non_text_blocks += region[4]
                largest_non_text = max(largest_non_text, region[4] * BLOCK * BLOCK)
            if number > 20:
                continue
            crop = panel(port[index], original[match], persistent, region)
            image = f"{stem}-region{number:02}.png"
            write_png(output / image, crop.shape[1], crop.shape[0], rgba(crop))
            region_entries.append(
                {
                    "rect": list(region[:4]),
                    "pixels": region[4] * BLOCK * BLOCK,
                    "is_text": text_reg,
                    "image": image,
                    "sprites": overlapping,
                }
            )

        total_blocks = int(persistent_blocks.size)
        dtw_info = dtw_by_movie[name]
        aligned_pairs = [(p_idx, o_idx) for p_idx, o_idx, _ in movie["samples"]]
        response = input_response(
            port, original, samples, aligned_pairs, anchors, offset, fps, tolerance, reach
        )
        if response["unobserved"]:
            report["unmatched_samples"].extend(response["unobserved"])
        if response["fraction"] >= 0.01:
            pi, oi = response["port_index"], response["reference_index"]
            delta, _ = closest(port[pi], original[oi:oi + 1])
            cue = panel(port[pi], original[oi], delta > tolerance, response["rect"])
            response["image"] = f"{stem}-input.png"
            write_png(output / response["image"], cue.shape[1], cue.shape[0], rgba(cue))
        motion = motion_metrics(port, original, aligned_pairs)
        per_frame = [s[2] / max(total_blocks, 1) for s in movie["samples"]]
        burst_win = max(1, min(len(per_frame), round(fps)))
        burst_frac = 0.0
        burst_pos = 0
        running = sum(per_frame[:burst_win])
        burst_frac = running / burst_win
        for k in range(burst_win, len(per_frame)):
            running += per_frame[k] - per_frame[k - burst_win]
            avg = running / burst_win
            if avg > burst_frac:
                burst_frac = avg
                burst_pos = k - burst_win + 1
        burst_idx, burst_match, _ = max(
            movie["samples"][burst_pos : burst_pos + burst_win], key=lambda s: s[2]
        )
        burst_image = None
        burst_regions: list[dict] = []
        if burst_frac >= 0.01:
            diff_b, _ = closest(port[burst_idx], original[burst_match : burst_match + 1])
            burst_mask = diff_b > tolerance
            burst_panel = panel(port[burst_idx], original[burst_match], burst_mask, None)
            burst_image = f"{stem}-burst.png"
            write_png(
                output / burst_image,
                burst_panel.shape[1],
                burst_panel.shape[0],
                rgba(burst_panel),
            )
            bh = height // BLOCK
            bw = width // BLOCK
            burst_blocks = (
                burst_mask[: bh * BLOCK, : bw * BLOCK]
                .reshape(bh, BLOCK, bw, BLOCK)
                .any(axis=(1, 3))
            )
            burst_sample = samples[burst_idx]
            for breg in regions(burst_blocks, minimum=4)[:8]:
                b_over = [s for s in reversed(burst_sample["sprites"]) if overlaps(s["rect"], breg)]
                burst_regions.append(
                    {
                        "rect": list(breg[:4]),
                        "pixels": breg[4] * BLOCK * BLOCK,
                        "is_text": is_text_region(b_over),
                        "sprites": b_over[:6],
                    }
                )
        entry = {
            "movie": name[0],
            "visit": name[1],
            "largest_non_text_region": largest_non_text,
            "alignment": aligned_pairs,
            "input_response": response,
            "frames": movie["frames"],
            "status": "compared",
            "offset_s": offsets[name] / fps,
            "pacing_ratio": dtw_info["pacing_ratio"],
            "mean_drift_s": dtw_info["mean_drift_s"],
            "dtw_mean_cost": dtw_info["mean_cost"],
            "motion": motion,
            "persistent_fraction": round(float(persistent_blocks.mean()), 4),
            "persistent_non_text_fraction": round(non_text_blocks / max(total_blocks, 1), 4),
            "persistent_text_fraction": round(text_blocks / max(total_blocks, 1), 4),
            "burst_diff_fraction": round(float(burst_frac), 4),
            "burst_port_tick": samples[burst_idx]["tick"],
            "burst_image": burst_image,
            "burst_regions": burst_regions,
            "representative": {
                "port_tick": sample["tick"],
                "port_frame": sample["frame"],
                "original_s": match / fps,
            },
            "image": f"{stem}.png",
            "regions": region_entries,
        }
        report["movies"].append(entry)
    (output / "report.json").write_text(json.dumps(report, indent=2) + "\n")
    return report


def main(game, argv: list[str]) -> int:
    parser = argparse.ArgumentParser(
        prog="director64 compare",
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--replay", type=Path, help="capture the original with this replay first")
    source.add_argument(
        "--journey",
        help="run this registered journey on the port, then capture the original with that input",
    )
    source.add_argument(
        "--plan",
        type=Path,
        help="run a visual/journey plan JSON file on the port, then capture the original with it",
    )
    parser.add_argument(
        "--original",
        type=Path,
        help="reuse this reference capture (made with the same replay)",
    )
    parser.add_argument("--backend", choices=("wine", "windows"), default="wine")
    parser.add_argument("--windows-version", choices=("win31", "win95", "win98", "win7"))
    parser.add_argument("--align", choices=("offset", "dtw"), default="dtw")
    parser.add_argument("--port-audio", type=Path, help="port WAV/float32 PCM audio for comparison")
    parser.add_argument(
        "--browser-capture",
        type=Path,
        help="compare real Chromium frames & Web Audio from a `director64 visual` recording",
    )
    parser.add_argument(
        "--browser",
        action="store_true",
        help="replay port in real headless Chromium (actual browser fonts) instead of Node probe",
    )
    parser.add_argument(
        "--browser-audio",
        action="store_true",
        help="replay port in real headless Chromium at 1x realtime with WebAudio PCM capture",
    )
    parser.add_argument("--output", type=Path)
    parser.add_argument(
        "--dense", action="store_true", help="compare at recording rate up to 60 Hz"
    )
    parser.add_argument("--fps", type=float, default=5)
    parser.add_argument(
        "--window",
        type=float,
        default=1.5,
        help="seconds of original around each port frame",
    )
    parser.add_argument("--tolerance", type=int, default=48, help="max channel difference")
    parser.add_argument(
        "--persist",
        type=float,
        default=0.8,
        help="fraction of a movie's frames a difference must persist in",
    )
    parser.add_argument("--start", type=float, default=0, help="seconds of replay to skip")
    parser.add_argument("--timeout", type=float, default=1800)
    args = parser.parse_args(argv)
    if not (args.replay or args.journey or args.plan or args.original):
        parser.error("choose --replay, --journey, --plan or --original")
    output = (
        args.output or game.work / "compare" / datetime.now(UTC).strftime("%Y%m%dT%H%M%S")
    ).resolve()
    if not output.is_relative_to(game.root / "build"):
        raise ValueError("comparisons contain game imagery; keep them under build/")
    output.mkdir(parents=True, exist_ok=False)
    options = {
        "fps": args.fps,
        "dense": args.dense,
        "window": args.window,
        "tolerance": args.tolerance,
        "persist": args.persist,
        "start": args.start,
        "timeout": args.timeout,
        "align": args.align,
        "port_audio": args.port_audio,
        "browser_capture": args.browser_capture,
        "browser": args.browser,
        "browser_audio": args.browser_audio,
    }
    if args.journey == "all":
        if args.original:
            parser.error("--journey all captures the original once per journey")
        from .journeys import plans

        failed = 0
        for plan in plans(game):
            print(f"== {plan['name']}")
            try:
                run_one(
                    game,
                    output / plan["name"],
                    plan["name"],
                    None,
                    None,
                    options,
                    backend=args.backend,
                    windows_version=args.windows_version,
                )
            except (OSError, ValueError, RuntimeError, subprocess.SubprocessError,
                    ProbeFailure) as error:
                failed += 1
                print(f"  failed: {error}")
        return int(failed > 0)
    run_one(
        game,
        output,
        args.journey,
        args.replay,
        args.original,
        options,
        backend=args.backend,
        windows_version=args.windows_version,
        plan_path=args.plan,
    )
    return 0


def run_one(
    game,
    output: Path,
    journey: str | None,
    replay_path: Path | None,
    original: Path | None,
    options: dict,
    *,
    backend: str = "wine",
    windows_version: str | None = None,
    plan_path: Path | None = None,
) -> dict:
    from .routes import verified_build

    verified_build(game)
    output.mkdir(parents=True, exist_ok=True)
    commands = None
    if journey or plan_path:
        from .journeys import plans, run_script

        if plan_path:
            plan = json.loads(plan_path.read_text(encoding="utf-8"))
            plan_name = plan.get("name", plan_path.stem)
        else:
            plan = next((p for p in plans(game) if p["name"] == journey), None)
            if plan is None:
                raise ValueError(f"{game.slug} has no journey {journey}")
            plan_name = plan["name"]
        if plan.get("legacy"):
            from . import journeys, routes

            folder = output / "journey"
            result = journeys.run_case(game, plan, folder, 600, None, 1.25, 1.1)
            if result["status"] != "passing":
                raise ValueError(result.get("detail") or "legacy journey failed")
            streams = sorted((folder / "metrics").glob("*.jsonl"))
            if len(streams) != 1:
                raise ValueError(
                    f"{len(streams)} separate launches require individual projector captures"
                )
            steps = routes.from_metrics(streams[0])
            steps = [steps[0]] + [t for t in steps[1:] if t["command"] != "state"]
            record = {
                "commands": [t["command"] for t in steps[1:]],
                "states": [t["expected"] for t in steps],
                "checkpoints": [
                    {"label": t["label"], "state": i} for i, t in enumerate(steps) if "label" in t
                ],
            }
        else:
            run_script(game, plan, output / "journey")
            record = json.loads((output / "journey/replay.json").read_text())
        replay, commands = journey_replay(f"{game.slug}-{plan_name}", record)
        replay_path = output / "original-replay.json"
        replay_path.write_text(json.dumps(replay, indent=2) + "\n")
    if original:
        capture = original.resolve()
        if replay_path and (
            json.loads(replay_path.read_text()) != json.loads((capture / "replay.json").read_text())
        ):
            raise ValueError("the reused capture was made with a different replay")
    else:
        capture = run_original(
            game, replay_path.resolve(), backend=backend, windows_version=windows_version
        )
    if not (capture / "original.mkv").is_file():
        raise ValueError(f"no original recording in {capture}")
    report = compare(game, capture, output, commands=commands, **options)
    print(
        f"recording offset {report['offset_s']:+.1f} s ({report['environment']}); "
        f"audio={report['audio']['status']}; report {output / 'report.json'}"
    )
    for movie in report["movies"]:
        if movie["status"] != "compared":
            print(f"{movie['movie']}: {movie['frames']} frames, {movie['status']}")
            continue
        burst_note = (
            f", burst={movie['burst_diff_fraction']:.1%}"
            if movie.get("burst_diff_fraction", 0.0) >= 0.01
            else ""
        )
        print(
            f"{movie['movie']}: {movie['frames']} frames at {movie['offset_s']:+.1f} s, "
            f"pacing={movie['pacing_ratio']:.2f}x, motion={movie['motion']['status']}, "
            f"{movie['persistent_fraction']:.1%} diff "
            f"(non-text {movie['persistent_non_text_fraction']:.1%}{burst_note}), "
            f"{len(movie['regions'])} regions"
        )
        for region in movie["regions"][:8]:
            top = region["sprites"][0] if region["sprites"] else None
            who = (
                f"channel {top['channel']} {top['name'] or top['member']} ink {top['ink']}"
                if top
                else "no sprite"
            )
            tag = " [text]" if region["is_text"] else ""
            print(f"  {region['rect']} {region['pixels']} px{tag}  top: {who}")
    return report
