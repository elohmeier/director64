#!/usr/bin/env python3
"""Interactive Session 1 Windows guest runner for Director64 reference captures.

Executes inside console Session 1 of the dedicated `director64-windows` Lima VM
(never Session 0) so Win32 GDI/DirectDraw/DirectShow/WASAPI capture and SendInput
work natively. Produces the exact same `capture.json`, `original.mkv`,
`original.wav`, checkpoint PNGs, `loaded_modules`, `cursor_events`, and
`experiment-result.txt` artifact contract as `reference_runner.py` (Wine).

Can run either as a loopback HTTP daemon (`--serve --port 18640`) started by the
Session 1 logon task, or directly on a staged job directory (`--job PATH`).
"""

from __future__ import annotations

import argparse
import ctypes
import fnmatch
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import time
from ctypes import wintypes
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

SCHEMA = 1
FULL_SCRIPT_MARKER = "-- director64: full-script"
XOBJECT_FILEIO_MARKER = "-- director64: fileio-xobject"
FUNCTION_FILEIO_MARKER = "-- director64: fileio-functions"

# Win32 virtual-key codes matching `reference_runner.read_replay` key names.
VK_MAP: dict[str, int] = {
    "Return": 0x0D,
    "Escape": 0x1B,
    "space": 0x20,
    "Tab": 0x09,
    "BackSpace": 0x08,
    "Left": 0x25,
    "Up": 0x26,
    "Right": 0x27,
    "Down": 0x28,
}


def sha256_file(path: Path) -> str:
    with path.open("rb") as handle:
        return hashlib.file_digest(handle, "sha256").hexdigest()


def write_json(path: Path, data: dict) -> None:
    path.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def experiment_lingo(body: str) -> str:
    """Wrap a synthetic probe identical to `reference_runner.experiment_lingo`."""
    legacy = XOBJECT_FILEIO_MARKER in body.splitlines()[:2]
    functional = FUNCTION_FILEIO_MARKER in body.splitlines()[:2]
    close = body.rfind(
        "out(mDispose)" if legacy else "closeFile(out)" if functional else "out.closeFile()"
    )
    if close < 0:
        raise ValueError("synthetic experiment must close its output")
    marker = (
        'out(mWriteString, "DIRECTOR64_PROBE_COMPLETE" & RETURN)\n'
        if legacy
        else 'writeString(out, "DIRECTOR64_PROBE_COMPLETE" & RETURN)\n'
        if functional
        else 'out.writeString("DIRECTOR64_PROBE_COMPLETE" & RETURN)\n'
    )
    body = body[:close] + marker + body[close:]
    return body if body.startswith(FULL_SCRIPT_MARKER + "\n") else "on startup\n" + body + "\nend\n"


def patch_pe32_return(path: Path, expected_sha256: str, export: str, value: int) -> dict:
    """Apply a hash-pinned, export-verified 6-byte return stub on a private DLL copy."""
    original = path.read_bytes()
    before = hashlib.sha256(original).hexdigest()
    if before != expected_sha256:
        raise ValueError(f"compatibility DLL source hash differs: {path.name}")

    def span(offset: int, size: int) -> bytes:
        if offset < 0 or size < 0 or offset + size > len(original):
            raise ValueError("truncated PE32 compatibility DLL")
        return original[offset : offset + size]

    u16 = lambda off: struct.unpack("<H", span(off, 2))[0]  # noqa: E731
    u32 = lambda off: struct.unpack("<I", span(off, 4))[0]  # noqa: E731
    if span(0, 2) != b"MZ":
        raise ValueError("compatibility target is not a PE32 DLL")
    pe = u32(0x3C)
    if span(pe, 4) != b"PE\0\0" or u16(pe + 4) != 0x14C:
        raise ValueError("compatibility patch requires an i386 PE32 DLL")
    count, opt_size = u16(pe + 6), u16(pe + 20)
    opt = pe + 24
    sections = []
    for index in range(count):
        entry = opt + opt_size + index * 40
        sections.append((
            u32(entry + 12),
            u32(entry + 8),
            u32(entry + 20),
            u32(entry + 16),
            u32(entry + 36),
        ))

    def file_off(rva: int, size: int, *, executable: bool = False) -> int:
        matches = [s for s in sections if s[0] <= rva < s[0] + max(s[1], s[3])]
        if len(matches) != 1:
            raise ValueError("unmapped compatibility export RVA")
        addr, _, raw, length, flags = matches[0]
        delta = rva - addr
        if delta + size > length or (executable and not (flags & 0x20000000)):
            raise ValueError("compatibility export is not in executable bytes")
        return raw + delta

    dir_rva = u32(opt + 96)
    directory = file_off(dir_rva, 40)
    functions, names = u32(directory + 20), u32(directory + 24)
    fn_tbl = file_off(u32(directory + 28), functions * 4)
    nm_tbl = file_off(u32(directory + 32), names * 4)
    ord_tbl = file_off(u32(directory + 36), names * 2)
    found = []
    for index in range(names):
        start = file_off(u32(nm_tbl + index * 4), 1)
        end = original.find(b"\0", start, min(len(original), start + 256))
        if original[start:end] == export.encode("ascii"):
            found.append(u32(fn_tbl + u16(ord_tbl + index * 2) * 4))
    if len(found) != 1:
        raise ValueError(f"compatibility DLL needs exactly one {export} export")
    replacement = b"\xb8" + struct.pack("<I", value) + b"\xc3"
    at = file_off(found[0], len(replacement), executable=True)
    patched = original[:at] + replacement + original[at + len(replacement) :]
    path.write_bytes(patched)
    return {
        "before_sha256": before,
        "after_sha256": hashlib.sha256(patched).hexdigest(),
        "export": export,
        "rva": found[0],
        "file_offset": at,
        "return_u32": value,
        "bytes_changed": sum(a != b for a, b in zip(original, patched, strict=True)),
    }


def extract_file_versions(path: Path) -> list[str]:
    """Read UTF-16LE `FileVersion` strings directly from a PE binary."""
    data = path.read_bytes()
    strings = [s.decode("utf-16le") for s in re.findall(rb"(?:[\x20-\x7e]\x00){5,}", data)]
    return sorted({strings[i + 1] for i, s in enumerate(strings[:-1]) if s == "FileVersion"})


def query_loaded_modules(pid: int) -> dict[str, dict]:
    """Inspect mapped Director playback modules for a running Windows PID."""
    modules: dict[str, dict] = {}
    if sys.platform != "win32":
        return modules
    # Use Toolhelp32 snapshot (works across WOW64 32-bit processes from 64-bit Python).
    TH32CS_SNAPMODULE = 0x00000008
    TH32CS_SNAPMODULE32 = 0x00000010

    class MODULEENTRY32W(ctypes.Structure):
        _fields_ = [
            ("dwSize", wintypes.DWORD),
            ("th32ModuleID", wintypes.DWORD),
            ("th32ProcessID", wintypes.DWORD),
            ("GlblcntUsage", wintypes.DWORD),
            ("ProccntUsage", wintypes.DWORD),
            ("modBaseAddr", ctypes.c_void_p),
            ("modBaseSize", wintypes.DWORD),
            ("hModule", wintypes.HMODULE),
            ("szModule", wintypes.WCHAR * 256),
            ("szExePath", wintypes.WCHAR * 260),
        ]

    kernel32 = ctypes.windll.kernel32
    snap = kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)
    if snap == ctypes.c_void_p(-1).value:
        return modules
    try:
        entry = MODULEENTRY32W()
        entry.dwSize = ctypes.sizeof(MODULEENTRY32W)
        ok = kernel32.Module32FirstW(snap, ctypes.byref(entry))
        while ok:
            mod_path = Path(entry.szExePath)
            name_low = mod_path.name.lower()
            if (
                name_low in ("dirapi.dll", "iml32.dll", "proj.dll")
                or mod_path.suffix.lower() in (".exe", ".dat")
            ) and mod_path.is_file():
                key = str(mod_path)
                if key not in modules:
                    modules[key] = {
                        "sha256": sha256_file(mod_path),
                        "file_versions": extract_file_versions(mod_path),
                    }
            ok = kernel32.Module32NextW(snap, ctypes.byref(entry))
    finally:
        kernel32.CloseHandle(snap)
    return modules


def find_stage_rect(pid: int, width: int, height: int) -> tuple[int, int, int, int] | None:
    """Locate the projector's stage client rect `(left, top, width, height)`."""
    if sys.platform != "win32":
        return (0, 0, width, height)
    user32 = ctypes.windll.user32
    found: list[tuple[int, int, int, int]] = []

    class RECT(ctypes.Structure):
        _fields_ = [
            ("left", wintypes.LONG),
            ("top", wintypes.LONG),
            ("right", wintypes.LONG),
            ("bottom", wintypes.LONG),
        ]

    class POINT(ctypes.Structure):
        _fields_ = [("x", wintypes.LONG), ("y", wintypes.LONG)]

    WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)

    def enum_cb(hwnd, _lparam):
        if not user32.IsWindowVisible(hwnd):
            return True
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(owner))
        if owner.value != pid:
            return True
        rc = RECT()
        if not user32.GetClientRect(hwnd, ctypes.byref(rc)):
            return True
        w, h = rc.right - rc.left, rc.bottom - rc.top
        if w >= 320 and h >= 240:
            pt = POINT(0, 0)
            user32.ClientToScreen(hwnd, ctypes.byref(pt))
            found.append((pt.x, pt.y, w, h))
        return True

    user32.EnumWindows(WNDENUMPROC(enum_cb), 0)
    for rect in found:
        if rect[2] == width and rect[3] == height:
            return rect
    if found:
        rx, ry, rw, rh = max(found, key=lambda r: r[2] * r[3])
        if rw >= width and rh >= height:
            return (rx + (rw - width) // 2, ry + (rh - height) // 2, width, height)
        return (rx, ry, rw, rh)
    return None


def send_pointer(screen_x: int, screen_y: int) -> None:
    if sys.platform != "win32":
        return
    ctypes.windll.user32.SetCursorPos(int(screen_x), int(screen_y))


def send_mouse_button(button: str, down: bool) -> None:
    if sys.platform != "win32":
        return
    flag = (0x0002 if down else 0x0004) if button == "left" else (0x0008 if down else 0x0010)
    ctypes.windll.user32.mouse_event(flag, 0, 0, 0, 0)


def send_key(key: str) -> None:
    if sys.platform != "win32":
        return
    user32 = ctypes.windll.user32
    if key in VK_MAP:
        vk = VK_MAP[key]
        shift = False
    elif len(key) == 1 and key.isascii() and key.isalnum():
        vk = ord(key.upper())
        shift = key.isupper()
    else:
        raise ValueError(f"unsupported key: {key!r}")
    if shift:
        user32.keybd_event(0x10, 0, 0, 0)
    user32.keybd_event(vk, 0, 0, 0)
    time.sleep(0.02)
    user32.keybd_event(vk, 0, 0x0002, 0)
    if shift:
        user32.keybd_event(0x10, 0, 0x0002, 0)


def _matches_save_pattern(rel: str, name: str, pattern: str) -> bool:
    """Match a game.toml save spec (supports pipe aliases, `*` globs, and `#` digits)."""
    low_rel = rel.casefold()
    low_name = name.casefold()
    for alt in pattern.split("|"):
        spec = alt.strip().replace("\\", "/").lstrip("./").casefold()
        if not spec:
            continue
        glob = "".join("[0-9]" if ch == "#" else ch for ch in spec)
        target = low_rel if "/" in glob else low_name
        if fnmatch.fnmatchcase(target, glob):
            return True
    return False


def _windows_save_roots() -> tuple[list[tuple[str, Path]], list[tuple[str, Path]]]:
    extra = [
        ("ProgramData", Path(r"C:\ProgramData")),
        ("Users", Path(r"C:\Users")),
    ]
    shallow = [("Windows", Path(r"C:\Windows"))]
    return extra, shallow


_SKIP_WIN_DIRS = frozenset(
    {
        "microsoft",
        "package cache",
        "windows",
        "assembly",
        "temp",
        "cache",
        "application data",
        "local settings",
    }
)


def snapshot_saves(
    root: Path,
    declared_saves: list[str],
    *,
    extra_roots: list[tuple[str, Path]] | None = None,
    shallow_roots: list[tuple[str, Path]] | None = None,
) -> dict[str, str]:
    """Hash declared player save files plus `DATA/*.TXT` under the private install."""
    hashes: dict[str, str] = {}
    if root.is_dir():
        for dirpath, _dirnames, filenames in os.walk(root, followlinks=False):
            dp = Path(dirpath)
            for fname in sorted(filenames):
                path = dp / fname
                rel = path.relative_to(root).as_posix()
                if rel.casefold().startswith("__associated__/"):
                    continue
                if any(_matches_save_pattern(rel, fname, pat) for pat in declared_saves) or (
                    dp.name.upper() == "DATA" and path.suffix.upper() == ".TXT"
                ):
                    try:
                        hashes[rel] = sha256_file(path)
                    except OSError:
                        pass
    for prefix, base in extra_roots or ():
        if not base.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(
            base, followlinks=False, onerror=lambda _e: None
        ):
            dirnames[:] = [
                d for d in sorted(dirnames) if d.casefold() not in _SKIP_WIN_DIRS
            ]
            dp = Path(dirpath)
            for fname in sorted(filenames):
                path = dp / fname
                rel = path.relative_to(base).as_posix()
                if any(_matches_save_pattern(rel, fname, pat) for pat in declared_saves):
                    try:
                        hashes[f"{prefix}/{rel}"] = sha256_file(path)
                    except OSError:
                        pass
    for prefix, base in shallow_roots or ():
        if not base.is_dir():
            continue
        try:
            entries = sorted(base.iterdir())
        except OSError:
            continue
        for path in entries:
            if not path.is_file():
                continue
            if any(_matches_save_pattern(path.name, path.name, pat) for pat in declared_saves):
                try:
                    hashes[f"{prefix}/{path.name}"] = sha256_file(path)
                except OSError:
                    pass
    return hashes


def detect_audio_input() -> list[str]:
    """Return ffmpeg audio capture flags if a virtual audio device is available."""
    probe = subprocess.run(
        ["ffmpeg", "-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"],
        capture_output=True,
        text=True,
        check=False,
    )
    text = probe.stdout + probe.stderr
    for match in re.finditer(r'"([^"]+)"\s*\(audio\)', text):
        device = match.group(1)
        if any(tok in device.lower() for tok in ("cable", "loopback", "stereo mix", "virtual")):
            return ["-f", "dshow", "-i", f"audio={device}"]
    # Fallback: silent 44.1 kHz stereo source so the output contract stays valid and explicit.
    return ["-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo"]


def install_aliases(root: Path, aliases: dict[str, str]) -> None:
    """Materialize ISO9660/Joliet long-name aliases on NTFS via hardlinks."""
    root = root.resolve()
    for long_name, short_name in sorted(aliases.items()):
        src = (root / short_name).resolve()
        dst = (root / long_name).resolve()
        if not src.is_relative_to(root) or not dst.is_relative_to(root):
            raise ValueError("disc alias escapes installed source")
        if not src.is_file() or dst.exists():
            continue
        dst.parent.mkdir(parents=True, exist_ok=True)
        try:
            os.link(src, dst)
        except OSError:
            shutil.copy2(src, dst)


def run_job(job_dir: Path) -> int:
    """Execute one staged Windows capture job inside interactive Session 1."""
    layout = json.loads((job_dir / "layout.json").read_text(encoding="utf-8"))
    replay = json.loads((job_dir / "replay.json").read_text(encoding="utf-8"))
    width, height = layout["stage"]
    declared_saves = layout.get("declared_saves", [])
    result: dict = {
        "schema_version": SCHEMA,
        "capture_complete": False,
        "semantic_assertions": [],
        "runner_verified": False,
        "runner_session": os.environ.get("SESSIONNAME", "unknown"),
    }
    installed = Path(r"C:\Original")
    if installed.exists():
        shutil.rmtree(installed, ignore_errors=True)

    processes: list[subprocess.Popen] = []
    checkpoints: list[dict] = []
    performed: list[dict] = []
    mounted_iso: Path | None = None

    try:
        source_dir = job_dir / "source"
        shutil.copytree(source_dir, installed)
        install_aliases(installed, layout.get("aliases", {}))
        if layout.get("compatibility"):
            patches = []
            for p in layout["compatibility"]["patches"]:
                rec = patch_pe32_return(
                    installed / p["path"], p["source_sha256"], p["export"], p["return_u32"]
                )
                patches.append({"path": p["path"], **rec})
            result["compatibility"] = {
                "id": layout["compatibility"]["id"],
                "reason": layout["compatibility"]["reason"],
                "patches": patches,
                "original_game_unmodified": False,
            }
            write_json(job_dir / "compatibility.json", result["compatibility"])

        game_dir = installed / layout["cwd"]
        for name, content in layout.get("files", {}).items():
            target = game_dir / name
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(content, encoding="cp1252")

        if layout.get("experiment"):
            body = (job_dir / "experiment.lingo").read_text(encoding="ascii")
            (game_dir / "LINGO.INI").write_bytes(
                experiment_lingo(body).replace("\n", "\r").encode("ascii")
            )

        for item in layout.get("prerequisites", []):
            installer = installed / item["path"]
            comp = subprocess.run(
                [str(installer), *item["arguments"]],
                cwd=installer.parent,
                timeout=300,
                capture_output=True,
                text=True,
                check=False,
            )
            result.setdefault("prerequisites", []).append({**item, "exit_code": comp.returncode})

        iso_path = job_dir / "original.iso"
        if layout.get("optical_drive") and iso_path.is_file():
            subprocess.run(
                [
                    "powershell",
                    "-NoProfile",
                    "-Command",
                    f"Mount-DiskImage -ImagePath '{iso_path}' -PassThru | Out-Null",
                ],
                check=True,
                timeout=60,
            )
            mounted_iso = iso_path

        win_extra, win_shallow = _windows_save_roots()
        result["save_snapshot_version"] = 2
        result["initial_save_hashes"] = snapshot_saves(
            installed, declared_saves, extra_roots=win_extra, shallow_roots=win_shallow
        )

        launcher = installed / layout["launcher"]
        proc = subprocess.Popen([str(launcher)], cwd=game_dir)
        processes.append(proc)

        # Wait briefly for stage window creation so capture crops to exact client area.
        stage_x, stage_y, stage_w, stage_h = 0, 0, width, height
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline:
            rect = find_stage_rect(proc.pid, width, height)
            if rect is not None:
                stage_x, stage_y, stage_w, stage_h = rect
                break
            time.sleep(0.1)
        result["stage_rect"] = [stage_x, stage_y, stage_w, stage_h]

        wasapi_exe = Path(r"C:\Director64\bin\wasapi_loopback.exe")
        audio_stop = job_dir / "audio.stop"
        wasapi_proc: subprocess.Popen | None = None
        if wasapi_exe.is_file():
            if audio_stop.exists():
                audio_stop.unlink()
            wasapi_proc = subprocess.Popen(
                [
                    str(wasapi_exe),
                    str(job_dir / "original.wav"),
                    str(audio_stop),
                    str(replay["duration_ms"] / 1000.0 + 30.0),
                ],
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
            )
            processes.append(wasapi_proc)
            audio_flags = ["-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo"]
            result["audio_capture_source"] = "wasapi-loopback"
        else:
            audio_flags = detect_audio_input()
            result["audio_capture_source"] = " ".join(audio_flags)
        recorder = subprocess.Popen(
            [
                "ffmpeg",
                "-hide_banner",
                "-loglevel",
                "warning",
                "-f",
                "gdigrab",
                "-draw_mouse",
                "0",
                "-framerate",
                "15",
                "-offset_x",
                str(stage_x),
                "-offset_y",
                str(stage_y),
                "-video_size",
                f"{width}x{height}",
                "-i",
                "desktop",
                *audio_flags,
                "-t",
                str(replay["duration_ms"] / 1000.0 + 2.0),
                "-c:v",
                "ffv1",
                "-level",
                "3",
                "-slices",
                "4",
                "-pix_fmt",
                "bgr24",
                "-c:a",
                "pcm_s16le",
                "-ar",
                "44100",
                "-ac",
                "2",
                str(job_dir / "original.mkv"),
            ],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
        )
        processes.append(recorder)

        epoch = time.monotonic()
        for action in replay["actions"]:
            delay = epoch + action["at_ms"] / 1000.0 - time.monotonic()
            if delay > 0:
                time.sleep(delay)
            actual = round((time.monotonic() - epoch) * 1000.0, 3)
            kind = action["type"]
            if kind == "pointer":
                send_pointer(stage_x + action["x"], stage_y + action["y"])
            elif kind in {"button_down", "button_up"}:
                send_mouse_button(action["button"], kind == "button_down")
            elif kind == "key":
                send_key(action["key"])
            elif kind == "checkpoint":
                png = job_dir / f"{action['id']}.png"
                subprocess.run(
                    [
                        "ffmpeg",
                        "-v",
                        "error",
                        "-y",
                        "-f",
                        "gdigrab",
                        "-draw_mouse",
                        "0",
                        "-offset_x",
                        str(stage_x),
                        "-offset_y",
                        str(stage_y),
                        "-video_size",
                        f"{width}x{height}",
                        "-i",
                        "desktop",
                        "-frames:v",
                        "1",
                        str(png),
                    ],
                    check=True,
                )
                checkpoints.append({
                    "id": action["id"],
                    "at_ms": actual,
                    "path": png.name,
                    "sha256": sha256_file(png),
                    "semantic_status": "unobserved",
                })
                result["loaded_modules"] = {
                    **result.get("loaded_modules", {}),
                    **query_loaded_modules(proc.pid),
                }
            performed.append({**action, "actual_at_ms": actual})

        delay = epoch + replay["duration_ms"] / 1000.0 - time.monotonic()
        if delay > 0:
            time.sleep(delay)

        result["loaded_modules"] = {
            **result.get("loaded_modules", {}),
            **query_loaded_modules(proc.pid),
        }
        if recorder.poll() is None:
            try:
                if recorder.stdin:
                    recorder.stdin.write(b"q\n")
                    recorder.stdin.flush()
                    recorder.stdin.close()
                recorder.wait(timeout=15)
            except (OSError, subprocess.TimeoutExpired):
                recorder.terminate()
                try:
                    recorder.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    recorder.kill()

        if wasapi_proc is not None:
            try:
                audio_stop.write_text("stop\n", encoding="ascii")
                wasapi_proc.wait(timeout=10)
            except (OSError, subprocess.TimeoutExpired):
                wasapi_proc.terminate()
                try:
                    wasapi_proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    wasapi_proc.kill()

        wav_path = job_dir / "original.wav"
        if not (wav_path.is_file() and wav_path.stat().st_size > 44):
            subprocess.run(
                [
                    "ffmpeg",
                    "-v",
                    "error",
                    "-y",
                    "-i",
                    str(job_dir / "original.mkv"),
                    "-map",
                    "0:a:0",
                    "-c:a",
                    "copy",
                    str(wav_path),
                ],
                check=True,
            )
        probe = json.loads(
            subprocess.run(
                [
                    "ffprobe",
                    "-v",
                    "error",
                    "-count_frames",
                    "-show_streams",
                    "-show_format",
                    "-of",
                    "json",
                    str(job_dir / "original.mkv"),
                ],
                check=True,
                capture_output=True,
                text=True,
            ).stdout
        )
        write_json(job_dir / "media.json", probe)

        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)

        if layout.get("experiment"):
            observed = Path("C:/") / layout["experiment"]["result"]
            if not observed.is_file():
                raise RuntimeError("original engine produced no synthetic experiment result")
            contents = observed.read_text(encoding="ascii")
            if "DIRECTOR64_PROBE_COMPLETE" not in contents:
                raise RuntimeError("original synthetic experiment did not complete")
            (job_dir / "experiment-result.txt").write_text(
                contents.replace("DIRECTOR64_PROBE_COMPLETE\n", ""), encoding="ascii"
            )
            result["experiment_complete"] = True
            result["experiment"] = layout["experiment"]

        result.update({
            "capture_complete": True,
            "media": {
                name: sha256_file(job_dir / name)
                for name in ("original.mkv", "original.wav", "media.json")
            },
        })
    except Exception as error:
        result["error"] = f"{type(error).__name__}: {error}"
    finally:
        for p in reversed(processes):
            if p.poll() is None:
                p.terminate()
                try:
                    p.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    p.kill()
        if mounted_iso is not None:
            subprocess.run(
                [
                    "powershell",
                    "-NoProfile",
                    "-Command",
                    f"Dismount-DiskImage -ImagePath '{mounted_iso}' -ErrorAction SilentlyContinue",
                ],
                check=False,
                timeout=30,
            )
        result["checkpoints"] = checkpoints
        result["actions"] = performed
        if installed.is_dir():
            win_extra, win_shallow = _windows_save_roots()
            result["final_save_hashes"] = snapshot_saves(
                installed, declared_saves, extra_roots=win_extra, shallow_roots=win_shallow
            )
        write_json(job_dir / "capture.json", result)
    return 0 if result["capture_complete"] else 1


def serve(port: int) -> None:
    """Listen on 127.0.0.1 inside Session 1 so SSH callers trigger GUI jobs safely."""

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):  # noqa: N802
            if self.path == "/health":
                payload = json.dumps({
                    "ok": True,
                    "session": os.environ.get("SESSIONNAME", "unknown"),
                    "platform": sys.platform,
                }).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(payload)
                return
            self.send_response(404)
            self.end_headers()

        def do_POST(self):  # noqa: N802
            if self.path != "/run":
                self.send_response(404)
                self.end_headers()
                return
            length = int(self.headers.get("Content-Length", "0"))
            body = json.loads(self.rfile.read(length).decode("utf-8"))
            job = Path(body["job_dir"])
            script = Path(__file__).resolve()
            comp = subprocess.run([sys.executable, str(script), "--job", str(job)], check=False)
            rc = comp.returncode
            payload = json.dumps({"returncode": rc, "capture": str(job / "capture.json")}).encode()
            self.send_response(200 if rc == 0 else 500)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(payload)

        def log_message(self, format, *args):  # noqa: A002
            return

    HTTPServer(("127.0.0.1", port), Handler).serve_forever()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--job", type=Path, help="Execute a single staged capture job")
    parser.add_argument("--serve", action="store_true", help="Serve Session 1 jobs on loopback")
    parser.add_argument("--port", type=int, default=18640)
    args = parser.parse_args()
    if args.serve:
        serve(args.port)
        return 0
    if args.job:
        return run_job(args.job)
    parser.error("specify --job PATH or --serve")
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
