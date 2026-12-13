"""Layer-2 headless Mesa OpenGL ES 3.0 vs CPU compositor parity checker.

Builds a native Linux runner (`tools/director/gles_parity.c`) linking the real
game runtime + the real Android GLES3 compositor (`platforms/android/jni/gl_renderer.c`)
against system Mesa `libEGL` + `libGLESv2`, drives it across authored journeys,
visual routes, and BFS-explored rooms, and compares every GPU-composited and
GPU-presented frame pixel-for-pixel against a pure-CPU reference compositor.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
from dataclasses import asdict, dataclass, field
from pathlib import Path

from ..project import GameSpec, repository
from ..runtime_build import (
    COMMON_CFLAGS,
    profile_header,
    runtime_flags,
    runtime_sources,
    webp_decoder_sources,
)
from .scan import rgba_to_rgb, save_rgb_png


@dataclass
class ParityMismatch:
    context: str
    movie: str
    frame: int
    tick: int
    gpu_rendered: bool
    scene_mismatched: int
    scene_max_diff: int
    present_mismatched: int
    present_max_diff: int
    rect: list[int]
    first_xy: list[int]
    first_cpu: str
    first_gpu: str
    sprites: list[str] = field(default_factory=list)
    artifacts: dict[str, str] = field(default_factory=dict)

    def to_dict(self) -> dict:
        return asdict(self)


def make_diff_rgb(
    cpu_rgba: bytes, gpu_rgba: bytes, width: int, height: int, scale: int = 8
) -> bytes:
    """Build an amplified RGB diff heatmap highlighting CPU vs GPU pixel differences."""
    n = width * height
    out = bytearray(n * 3)
    for i in range(n):
        o4 = i * 4
        o3 = i * 3
        dr = abs(cpu_rgba[o4] - gpu_rgba[o4])
        dg = abs(cpu_rgba[o4 + 1] - gpu_rgba[o4 + 1])
        db = abs(cpu_rgba[o4 + 2] - gpu_rgba[o4 + 2])
        mx = max(dr, dg, db)
        if mx > 1:
            out[o3] = min(255, dr * scale + 64)
            out[o3 + 1] = min(255, dg * scale)
            out[o3 + 2] = min(255, db * scale + 64)
        else:
            # Dimmed grayscale backdrop so diff location is immediately legible.
            luma = (cpu_rgba[o4] * 30 + cpu_rgba[o4 + 1] * 59 + cpu_rgba[o4 + 2] * 11) // 400
            out[o3] = luma
            out[o3 + 1] = luma
            out[o3 + 2] = luma
    return bytes(out)


def _hash_files(root: Path, paths: list[str]) -> str:
    h = hashlib.sha256()
    for rel in sorted(paths):
        p = root / rel
        if p.is_file():
            h.update(rel.encode("utf-8"))
            h.update(b"\0")
            h.update(p.read_bytes())
    return h.hexdigest()[:16]


def _ensure_libwebp(root: Path, cc: str) -> Path:
    """Compile and cache vendored libwebp decoder once for native host parity builds."""
    webp_dir = root / "build/tools/gpu-parity/webp"
    webp_dir.mkdir(parents=True, exist_ok=True)
    archive = webp_dir / "libwebp.a"
    stamp = webp_dir / "stamp.txt"
    srcs = webp_decoder_sources(root)
    sig = _hash_files(root, srcs)
    if archive.is_file() and stamp.is_file() and stamp.read_text(encoding="utf-8").strip() == sig:
        return archive
    objs: list[Path] = []
    for src in srcs:
        obj = webp_dir / (src.replace("/", "_") + ".o")
        subprocess.run(
            [cc, "-O1", "-w", "-Ithird_party/libwebp", "-c", src, "-o", str(obj)],
            cwd=root,
            check=True,
        )
        objs.append(obj)
    archive.unlink(missing_ok=True)
    subprocess.run(["ar", "rcs", str(archive), *(str(o) for o in objs)], cwd=root, check=True)
    stamp.write_text(sig + "\n", encoding="utf-8")
    return archive


def build_parity_runner(game: GameSpec) -> Path:
    """Build (or reuse cached) native headless Mesa GLES3 vs CPU parity binary for `game`."""
    root = game.root
    cc = os.environ.get("CC", "cc")
    webp_a = _ensure_libwebp(root, cc)

    out_dir = game.work / "gpu-parity"
    gen_dir = out_dir / "gen"
    gen_dir.mkdir(parents=True, exist_ok=True)
    header = profile_header(game)
    header_path = gen_dir / "game_profile.h"
    if not header_path.is_file() or header_path.read_text(encoding="utf-8") != header:
        header_path.write_text(header, encoding="utf-8")

    webp_set = set(webp_decoder_sources(root))
    engine_srcs = [
        s
        for s in runtime_sources(game)
        if s not in webp_set and s != "runtime/session/web_runtime.c"
    ]
    extra_srcs = [
        "platforms/android/jni/gl_renderer.c",
        "platforms/android/jni/json.c",
        "tools/director/gles_parity.c",
    ]
    all_srcs = [*engine_srcs, *extra_srcs]
    binary = out_dir / "gles-parity"
    stamp = out_dir / "stamp.txt"

    sig_inputs = [
        *all_srcs,
        "runtime/session/web_runtime.c",
        "platforms/android/jni/gl_renderer.h",
        "platforms/android/jni/json.h",
        "runtime/compositor/compositor.h",
        "runtime/director/director.h",
    ]
    sig = (
        _hash_files(root, sig_inputs)
        + ":"
        + hashlib.sha256(header.encode("utf-8")).hexdigest()[:12]
    )
    if binary.is_file() and stamp.is_file() and stamp.read_text(encoding="utf-8").strip() == sig:
        return binary

    flags = [f for f in runtime_flags(game, out_dir) if f not in ("-O2",)]
    # Compile objects individually into out_dir/objs for fast incremental rebuilds.
    obj_dir = out_dir / "objs"
    obj_dir.mkdir(parents=True, exist_ok=True)
    objs: list[str] = []
    for src in all_srcs:
        obj = obj_dir / (src.replace("/", "_") + ".o")
        cmd = [
            cc,
            *COMMON_CFLAGS,
            *(f for f in flags if f not in COMMON_CFLAGS),
            "-O1",
            "-DDIRECTOR64_GL_HEADLESS=1",
            "-Iplatforms/android/jni",
            "-c",
            src,
            "-o",
            str(obj),
        ]
        res = subprocess.run(cmd, cwd=root, capture_output=True, text=True)
        if res.returncode != 0:
            raise RuntimeError(f"failed compiling {src}:\n{res.stderr}")
        objs.append(str(obj))

    link = subprocess.run(
        [cc, *objs, str(webp_a), "-lEGL", "-lGLESv2", "-lz", "-lm", "-o", str(binary)],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if link.returncode != 0:
        raise RuntimeError(f"failed linking gles-parity:\n{link.stderr}")
    stamp.write_text(sig + "\n", encoding="utf-8")
    return binary


def _state_line(stdout) -> str:
    while True:
        line = stdout.readline()
        if not line:
            return ""
        s = line.strip()
        if s.startswith("{"):
            return s


class ParitySession:
    """RPC client for the native headless Mesa GLES3 parity binary."""

    def __init__(self, binary: Path, site_dir: Path, width: int, height: int) -> None:
        self.width = width
        self.height = height
        env = dict(os.environ)
        env["LIBGL_ALWAYS_SOFTWARE"] = "1"
        # Spool stderr to an unlinked temp file instead of an undrained PIPE so
        # verbose native traces can never fill the 64 KiB pipe buffer and deadlock.
        self._stderr = tempfile.TemporaryFile(  # noqa: SIM115
            mode="w+t", encoding="utf-8", errors="replace"
        )
        self.proc = subprocess.Popen(
            [str(binary), str(site_dir), "1"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._stderr,
            text=True,
            env=env,
        )
        assert self.proc.stdin is not None and self.proc.stdout is not None
        boot = _state_line(self.proc.stdout)
        if not boot:
            err = self._read_stderr()
            raise RuntimeError(f"gles-parity failed to boot:\n{err[-800:]}")
        self.last_state: dict = json.loads(boot)
        stage = self.last_state.get("stage")
        if isinstance(stage, list) and len(stage) == 2:
            self.width = int(stage[0])
            self.height = int(stage[1])

    def _read_stderr(self) -> str:
        self._stderr.flush()
        self._stderr.seek(0)
        return self._stderr.read()

    def cmd(self, line: str) -> dict:
        assert self.proc.stdin is not None and self.proc.stdout is not None
        self.proc.stdin.write(line + "\n")
        self.proc.stdin.flush()
        resp = _state_line(self.proc.stdout)
        if not resp:
            err = self._read_stderr()
            raise RuntimeError(f"gles-parity exited on {line!r}:\n{err[-800:]}")
        data = json.loads(resp)
        if "movie" in data and "frame" in data and "gpu_rendered" not in data:
            self.last_state = data
        return data

    def state(self) -> dict:
        return self.cmd("state")

    def sprites(self) -> list[dict]:
        return list(self.cmd("sprites").get("sprites", ()))

    def step(self, ticks: int, x: int = 0, y: int = 0, down: int = 0) -> dict:
        return self.cmd(f"step {ticks} {x} {y} {down}")

    def click(self, x: int, y: int, settle: int = 60) -> dict:
        self.step(1, x, y, 0)
        self.step(1, x, y, 1)
        st = self.step(1, x, y, 0)
        if settle > 0:
            st = self.step(settle, x, y, 0)
        return st

    def click_sprite(self, channel: int, settle: int = 60) -> dict:
        pt = self.cmd(f"point {channel}").get("point")
        if pt:
            x, y = int(pt[0]), int(pt[1])
            return self.click(x, y, settle=settle)
        return self.step(max(1, settle))

    def check_parity(
        self,
        context: str,
        *,
        tol: int = 1,
        px: int = 0,
        py: int = 0,
        shown: bool = False,
        mismatch_dir: Path | None = None,
    ) -> ParityMismatch | None:
        safe = "".join(c if c.isalnum() or c in "-_" else "_" for c in context)[:80]
        prefix = str(mismatch_dir / safe) if mismatch_dir else ""
        if mismatch_dir:
            mismatch_dir.mkdir(parents=True, exist_ok=True)
        cmd = f"parity {tol} {px} {py} {1 if shown else 0}"
        if prefix:
            cmd += f" {prefix}"
        res = self.cmd(cmd)
        if res["scene_mismatched"] == 0 and res["present_mismatched"] == 0:
            return None
        rect = list(res["scene_rect"])
        overlapping: list[str] = []
        if rect[2] > rect[0] and rect[3] > rect[1]:
            for sp in self.sprites():
                if not sp.get("visible", True):
                    continue
                sl, st, sr, sb = sp.get("rect", (0, 0, 0, 0))
                if sl < rect[2] and sr > rect[0] and st < rect[3] and sb > rect[1]:
                    overlapping.append(f"ch{sp['channel']}:{sp.get('name') or sp.get('member')}")
        artifacts: dict[str, str] = {}
        if prefix:
            cpu_raw_p = Path(f"{prefix}_cpu.rgba")
            gpu_raw_p = Path(f"{prefix}_gpu.rgba")
            if cpu_raw_p.is_file() and gpu_raw_p.is_file():
                cpu_raw = cpu_raw_p.read_bytes()
                gpu_raw = gpu_raw_p.read_bytes()
                cpu_png = Path(f"{prefix}_cpu.png")
                gpu_png = Path(f"{prefix}_gpu.png")
                diff_png = Path(f"{prefix}_diff.png")
                save_rgb_png(
                    cpu_png,
                    self.width,
                    self.height,
                    rgba_to_rgb(cpu_raw, self.width, self.height),
                )
                save_rgb_png(
                    gpu_png,
                    self.width,
                    self.height,
                    rgba_to_rgb(gpu_raw, self.width, self.height),
                )
                save_rgb_png(
                    diff_png,
                    self.width,
                    self.height,
                    make_diff_rgb(cpu_raw, gpu_raw, self.width, self.height),
                )
                cpu_raw_p.unlink(missing_ok=True)
                gpu_raw_p.unlink(missing_ok=True)
                artifacts = {
                    "cpu": str(cpu_png),
                    "gpu": str(gpu_png),
                    "diff": str(diff_png),
                }
        return ParityMismatch(
            context=context,
            movie=str(res["movie"]),
            frame=int(res["frame"]),
            tick=int(res["tick"]),
            gpu_rendered=bool(res["gpu_rendered"]),
            scene_mismatched=int(res["scene_mismatched"]),
            scene_max_diff=int(res["scene_max_diff"]),
            present_mismatched=int(res["present_mismatched"]),
            present_max_diff=int(res["present_max_diff"]),
            rect=rect,
            first_xy=list(res["first_xy"]),
            first_cpu=str(res["first_cpu"]),
            first_gpu=str(res["first_gpu"]),
            sprites=overlapping[:12],
            artifacts=artifacts,
        )

    def close(self) -> None:
        if self.proc.poll() is None:
            try:
                assert self.proc.stdin is not None
                self.proc.stdin.write("quit\n")
                self.proc.stdin.flush()
                self.proc.wait(timeout=3)
            except Exception:
                self.proc.kill()
                self.proc.wait(timeout=3)
        self._stderr.close()


def _matches_expect(state: dict, expect: dict) -> bool:
    for k, want in expect.items():
        got = state.get(k)
        if isinstance(want, dict):
            if "gte" in want and not (isinstance(got, int | float) and got >= want["gte"]):
                return False
            if "lte" in want and not (isinstance(got, int | float) and got <= want["lte"]):
                return False
            if "ne" in want and got == want["ne"]:
                return False
        elif got != want:
            return False
    return True


def _run_route_step(session: ParitySession, step: dict) -> None:
    if "when" in step and not _matches_expect(session.last_state, step["when"]):
        return
    if "command" in step:
        session.cmd(str(step["command"]))
    elif "idle" in step or "step" in step:
        session.step(int(step.get("idle", step.get("step", 0))))
    elif "sprite" in step:
        session.click_sprite(int(step["sprite"]), settle=int(step.get("settle", 60)))
    elif "click" in step:
        x, y = step["click"]
        session.click(int(x), int(y), settle=int(step.get("settle", 60)))
    if "wait" in step:
        target = step["wait"]
        limit = int(step.get("ticks", 6000))
        elapsed = 0
        while elapsed < limit and not _matches_expect(session.last_state, target):
            chunk = min(60, limit - elapsed)
            session.step(chunk)
            elapsed += chunk


def _discover_hotspots(session: ParitySession) -> list[tuple[int, int, str]]:
    base = session.step(1, 2, 2, 0).get("cursor", {}).get("hash")
    candidates: list[tuple[int, int, str]] = []
    seen: list[tuple[int, int]] = []
    for sp in session.sprites():
        if not sp.get("visible", True):
            continue
        left, top, right, bottom = sp.get("rect", (0, 0, 0, 0))
        w, h = right - left, bottom - top
        if w < 12 or h < 12 or w * h > (session.width * session.height) * 0.55:
            continue
        cx, cy = (
            max(4, min(session.width - 5, (left + right) // 2)),
            max(4, min(session.height - 5, (top + bottom) // 2)),
        )
        if any(abs(cx - px) < 28 and abs(cy - py) < 28 for px, py in seen):
            continue
        cur = session.step(1, cx, cy, 0).get("cursor", {}).get("hash")
        if cur != base:
            seen.append((cx, cy))
            candidates.append((cx, cy, f"ch{sp['channel']}:{sp.get('name') or sp.get('member')}"))
    for gy in range(80, session.height - 60, 80):
        for gx in range(80, session.width - 60, 80):
            if any(abs(gx - px) < 40 and abs(gy - py) < 40 for px, py in seen):
                continue
            cur = session.step(1, gx, gy, 0).get("cursor", {}).get("hash")
            if cur != base:
                seen.append((gx, gy))
                candidates.append((gx, gy, f"grid_{gx}_{gy}"))
    return candidates


def run_gpu_parity(
    game: GameSpec,
    *,
    output_dir: Path | None = None,
    tol: int = 3,
    sample_frames: int = 8,
    sample_stride: int = 4,
    explore: bool = True,
    max_rooms: int = 12,
) -> dict:
    """Run headless Mesa GLES3 vs CPU parity checks across all routes and explored rooms."""
    site_dir = game.dist / "web"
    if not (site_dir / "build.json").exists():
        raise ValueError(
            f"missing web build at {site_dir}; run `director64 web --game {game.slug}` first"
        )
    build = json.loads((site_dir / "build.json").read_text(encoding="utf-8"))
    stage_w = int(build["game"].get("stage_width") or build["game"].get("width") or 800)
    stage_h = int(build["game"].get("stage_height") or build["game"].get("height") or 600)

    binary = build_parity_runner(game)
    out_dir = output_dir or (game.work / "gpu-parity")
    out_dir.mkdir(parents=True, exist_ok=True)
    mismatch_dir = out_dir / "mismatches"

    routes: list[tuple[str, list[dict]]] = []
    jpath = repository() / "games" / game.slug / "journeys.json"
    if jpath.exists():
        jdata = json.loads(jpath.read_text(encoding="utf-8"))
        for j in jdata.get("journeys", ()):
            if j.get("steps"):
                routes.append((f"journey:{j['name']}", list(j["steps"])))
    for vpath in sorted((repository() / "games" / game.slug).glob("visual*.json")):
        vdata = json.loads(vpath.read_text(encoding="utf-8"))
        if vdata.get("steps"):
            routes.append((f"route:{vpath.stem}", list(vdata["steps"])))
    if not routes:
        routes.append(("boot", [{"step": 180, "label": "boot"}]))

    visited_movies: set[str] = set()
    mismatches: list[ParityMismatch] = []
    checks_run = 0
    gpu_frames = 0

    def _sample_parity(sess: ParitySession, ctx: str, *, include_cursor: bool = True) -> None:
        nonlocal checks_run, gpu_frames
        st = sess.state()
        visited_movies.add(str(st.get("movie", "")))
        for k in range(sample_frames):
            if k > 0:
                sess.step(sample_stride)
            shown = include_cursor and (k == sample_frames - 1)
            px, py = (sess.width // 2, sess.height // 2) if shown else (0, 0)
            m = sess.check_parity(
                f"{ctx}_f{k}" + ("_cursor" if shown else ""),
                tol=tol,
                px=px,
                py=py,
                shown=shown,
                mismatch_dir=mismatch_dir,
            )
            checks_run += 1
            if m is not None:
                if m.gpu_rendered:
                    gpu_frames += 1
                mismatches.append(m)
                break  # Record first divergence per window to avoid flooding disk.
            gpu_frames += 1

    # 1. Replay all authored journeys & visual routes, recording shortest step
    # prefixes to every distinct movie reached so BFS explores intermediate hubs.
    seed_prefixes: dict[str, list[dict]] = {}
    entry_movie = str(build["game"].get("entry_movie", ""))
    for rname, steps in routes:
        sess = ParitySession(binary, site_dir, stage_w, stage_h)
        try:
            for idx, step in enumerate(steps):
                _run_route_step(sess, step)
                cur_movie = str(sess.last_state.get("movie", ""))
                if cur_movie:
                    visited_movies.add(cur_movie)
                    prefix = list(steps[: idx + 1])
                    if cur_movie not in seed_prefixes or len(prefix) < len(
                        seed_prefixes[cur_movie]
                    ):
                        seed_prefixes[cur_movie] = prefix
                if "label" in step:
                    _sample_parity(sess, f"{rname}/{step['label']}")
        finally:
            sess.close()

    # 2. BFS room exploration (same multi-prefix depth-3 room discovery as scan.py).
    if explore and routes:

        def _click_wait_movie(sess: ParitySession, px: int, py: int, src: str) -> str | None:
            sess.click(px, py, settle=120)
            if sess.last_state.get("movie") == src:
                sess.step(600)
                sess.click(px, py, settle=96)
            for _ in range(15):
                st = sess.step(60)
                if st.get("movie") != src:
                    return str(st.get("movie", ""))
            return None

        def _boot_to(
            sess: ParitySession,
            prelude_steps: list[dict],
            path: list[tuple[int, int, str]],
        ) -> str:
            for step in prelude_steps:
                _run_route_step(sess, step)
            cur = str(sess.state().get("movie", ""))
            for px, py, _lbl in path:
                nxt = _click_wait_movie(sess, px, py, cur)
                if not nxt:
                    return ""
                sess.step(1800)
                cur = str(sess.state().get("movie", ""))
            return cur

        queue: list[tuple[list[dict], list[tuple[int, int, str]], str]] = []
        explored_movies: set[str] = set()
        entry_upper = entry_movie.upper()
        seeds = list(seed_prefixes.items())
        skip_stems = {entry_upper, "START", "INTRO", "LOGIN", "VORSPANN", "CHECK", "TIVINTRO"}
        non_entry = [
            (m, p)
            for m, p in seeds
            if m.upper().removesuffix(".DXR").removesuffix(".DIR") not in skip_stems
        ]
        for smovie, sprefix in reversed(non_entry or seeds):
            explored_movies.add(smovie)
            queue.append((sprefix, [], smovie))

        explored = 0
        attempts = 0
        max_attempts = max(24, max_rooms * 3)
        while queue and explored < max_rooms and attempts < max_attempts:
            base_prelude, base_path, base_movie = queue.pop(0)
            if len(base_path) >= 3:
                continue
            disc = ParitySession(binary, site_dir, stage_w, stage_h)
            try:
                if _boot_to(disc, base_prelude, base_path) != base_movie:
                    continue
                hotspots = _discover_hotspots(disc)
            finally:
                disc.close()

            for hx, hy, hlabel in hotspots:
                if explored >= max_rooms or attempts >= max_attempts:
                    break
                attempts += 1
                sess = ParitySession(binary, site_dir, stage_w, stage_h)
                try:
                    if _boot_to(sess, base_prelude, base_path) != base_movie:
                        continue
                    room = _click_wait_movie(sess, hx, hy, base_movie)
                    if not room or room in explored_movies:
                        continue
                    explored_movies.add(room)
                    visited_movies.add(room)
                    explored += 1
                    queue.append((base_prelude, [*base_path, (hx, hy, hlabel)], room))
                    _sample_parity(sess, f"explore/{room}:entry")
                    sess.step(1800)
                    _sample_parity(sess, f"explore/{room}:active")
                    spots = _discover_hotspots(sess)
                    for rx, ry, rlabel in spots[:2]:
                        sess.click(rx, ry, settle=120)
                        if sess.last_state.get("movie") != room:
                            break
                        _sample_parity(sess, f"explore/{room}/{rlabel}:play")
                finally:
                    sess.close()

    report = {
        "game": game.slug,
        "tolerance": tol,
        "visited_movies": sorted(m for m in visited_movies if m),
        "checks_run": checks_run,
        "mismatch_count": len(mismatches),
        "mismatches": [m.to_dict() for m in mismatches],
    }
    (out_dir / "gpu-parity-report.json").write_text(
        json.dumps(report, indent=2) + "\n", encoding="utf-8"
    )
    return report


def main(game: GameSpec, argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="director64 gpu-parity")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--tol", type=int, default=3)
    parser.add_argument("--sample-frames", type=int, default=8)
    parser.add_argument("--sample-stride", type=int, default=4)
    parser.add_argument("--no-explore", action="store_true")
    parser.add_argument("--max-rooms", type=int, default=12)
    parser.add_argument("--strict", action="store_true")
    args = parser.parse_args(argv)

    report = run_gpu_parity(
        game,
        output_dir=args.output,
        tol=args.tol,
        sample_frames=args.sample_frames,
        sample_stride=args.sample_stride,
        explore=not args.no_explore,
        max_rooms=args.max_rooms,
    )
    print(
        f"{game.slug}: GLES3 vs CPU parity checked {report['checks_run']} frame(s) across "
        f"{len(report['visited_movies'])} movie(s) ({', '.join(report['visited_movies'])}) — "
        f"{report['mismatch_count']} mismatch(es) (tol={report['tolerance']})"
    )
    for m in report["mismatches"]:
        print(
            f"  [DIFF] {m['movie']} f{m['frame']} ({m['context']}): "
            f"scene={m['scene_mismatched']}px (max={m['scene_max_diff']}) "
            f"present={m['present_mismatched']}px (max={m['present_max_diff']}) "
            f"rect={m['rect']} sprites={m['sprites'][:5]}"
        )
    out = (args.output or (game.work / "gpu-parity")) / "gpu-parity-report.json"
    print(f"report: {out}")
    if args.strict and report["mismatch_count"] > 0:
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main(GameSpec.load(sys.argv[1]), sys.argv[2:]))
