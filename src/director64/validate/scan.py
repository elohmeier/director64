"""Automated Layer-1 glitch scanner for Director64 ports.

Drives the web probe (platforms/web/node/probe.mjs) across a game's authored
journeys, visual routes, and automated hotspot/room exploration while running
general, game-agnostic anomaly detectors:

1. Conversion audit: summarizes model.json problems and approximations.
2. Script-error watchdog: tracks every new script alert without aborting early.
3. Film-loop oscillation detector: catches A->B->A film_frame ping-pong
   (e.g. leaked/competing film-loop controllers fighting over a sprite channel).
4. Sprite & pixel flicker detector: catches 1-2 tick sprite visibility/member
   dropouts and tiled pixel A->B->A oscillations across consecutive ticks.
5. Transition flash detector: catches single/two-tick brightness or full-frame
   flashes during movie switches and large frame jumps.
6. Lifecycle leak detector: tracks object_handles, heap_bytes, and revisit
   deltas across room round-trips (A -> B -> A).
"""

from __future__ import annotations

import argparse
import json
import os
import struct
import subprocess
import tempfile
import zlib
from collections import Counter
from dataclasses import dataclass, field
from datetime import datetime
from pathlib import Path

from ..project import GameSpec, repository
from .probe import state_line

GRID_COLS = 8
GRID_ROWS = 6


@dataclass(frozen=True)
class GlitchFinding:
    kind: str
    severity: str
    movie: str
    frame: int
    context: str
    summary: str
    details: dict = field(default_factory=dict)

    def to_dict(self) -> dict:
        return {
            "kind": self.kind,
            "severity": self.severity,
            "movie": self.movie,
            "frame": self.frame,
            "context": self.context,
            "summary": self.summary,
            "details": self.details,
        }


def save_rgb_png(path: Path, width: int, height: int, rgb: bytes) -> None:
    """Write an uncompressed/zlib RGB PNG without requiring Pillow."""

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    stride = width * 3
    rows = b"".join(b"\x00" + rgb[y * stride : (y + 1) * stride] for y in range(height))
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    payload = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(rows, 3))
        + chunk(b"IEND", b"")
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(payload)


def rgba_to_rgb(raw: bytes, width: int, height: int) -> bytes:
    """Strip alpha from tightly packed RGBA8888 stage pixels."""
    out = bytearray(width * height * 3)
    src = memoryview(raw)
    out[0::3] = src[0::4]
    out[1::3] = src[1::4]
    out[2::3] = src[2::4]
    return bytes(out)


def audit_conversion(model_path: Path) -> list[GlitchFinding]:
    """Summarize problems and non-font approximations from model.json."""
    if not model_path.exists():
        return []
    model = json.loads(model_path.read_text(encoding="utf-8"))
    findings: list[GlitchFinding] = []
    problems = model.get("problems") or []
    if problems:
        findings.append(
            GlitchFinding(
                kind="conversion_problem",
                severity="error",
                movie="*",
                frame=0,
                context="conversion",
                summary=f"{len(problems)} conversion problem(s) in model.json",
                details={"count": len(problems), "sample": problems[:10]},
            )
        )
    approx = model.get("approximations") or []
    counts = Counter((item.get("kind", "unknown"), item.get("detail", "")) for item in approx)
    for (kind, detail), count in counts.most_common():
        if kind in ("unavailable-source-font", "film-pose-trim"):
            continue
        severity = "warning" if kind in ("text-layout",) else "error"
        if kind == "bitmap-without-pixel-data" or kind == "film-loop-mutable-placeholder":
            severity = "warning"
        sample = [
            item for item in approx if item.get("kind") == kind and item.get("detail", "") == detail
        ][:5]
        label = f"{kind} ({detail})" if detail else kind
        findings.append(
            GlitchFinding(
                kind="conversion_approximation",
                severity=severity,
                movie="*",
                frame=0,
                context="conversion",
                summary=f"{count}x {label}",
                details={"approx_kind": kind, "detail": detail, "count": count, "sample": sample},
            )
        )
    return findings


def _eval_stream_expr(expr: object, *, limit: int = 64) -> list[str] | None:
    """Statically expand a bounded sound_playfile path expression into candidate strings."""
    if not isinstance(expr, list) or not expr:
        return None
    tag = expr[0]
    if tag == "string" and len(expr) == 2 and isinstance(expr[1], str):
        return [expr[1]]
    if tag == "number" and len(expr) == 2 and isinstance(expr[1], (int, float)):
        val = expr[1]
        return [str(int(val)) if val == int(val) else str(val)]
    if tag == "binary" and len(expr) == 4 and expr[1] == "&":
        left = _eval_stream_expr(expr[2], limit=limit)
        right = _eval_stream_expr(expr[3], limit=limit)
        if not left or not right or len(left) * len(right) > limit:
            return None
        return [a + b for a in left for b in right]
    if (
        tag == "call"
        and len(expr) == 3
        and isinstance(expr[1], str)
        and expr[1].lower() == "random"
    ):
        args = expr[2]
        if not isinstance(args, list):
            return None
        nums: list[int] = []
        for arg in args:
            if (isinstance(arg, list) and len(arg) == 2 and arg[0] == "number"
                    and isinstance(arg[1], (int, float))):
                nums.append(int(arg[1]))
            else:
                return None
        if len(nums) == 1 and 1 <= nums[0] <= limit:
            return [str(i) for i in range(1, nums[0] + 1)]
        if len(nums) == 2:
            lo, hi = min(nums[0], nums[1]), max(nums[0], nums[1])
            if hi - lo + 1 <= limit:
                return [str(i) for i in range(lo, hi + 1)]
    return None


def _resolve_virtual_stream(
    raw: str,
    movie_dir: list[str],
    *,
    stream_paths: bool,
) -> str | None:
    """Resolve an authored sound playFile path to its lowercase stream-pack key."""
    path = raw.strip()
    if not path:
        return None
    if stream_paths:
        is_relative = path.startswith("@") or (
            ":" not in path and not path.startswith(("/", "\\"))
        )
        if is_relative:
            parts = list(movie_dir)
            rest = path[1:] if path.startswith("@") else path
            if path.startswith("@") and rest.startswith((":", "/", "\\")):
                rest = rest[1:]
            # Consecutive ':' walk up one parent directory each (Director `@::...`).
            while rest.startswith(":"):
                if not parts:
                    return None
                parts.pop()
                rest = rest[1:]
            tokens = [t for t in rest.replace("\\", "/").replace(":", "/").split("/") if t]
            if not tokens:
                return None
            parts.extend(tokens)
            virtual = "/".join(parts)
        else:
            tokens = [t for t in path.replace("\\", "/").replace(":", "/").split("/") if t]
            if not tokens:
                return None
            virtual = "/".join(tokens)
    else:
        tokens = [t for t in path.replace("\\", "/").replace(":", "/").split("/") if t]
        if not tokens:
            return None
        virtual = f"{tokens[-2]}/{tokens[-1]}" if len(tokens) >= 2 else f"/{tokens[-1]}"
    dot = virtual.rfind(".")
    slash = virtual.rfind("/")
    if dot > slash:
        virtual = virtual[:dot]
    return virtual.lower()


def audit_program_streams(
    program_path: Path,
    streams_path: Path,
    model_path: Path | None = None,
    *,
    media_root: str = "",
    stream_paths: bool = False,
    plan_path: Path | None = None,
) -> list[GlitchFinding]:
    """Statically verify expandable sound_playfile targets against streams.json."""
    if not program_path.is_file() or not streams_path.is_file():
        return []
    program = json.loads(program_path.read_text(encoding="utf-8"))
    streams = {k.lower() for k in json.loads(streams_path.read_text(encoding="utf-8"))}
    movie_dirs: dict[str, list[str]] = {}
    root_parts = [p.lower() for p in media_root.replace("\\", "/").split("/") if p]

    def _register_dir(name: str, rel: str) -> None:
        if not name or not rel:
            return
        norm = rel.replace("\\", "/")
        if "/extracted/" in norm:
            norm = norm.split("/extracted/", 1)[1]
        parts = [p for p in norm.split("/") if p][:-1]
        if root_parts and [p.lower() for p in parts[: len(root_parts)]] == root_parts:
            parts = parts[len(root_parts) :]
        if parts or name not in movie_dirs:
            movie_dirs[name] = parts
        stem = Path(name).stem.upper()
        if stem and (parts or stem not in movie_dirs):
            movie_dirs[stem] = parts
        if parts:
            movie_dirs[f"{'__'.join(parts).upper()}__{name}"] = parts
            movie_dirs[f"{parts[-1].upper()}__{name}"] = parts
            if stem:
                movie_dirs[f"{'__'.join(parts).upper()}__{stem}"] = parts
                movie_dirs[f"{parts[-1].upper()}__{stem}"] = parts

    if model_path and model_path.is_file():
        model = json.loads(model_path.read_text(encoding="utf-8"))
        for mv in model.get("movies", ()):
            _register_dir(
                str(mv.get("name", "")).upper(),
                str(mv.get("sourceName") or mv.get("path") or mv.get("file") or ""),
            )
    if plan_path is None:
        for candidate_plan in (
            program_path.parent / "conversion" / "analysis" / "dumps" / "plan.json",
            program_path.parent / "analysis" / "dumps" / "plan.json",
        ):
            if candidate_plan.is_file():
                plan_path = candidate_plan
                break
    if plan_path and plan_path.is_file():
        plan = json.loads(plan_path.read_text(encoding="utf-8"))
        for entry in plan.get("dumps", ()):
            inp = str(entry.get("input", ""))
            if inp:
                _register_dir(Path(inp.replace("\\", "/")).name.upper(), inp)

    findings: list[GlitchFinding] = []
    seen: set[tuple[str, str]] = set()

    def walk(node: object, movie: str, handler_name: str, member: int) -> None:
        if isinstance(node, list):
            for item in node:
                walk(item, movie, handler_name, member)
            return
        if not isinstance(node, dict):
            return
        val = node.get("value")
        if (
            node.get("op") == "call"
            and isinstance(val, list)
            and len(val) == 3
            and val[0] == "call"
            and isinstance(val[1], str)
            and val[1].lower() == "sound_playfile"
            and isinstance(val[2], list)
            and len(val[2]) >= 2
        ):
            candidates = _eval_stream_expr(val[2][1])
            if candidates:
                mdir = (
                    movie_dirs.get(movie.upper())
                    or movie_dirs.get(Path(movie).stem.upper())
                    or (movie.split("__")[:-1] if "__" in movie else [])
                )
                missing: list[str] = []
                for raw in candidates:
                    resolved = _resolve_virtual_stream(raw, mdir, stream_paths=stream_paths)
                    if resolved and resolved not in streams:
                        missing.append(resolved)
                if missing:
                    key = (movie, missing[0])
                    if key not in seen:
                        seen.add(key)
                        findings.append(
                            GlitchFinding(
                                kind="missing_stream",
                                severity="warning",
                                movie=movie,
                                frame=0,
                                context=f"static:{movie}:{member}:{handler_name}",
                                summary=(
                                    f"sound playFile target(s) missing from streams.json "
                                    f"at line {node.get('line', 0)}: {', '.join(missing[:6])}"
                                ),
                                details={
                                    "member": member,
                                    "handler": handler_name,
                                    "line": node.get("line", 0),
                                    "missing": missing[:16],
                                },
                            )
                        )
        for v in node.values():
            if isinstance(v, (dict, list)):
                walk(v, movie, handler_name, member)

    for handler in program.get("handlers", ()):
        walk(
            handler.get("body"),
            str(handler.get("movie", "")),
            str(handler.get("name", "")),
            int(handler.get("member", 0)),
        )
    return findings


BUILTIN_CALL_ARITIES: dict[str, frozenset[int]] = {
    "abs": frozenset({1}),
    "add": frozenset({2, 3}),
    "addat": frozenset({3}),
    "addprop": frozenset({3}),
    "alert": frozenset({1, 2}),
    "append": frozenset({2, 3}),
    "atan": frozenset({1, 2}),
    "chars": frozenset({3}),
    "chartonum": frozenset({1}),
    "constrainh": frozenset({2}),
    "constrainv": frozenset({2}),
    "cos": frozenset({1}),
    "cursor": frozenset({1}),
    "delay": frozenset({1}),
    "deleteat": frozenset({2}),
    "deleteone": frozenset({2}),
    "deleteprop": frozenset({2}),
    "duplicate": frozenset({1, 2}),
    "exp": frozenset({1}),
    "findpos": frozenset({2}),
    "findposnear": frozenset({2}),
    "float": frozenset({1}),
    "getaprop": frozenset({2}),
    "getat": frozenset({2}),
    "getlast": frozenset({1}),
    "getone": frozenset({2}),
    "getpos": frozenset({2}),
    "getprop": frozenset({2}),
    "getpropat": frozenset({2}),
    "ilk": frozenset({1, 2}),
    "inflate": frozenset({3}),
    "inside": frozenset({2}),
    "integer": frozenset({1}),
    "intersect": frozenset({2}),
    "ispastcuepoint": frozenset({2}),
    "keypressed": frozenset({1}),
    "length": frozenset({1}),
    "listp": frozenset({1}),
    "log": frozenset({1}),
    "map": frozenset({3}),
    "marker": frozenset({1}),
    "numtochar": frozenset({1}),
    "objectp": frozenset({1}),
    "offset": frozenset({2, 3}),
    "paletteindex": frozenset({1}),
    "point": frozenset({2}),
    "power": frozenset({2}),
    "puppetsound": frozenset({1, 2}),
    "puppetsprite": frozenset({2}),
    "random": frozenset({1, 2}),
    "rect": frozenset({2, 4}),
    "rgb": frozenset({1, 3}),
    "rollover": frozenset({0, 1}),
    "scrollbyline": frozenset({2}),
    "setaprop": frozenset({3}),
    "setat": frozenset({3}),
    "setprop": frozenset({3}),
    "sin": frozenset({1}),
    "sort": frozenset({1}),
    "sound": frozenset({1}),
    "soundbusy": frozenset({1}),
    "sqrt": frozenset({1}),
    "starttimer": frozenset({0}),
    "string": frozenset({1}),
    "stringp": frozenset({1}),
    "symbol": frozenset({1}),
    "symbolp": frozenset({1}),
    "tan": frozenset({1}),
    "union": frozenset({2}),
    "value": frozenset({1}),
    "voidp": frozenset({1}),
    "xtra": frozenset({1}),
}

BUILTIN_METHOD_ARITIES: dict[str, frozenset[int]] = {
    name: BUILTIN_CALL_ARITIES[name]
    for name in (
        "add",
        "addat",
        "addprop",
        "append",
        "deleteat",
        "deleteone",
        "deleteprop",
        "duplicate",
        "findpos",
        "findposnear",
        "getaprop",
        "getat",
        "getlast",
        "getone",
        "getpos",
        "getprop",
        "getpropat",
        "inflate",
        "inside",
        "intersect",
        "ispastcuepoint",
        "map",
        "offset",
        "scrollbyline",
        "setaprop",
        "setat",
        "setprop",
        "sort",
        "union",
    )
}


def audit_builtin_arities(program_path: Path) -> list[GlitchFinding]:
    """Statically verify fixed-arity builtin call and method sites in program.json."""
    if not program_path.is_file():
        return []
    program = json.loads(program_path.read_text(encoding="utf-8"))
    handlers = program.get("handlers", ())
    defined = {str(h.get("name", "")).lower() for h in handlers}
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, str, int]] = set()

    def record(
        movie: str,
        member: int,
        handler_name: str,
        line: int,
        fn: str,
        argc: int,
        allowed: frozenset[int],
    ) -> None:
        key = (movie, line, fn, argc)
        if key in seen:
            return
        seen.add(key)
        expected = ", ".join(str(n) for n in sorted(allowed))
        findings.append(
            GlitchFinding(
                kind="builtin_arity",
                severity="error",
                movie=movie,
                frame=0,
                context=f"static:{movie}:{member}:{handler_name}",
                summary=(
                    f"builtin {fn}() called with {argc} arg(s) at line {line} "
                    f"(runtime allows {expected})"
                ),
                details={
                    "member": member,
                    "handler": handler_name,
                    "line": line,
                    "builtin": fn,
                    "argc": argc,
                    "allowed": sorted(allowed),
                },
            )
        )

    def walk(node: object, movie: str, handler_name: str, member: int, cur_line: int) -> None:
        if isinstance(node, list):
            if (
                len(node) == 3
                and node[0] == "call"
                and isinstance(node[1], str)
                and isinstance(node[2], list)
            ):
                fn = node[1].lower()
                allowed = BUILTIN_CALL_ARITIES.get(fn)
                if allowed is not None and fn not in defined and len(node[2]) not in allowed:
                    record(movie, member, handler_name, cur_line, fn, len(node[2]), allowed)
            elif (
                len(node) == 4
                and node[0] == "method"
                and isinstance(node[1], str)
                and isinstance(node[3], list)
            ):
                fn = node[1].lower()
                allowed = BUILTIN_METHOD_ARITIES.get(fn)
                argc = len(node[3]) + 1
                if allowed is not None and fn not in defined and argc not in allowed:
                    record(movie, member, handler_name, cur_line, fn, argc, allowed)
            for item in node:
                if isinstance(item, (dict, list)):
                    walk(item, movie, handler_name, member, cur_line)
            return
        if isinstance(node, dict):
            ln = int(node.get("line", cur_line)) if isinstance(node.get("line"), int) else cur_line
            for v in node.values():
                if isinstance(v, (dict, list)):
                    walk(v, movie, handler_name, member, ln)

    for handler in handlers:
        walk(
            handler.get("body"),
            str(handler.get("movie", "")),
            str(handler.get("name", "")),
            int(handler.get("member", 0)),
            0,
        )
    return findings


SUPPORTED_THE_PROPERTIES: frozenset[str] = frozenset(
    {
        "abbrdate",
        "actorlist",
        "alerthook",
        "applicationname",
        "applicationpath",
        "centerstage",
        "clickloc",
        "clickon",
        "colordepth",
        "colorqd",
        "commanddown",
        "controldown",
        "currentspritenum",
        "cursor",
        "date",
        "debugplaybackenabled",
        "desktoprectlist",
        "doubleclick",
        "environment",
        "exitlock",
        "floatprecision",
        "frame",
        "framelabel",
        "framepalette",
        "framescript",
        "framesound1",
        "framesound2",
        "frametempo",
        "freeblock",
        "freebytes",
        "globals",
        "idlehandlerperiod",
        "idleloadmode",
        "idleloadtag",
        "idlereadchunksize",
        "itemdelimiter",
        "key",
        "keyboardfocussprite",
        "keycode",
        "keydownscript",
        "keypressed",
        "keyupscript",
        "labellist",
        "lastchannel",
        "lastevent",
        "lastframe",
        "longdate",
        "longtime",
        "machinetype",
        "marker",
        "markerlist",
        "maxinteger",
        "memorysize",
        "milliseconds",
        "mousecast",
        "mousedown",
        "mousedownscript",
        "mouseh",
        "mouseline",
        "mouseloc",
        "mousemember",
        "mouseup",
        "mouseupscript",
        "mousev",
        "movie",
        "moviename",
        "moviepath",
        "movierate",
        "numberofcastlibs",
        "numberofxtras",
        "optiondown",
        "paramcount",
        "pathname",
        "pausestate",
        "platform",
        "preloadeventabort",
        "quicktimepresent",
        "randomseed",
        "result",
        "rightmousedown",
        "rollover",
        "runmode",
        "scoreselection",
        "scriptingxtralist",
        "searchcurrentfolder",
        "searchpath",
        "searchpaths",
        "selend",
        "selstart",
        "shiftdown",
        "shortdate",
        "shorttime",
        "sounddevice",
        "sounddevicelist",
        "soundkeepdevice",
        "soundlevel",
        "stage",
        "stagebottom",
        "stagecolor",
        "stageleft",
        "stageright",
        "stagetop",
        "stilldown",
        "systemdate",
        "ticks",
        "time",
        "timeoutlength",
        "timeoutlist",
        "timeoutscript",
        "timer",
        "usefastquads",
        "windowlist",
        "xtralist",
    }
)

# Authoring-only `the` properties present in dead IDE helper scripts in retail CDs.
AUTHORING_ONLY_THE_PROPERTIES: frozenset[str] = frozenset({"activecastlib"})

SUPPORTED_THE_SETTERS: frozenset[str] = frozenset(
    {
        "actorlist",
        "alerthook",
        "centerstage",
        "colordepth",
        "cursor",
        "debugplaybackenabled",
        "exitlock",
        "floatprecision",
        "idlehandlerperiod",
        "idleloadmode",
        "idleloadtag",
        "idlereadchunksize",
        "itemdelimiter",
        "keyboardfocussprite",
        "keydownscript",
        "keyupscript",
        "mousedownscript",
        "mouseupscript",
        "movierate",
        "preloadeventabort",
        "randomseed",
        "scoreselection",
        "searchcurrentfolder",
        "searchpath",
        "searchpaths",
        "selend",
        "selstart",
        "sounddevice",
        "soundkeepdevice",
        "soundlevel",
        "stagecolor",
        "timeoutlength",
        "timeoutlist",
        "timeoutscript",
        "timer",
        "usefastquads",
        "windowlist",
    }
)

# Authoring-only `set the <prop>` inside dead `beginRecording`/`endRecording` blocks.
AUTHORING_ONLY_THE_SETTERS: frozenset[str] = frozenset({"framelabel"})

SUPPORTED_TYPED_PROPS: dict[str, frozenset[str]] = {
    "castlib": frozenset({"filename", "name", "number", "numberofmembers"}),
    "color": frozenset({"blue", "green", "paletteindex", "red"}),
    "image": frozenset(
        {
            "alphadepth",
            "bitdepth",
            "depth",
            "height",
            "palette",
            "rect",
            "regpoint",
            "usealpha",
            "width",
        }
    ),
    "member": frozenset(
        {
            "alignment",
            "alphadepth",
            "antialias",
            "antialiasthreshold",
            "backcolor",
            "bgcolor",
            "bitdepth",
            "border",
            "bottomspacing",
            "boxdropshadow",
            "boxtype",
            "castlibnum",
            "centerregpoint",
            "charspacing",
            "clickmode",
            "closed",
            "color",
            "comments",
            "cuepointnames",
            "cuepointtimes",
            "curvature",
            "defaultrect",
            "depth",
            "dither",
            "dropshadow",
            "duration",
            "editable",
            "eventpassmode",
            "filename",
            "fillcolor",
            "fillmode",
            "fixedlinespace",
            "fixedrate",
            "flashrect",
            "font",
            "fontsize",
            "fontstyle",
            "forecolor",
            "height",
            "hilite",
            "html",
            "hyperlinks",
            "image",
            "kerning",
            "linecount",
            "lineheight",
            "linked",
            "loaded",
            "loop",
            "margin",
            "media",
            "member",
            "membernum",
            "name",
            "number",
            "obeyscorerotation",
            "originpoint",
            "pageheight",
            "palette",
            "paletteref",
            "pattern",
            "pausedatstart",
            "percentplayed",
            "picture",
            "playbackmode",
            "preloadtime",
            "purgepriority",
            "quality",
            "rect",
            "regpoint",
            "rtf",
            "scalemode",
            "script",
            "scrolltop",
            "selection",
            "size",
            "state",
            "static",
            "strokecolor",
            "strokewidth",
            "text",
            "textfont",
            "textheight",
            "textsize",
            "textstyle",
            "type",
            "usealpha",
            "vertexlist",
            "videowidth",
            "volume",
            "width",
            "wordwrap",
        }
    ),
    "script": frozenset({"name", "number", "scripttype"}),
    "sound": frozenset(
        {"currenttime", "elapsedtime", "endtime", "member", "pan", "status", "volume"}
    ),
    "sprite": frozenset(
        {
            "backcolor",
            "bgcolor",
            "blend",
            "blendlevel",
            "bottom",
            "castlibnum",
            "castnum",
            "color",
            "constraint",
            "currenttime",
            "cursor",
            "editable",
            "editabletext",
            "endframe",
            "fliph",
            "flipv",
            "forecolor",
            "framerate",
            "height",
            "ink",
            "left",
            "linesize",
            "loc",
            "loch",
            "locv",
            "locz",
            "mediabusy",
            "member",
            "membernum",
            "mouseoverbutton",
            "moveablesprite",
            "movierate",
            "movietime",
            "originh",
            "originmode",
            "originv",
            "pausedatstart",
            "playbackmode",
            "puppet",
            "quad",
            "rect",
            "right",
            "rollover",
            "rotation",
            "scalemode",
            "scriptinstancelist",
            "skew",
            "startframe",
            "starttime",
            "stoptime",
            "stretch",
            "top",
            "trails",
            "tweened",
            "type",
            "visible",
            "volume",
            "width",
        }
    ),
    "stage": frozenset({"bgcolor", "drawrect", "image", "picture", "rect", "sourcerect"}),
    "timeout": frozenset({"name", "period", "persistent", "target", "time"}),
    "window": frozenset(
        {
            "drawrect",
            "filename",
            "modal",
            "name",
            "rect",
            "sourcerect",
            "title",
            "titlevisible",
            "visible",
            "windowtype",
        }
    ),
    "xtra": frozenset({"ampvalue", "name", "resolution"}),
}

AUTHORING_ONLY_TYPED_PROPS: dict[str, frozenset[str]] = {
    "castlib": frozenset({"selection"}),
    "member": frozenset({"scripttext"}),
    "sprite": frozenset({"scriptlist"}),
}

SUPPORTED_TYPED_SETTERS: dict[str, frozenset[str]] = {
    "castlib": frozenset({"filename"}),
    "image": frozenset({"usealpha"}),
    "member": frozenset(
        {
            "alignment",
            "antialias",
            "antialiasthreshold",
            "backcolor",
            "bgcolor",
            "border",
            "bottomspacing",
            "boxdropshadow",
            "boxtype",
            "centerregpoint",
            "charspacing",
            "clickmode",
            "closed",
            "color",
            "curvature",
            "defaultrect",
            "dither",
            "dropshadow",
            "editable",
            "eventpassmode",
            "filename",
            "fillcolor",
            "fillmode",
            "fixedlinespace",
            "fixedrate",
            "flashrect",
            "font",
            "fontsize",
            "fontstyle",
            "forecolor",
            "hilite",
            "image",
            "kerning",
            "lineheight",
            "loop",
            "margin",
            "media",
            "name",
            "obeyscorerotation",
            "originpoint",
            "palette",
            "paletteref",
            "pattern",
            "pausedatstart",
            "picture",
            "playbackmode",
            "preloadtime",
            "purgepriority",
            "quality",
            "rect",
            "regpoint",
            "rtf",
            "scalemode",
            "scrolltop",
            "selection",
            "static",
            "strokecolor",
            "strokewidth",
            "text",
            "textfont",
            "textsize",
            "textstyle",
            "usealpha",
            "vertexlist",
            "volume",
            "wordwrap",
        }
    ),
    "sound": frozenset({"pan", "volume"}),
    "sprite": frozenset(
        {
            "ancestor",
            "backcolor",
            "bgcolor",
            "blend",
            "blendlevel",
            "bottom",
            "castnum",
            "color",
            "constraint",
            "cursor",
            "editable",
            "editabletext",
            "fixedrate",
            "fliph",
            "flipv",
            "forecolor",
            "height",
            "ink",
            "left",
            "linesize",
            "loc",
            "loch",
            "locv",
            "locz",
            "member",
            "membernum",
            "moveablesprite",
            "movierate",
            "movietime",
            "originh",
            "originmode",
            "originv",
            "playbackmode",
            "puppet",
            "quad",
            "rect",
            "right",
            "rotation",
            "scalemode",
            "scriptinstancelist",
            "skew",
            "starttime",
            "stoptime",
            "stretch",
            "top",
            "trails",
            "tweened",
            "type",
            "visible",
            "volume",
            "width",
        }
    ),
    "stage": frozenset({"bgcolor", "drawrect", "rect"}),
    "timeout": frozenset({"period", "persistent", "target", "time"}),
    "window": frozenset(
        {
            "drawrect",
            "filename",
            "modal",
            "name",
            "rect",
            "title",
            "titlevisible",
            "visible",
            "windowtype",
        }
    ),
    "xtra": frozenset({"resolution"}),
}

SUPPORTED_TYPED_METHODS: dict[str, dict[str, frozenset[int]]] = {
    "castlib": {
        "save": frozenset({0, 1}),
    },
    "color": {
        "hexstring": frozenset({0}),
    },
    "image": {
        "copypixels": frozenset({3, 4}),
        "createmask": frozenset({0, 1}),
        "creatematte": frozenset({0, 1}),
        "crop": frozenset({1, 2}),
        "draw": frozenset({2, 3, 4, 5, 6}),
        "duplicate": frozenset({0}),
        "extractalpha": frozenset({0}),
        "fill": frozenset({2, 3, 4, 5, 6}),
        "floodfill": frozenset({2, 3}),
        "getpixel": frozenset({1, 2, 3}),
        "setalpha": frozenset({1}),
        "setpixel": frozenset({2, 3}),
        "trimwhitespace": frozenset({0}),
    },
    "member": {
        "addvertex": frozenset({2, 3, 4}),
        "charpostoloc": frozenset({1}),
        "copytoclipboard": frozenset({0}),
        "crop": frozenset({1}),
        "duplicate": frozenset({0, 1}),
        "erase": frozenset({0}),
        "fontlist": frozenset({0}),
        "lineheight": frozenset({1}),
        "linepostolocv": frozenset({1}),
        "loctocharpos": frozenset({1}),
        "locvtolinepos": frozenset({1}),
        "pasteclipboardinto": frozenset({0}),
        "preload": frozenset({0, 1}),
        "unload": frozenset({0}),
    },
    "sound": {
        "breakloop": frozenset({0}),
        "fadein": frozenset({0, 1}),
        "fadeout": frozenset({0, 1}),
        "fadeto": frozenset({1, 2}),
        "getplaylist": frozenset({0}),
        "isbusy": frozenset({0}),
        "pause": frozenset({0}),
        "play": frozenset({0, 1}),
        "playnext": frozenset({0}),
        "queue": frozenset({1}),
        "setplaylist": frozenset({1}),
        "stop": frozenset({0}),
    },
    "timeout": {
        "forget": frozenset({0, 1}),
        "new": frozenset({2, 3}),
    },
    "window": {
        "close": frozenset({0}),
        "forget": frozenset({0}),
        "movetofront": frozenset({0}),
        "open": frozenset({0}),
    },
}

D10_ONLY_THE_GET: frozenset[str] = frozenset(
    {
        "actorlist",
        "applicationname",
        "framesound1",
        "framesound2",
        "frametempo",
        "freeblock",
        "freebytes",
        "globals",
        "lastchannel",
        "lastframe",
        "memorysize",
        "numberofcastlibs",
        "rollover",
        "scoreselection",
        "scriptingxtralist",
        "sounddevice",
        "sounddevicelist",
        "systemdate",
        "timeoutlapsed",
        "timeoutlength",
        "timeoutlist",
        "timeoutscript",
        "windowlist",
    }
)

D10_ONLY_THE_SET: frozenset[str] = frozenset(
    {
        "actorlist",
        "debugplaybackenabled",
        "randomseed",
        "scoreselection",
        "sounddevice",
        "soundkeepdevice",
        "timeoutlength",
        "timeoutlist",
        "timeoutscript",
        "usefastquads",
        "windowlist",
    }
)

IMAGING_METHODS: frozenset[str] = frozenset(
    {
        "copypixels",
        "createmask",
        "creatematte",
        "extractalpha",
        "floodfill",
        "getpixel",
        "setalpha",
        "setpixel",
        "trimwhitespace",
    }
)

D85_ONLY_THE_GET: frozenset[str] = frozenset({"systemdate"})
D85_ONLY_MEMBER_GET: frozenset[str] = frozenset({"hyperlinks"})
D85_ONLY_CALLS: frozenset[str] = frozenset({"ampregister", "ampsetcurve", "vlist_register"})
D10_ONLY_CALLS: frozenset[str] = frozenset(
    {
        "fontlist",
        "linepostolocv",
        "locvtolinepos",
        "mapstagetomember",
        "move",
        "printfrom",
        "setmouse",
        "sleep",
        "timeout",
    }
)
MEMBER_NEW_TYPES: frozenset[str] = frozenset(
    {"bitmap", "field", "font", "shape", "sound", "text", "vectorshape"}
)
D10_MEMBER_NEW_TYPES: frozenset[str] = frozenset(
    {"bitmap", "font", "shape", "sound", "vectorshape"}
)


def audit_system_properties(program_path: Path) -> list[GlitchFinding]:
    """Statically verify every `the <prop>` access in program.json is supported."""
    if not program_path.is_file():
        return []
    program = json.loads(program_path.read_text(encoding="utf-8"))
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, str]] = set()

    def walk(node: object, movie: str, handler_name: str, member: int, cur_line: int) -> None:
        if isinstance(node, list):
            if len(node) == 2 and node[0] == "the" and isinstance(node[1], str):
                prop = node[1].lower()
                if (
                    prop not in SUPPORTED_THE_PROPERTIES
                    and prop not in AUTHORING_ONLY_THE_PROPERTIES
                ):
                    key = (movie, cur_line, prop)
                    if key not in seen:
                        seen.add(key)
                        findings.append(
                            GlitchFinding(
                                kind="unknown_system_property",
                                severity="error",
                                movie=movie,
                                frame=0,
                                context=f"static:{movie}:{member}:{handler_name}",
                                summary=f"unsupported `the {prop}` at line {cur_line}",
                                details={
                                    "member": member,
                                    "handler": handler_name,
                                    "line": cur_line,
                                    "property": prop,
                                },
                            )
                        )
            for item in node:
                if isinstance(item, (dict, list)):
                    walk(item, movie, handler_name, member, cur_line)
            return
        if isinstance(node, dict):
            ln = int(node.get("line", cur_line)) if isinstance(node.get("line"), int) else cur_line
            for v in node.values():
                if isinstance(v, (dict, list)):
                    walk(v, movie, handler_name, member, ln)

    for handler in program.get("handlers", ()):
        walk(
            handler.get("body"),
            str(handler.get("movie", "")),
            str(handler.get("name", "")),
            int(handler.get("member", 0)),
            0,
        )
    return findings


def audit_system_property_setters(program_path: Path) -> list[GlitchFinding]:
    """Statically verify every `set the <prop> = ...` in program.json is supported."""
    if not program_path.is_file():
        return []
    program = json.loads(program_path.read_text(encoding="utf-8"))
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, str]] = set()

    def walk(node: object, movie: str, handler_name: str, member: int, cur_line: int) -> None:
        if isinstance(node, list):
            for item in node:
                if isinstance(item, (dict, list)):
                    walk(item, movie, handler_name, member, cur_line)
            return
        if isinstance(node, dict):
            ln = int(node.get("line", cur_line)) if isinstance(node.get("line"), int) else cur_line
            if node.get("op") == "set":
                tgt = node.get("target")
                if isinstance(tgt, list) and len(tgt) == 2 and tgt[0] == "the" and isinstance(
                    tgt[1], str
                ):
                    prop = tgt[1].lower()
                    if (
                        prop not in SUPPORTED_THE_SETTERS
                        and prop not in AUTHORING_ONLY_THE_SETTERS
                    ):
                        key = (movie, ln, prop)
                        if key not in seen:
                            seen.add(key)
                            findings.append(
                                GlitchFinding(
                                    kind="unknown_system_setter",
                                    severity="error",
                                    movie=movie,
                                    frame=0,
                                    context=f"static:{movie}:{member}:{handler_name}",
                                    summary=f"unsupported `set the {prop}` at line {ln}",
                                    details={
                                        "member": member,
                                        "handler": handler_name,
                                        "line": ln,
                                        "property": prop,
                                    },
                                )
                            )
            for v in node.values():
                if isinstance(v, (dict, list)):
                    walk(v, movie, handler_name, member, ln)

    for handler in program.get("handlers", ()):
        walk(
            handler.get("body"),
            str(handler.get("movie", "")),
            str(handler.get("name", "")),
            int(handler.get("member", 0)),
            0,
        )
    return findings


def _typed_receiver(expr: object) -> str | None:
    if not isinstance(expr, list) or not expr:
        return None
    if expr[0] in ("call", "reference") and len(expr) >= 2 and isinstance(expr[1], str):
        name = expr[1].lower()
        if name in ("field", "cast"):
            return "member"
        if name in ("rgb", "paletteindex"):
            return "color"
        if name in SUPPORTED_TYPED_PROPS:
            return name
    if (
        expr[0] == "get"
        and len(expr) == 3
        and isinstance(expr[1], str)
        and expr[1].lower() in ("image", "picture")
    ):
        return "image"
    if (
        expr[0] == "get"
        and len(expr) == 3
        and isinstance(expr[1], str)
        and expr[1].lower() == "script"
    ):
        return "script"
    if (
        expr[0] == "the"
        and len(expr) == 2
        and isinstance(expr[1], str)
        and expr[1].lower() == "stage"
    ):
        return "stage"
    return None


def audit_typed_members_and_methods(program_path: Path) -> list[GlitchFinding]:
    """Statically verify typed property reads/writes, legacy `the p of kind`, and methods."""
    if not program_path.is_file():
        return []
    program = json.loads(program_path.read_text(encoding="utf-8"))
    handlers = program.get("handlers", ())
    defined_props = {str(p).lower() for h in handlers for p in (h.get("properties") or ())}
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, str, str]] = set()

    def record(
        movie: str,
        member: int,
        handler_name: str,
        line: int,
        receiver: str,
        label: str,
        summary: str,
    ) -> None:
        key = (movie, line, receiver, label)
        if key in seen:
            return
        seen.add(key)
        findings.append(
            GlitchFinding(
                kind="unknown_typed_member",
                severity="error",
                movie=movie,
                frame=0,
                context=f"static:{movie}:{member}:{handler_name}",
                summary=summary,
                details={
                    "member": member,
                    "handler": handler_name,
                    "line": line,
                    "receiver": receiver,
                    "target": label,
                },
            )
        )

    def check_prop(
        movie: str,
        member: int,
        handler_name: str,
        line: int,
        recv: str,
        prop: str,
        *,
        is_set: bool,
    ) -> None:
        if prop in AUTHORING_ONLY_TYPED_PROPS.get(recv, frozenset()):
            return
        # Behavior properties accessed via `sprite(n).myProp` resolve through the
        # sprite's scriptInstanceList at runtime.
        if recv == "sprite" and prop in defined_props:
            return
        if is_set:
            allowed_set = SUPPORTED_TYPED_SETTERS.get(recv)
            if allowed_set is not None and prop not in allowed_set:
                record(
                    movie,
                    member,
                    handler_name,
                    line,
                    recv,
                    f"set:.{prop}",
                    f"unsupported setter {recv}.{prop} = ... at line {line}",
                )
        else:
            allowed_get = SUPPORTED_TYPED_PROPS.get(recv)
            if allowed_get is not None and prop not in allowed_get:
                record(
                    movie,
                    member,
                    handler_name,
                    line,
                    recv,
                    f".{prop}",
                    f"unsupported {recv}.{prop} property at line {line}",
                )

    def walk(
        node: object,
        movie: str,
        handler_name: str,
        member: int,
        cur_line: int,
        *,
        is_set_target: bool = False,
        flash_avm: bool = False,
    ) -> None:
        if isinstance(node, list):
            if len(node) == 3 and node[0] == "get" and isinstance(node[1], str):
                recv = _typed_receiver(node[2])
                if recv is not None and not (is_set_target and recv == "sprite" and flash_avm):
                    check_prop(
                        movie,
                        member,
                        handler_name,
                        cur_line,
                        recv,
                        node[1].lower(),
                        is_set=is_set_target,
                    )
                walk(node[2], movie, handler_name, member, cur_line, flash_avm=flash_avm)
                return
            if (
                len(node) == 4
                and node[0] == "property"
                and isinstance(node[1], str)
                and isinstance(node[2], str)
            ):
                kind = node[2].lower()
                recv = "member" if kind in ("field", "cast") else kind
                if recv in SUPPORTED_TYPED_PROPS:
                    check_prop(
                        movie,
                        member,
                        handler_name,
                        cur_line,
                        recv,
                        node[1].lower(),
                        is_set=is_set_target,
                    )
                walk(node[3], movie, handler_name, member, cur_line, flash_avm=flash_avm)
                return
            if (
                len(node) == 4
                and node[0] == "method"
                and isinstance(node[1], str)
                and isinstance(node[3], list)
            ):
                recv = _typed_receiver(node[2])
                if recv in SUPPORTED_TYPED_METHODS:
                    meth = node[1].lower()
                    argc = len(node[3])
                    allowed = SUPPORTED_TYPED_METHODS[recv].get(meth)
                    if allowed is None:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            recv,
                            f".{meth}()",
                            f"unsupported {recv}.{meth}({argc}) method at line {cur_line}",
                        )
                    elif argc not in allowed:
                        expected = ", ".join(str(n) for n in sorted(allowed))
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            recv,
                            f".{meth}({argc})",
                            (
                                f"{recv}.{meth}() called with {argc} arg(s) at line {cur_line} "
                                f"(runtime allows {expected})"
                            ),
                        )
            for item in node:
                if isinstance(item, (dict, list)):
                    walk(item, movie, handler_name, member, cur_line, flash_avm=flash_avm)
            return
        if isinstance(node, dict):
            ln = int(node.get("line", cur_line)) if isinstance(node.get("line"), int) else cur_line
            if node.get("op") == "set":
                walk(
                    node.get("target"),
                    movie,
                    handler_name,
                    member,
                    ln,
                    is_set_target=True,
                    flash_avm=flash_avm,
                )
                walk(node.get("value"), movie, handler_name, member, ln, flash_avm=flash_avm)
                return
            for v in node.values():
                if isinstance(v, (dict, list)):
                    walk(v, movie, handler_name, member, ln, flash_avm=flash_avm)

    def _handler_uses_flash_avm(body: object) -> bool:
        if isinstance(body, list):
            if (
                len(body) == 4
                and body[0] == "method"
                and isinstance(body[1], str)
                and body[1].lower() in ("newobject", "setvariable", "getvariable")
            ):
                return True
            return any(_handler_uses_flash_avm(item) for item in body)
        if isinstance(body, dict):
            return any(_handler_uses_flash_avm(v) for v in body.values())
        return False

    def _has_pass(body: object) -> bool:
        if isinstance(body, list):
            if (
                len(body) == 3
                and body[0] == "call"
                and isinstance(body[1], str)
                and body[1].lower() == "pass"
            ):
                return True
            return any(_has_pass(item) for item in body)
        if isinstance(body, dict):
            return any(_has_pass(v) for v in body.values())
        return False

    seen_movie_lifecycle: set[tuple[str, str]] = set()
    for handler in handlers:
        movie = str(handler.get("movie", ""))
        hname = str(handler.get("name", ""))
        hlow = hname.lower()
        stype = str(handler.get("script_type", "")).lower()
        body = handler.get("body")
        if stype == "moviescript" and hlow in ("startmovie", "stopmovie", "preparemovie"):
            key = (movie, hlow)
            if key in seen_movie_lifecycle:
                continue
            if not _has_pass(body):
                seen_movie_lifecycle.add(key)
        flash_avm_handler = _handler_uses_flash_avm(body)
        walk(
            body,
            movie,
            hname,
            int(handler.get("member", 0)),
            0,
            flash_avm=flash_avm_handler,
        )
    return findings


def audit_member_constructors(
    program_path: Path, model_path: Path | None = None
) -> list[GlitchFinding]:
    """Statically verify `new(#memberType [, castLib|member])` calls and profile support."""
    if not program_path.is_file():
        return []
    version = 850
    extended = True
    full_engine = False
    if model_path and model_path.is_file():
        model = json.loads(model_path.read_text(encoding="utf-8"))
        movies = model.get("movies") or ()
        version = int(movies[0].get("directorVersion") or 600) if movies else 600
        extended = bool(model.get("extendedD6", False))
        full_engine = bool(model.get("fullEngine", False)) or any(
            bool(mv.get("fullEngine", False)) for mv in movies
        )
    d10 = version >= 850 or full_engine
    program = json.loads(program_path.read_text(encoding="utf-8"))
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, str]] = set()

    def record(
        movie: str, member: int, handler_name: str, line: int, sym: str, summary: str
    ) -> None:
        key = (movie, line, sym)
        if key in seen:
            return
        seen.add(key)
        findings.append(
            GlitchFinding(
                kind="member_constructor",
                severity="error",
                movie=movie,
                frame=0,
                context=f"static:{movie}:{member}:{handler_name}",
                summary=summary,
                details={
                    "member": member,
                    "handler": handler_name,
                    "line": line,
                    "member_type": sym,
                    "director_version": version,
                    "extended_d6": extended,
                    "full_engine": full_engine,
                },
            )
        )

    def walk(node: object, movie: str, handler_name: str, member: int, cur_line: int) -> None:
        if isinstance(node, list):
            if (
                len(node) == 3
                and node[0] == "call"
                and isinstance(node[1], str)
                and node[1].lower() == "new"
                and isinstance(node[2], list)
                and node[2]
                and isinstance(node[2][0], list)
                and len(node[2][0]) == 2
                and node[2][0][0] == "symbol"
                and isinstance(node[2][0][1], str)
            ):
                sym = node[2][0][1].lower()
                if sym in MEMBER_NEW_TYPES:
                    argc = len(node[2])
                    if argc not in (1, 2):
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            sym,
                            f"new(#{sym}) called with {argc} arg(s) at line {cur_line} "
                            "(runtime allows 1 or 2)",
                        )
                    elif sym in D10_MEMBER_NEW_TYPES and not d10:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            sym,
                            f"new(#{sym}) requires D10/full_engine (profile ver={version})",
                        )
                    elif not extended and not d10:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            sym,
                            f"new(#{sym}) requires extended_d6 or D10 (profile ver={version})",
                        )
            for item in node:
                if isinstance(item, (dict, list)):
                    walk(item, movie, handler_name, member, cur_line)
            return
        if isinstance(node, dict):
            ln = int(node.get("line", cur_line)) if isinstance(node.get("line"), int) else cur_line
            for v in node.values():
                if isinstance(v, (dict, list)):
                    walk(v, movie, handler_name, member, ln)

    for handler in program.get("handlers", ()):
        walk(
            handler.get("body"),
            str(handler.get("movie", "")),
            str(handler.get("name", "")),
            int(handler.get("member", 0)),
            0,
        )
    return findings


def audit_profile_gating(
    program_path: Path, model_path: Path | None = None
) -> list[GlitchFinding]:
    """Verify features used in program.json are enabled for the game's Director profile."""
    if not program_path.is_file() or not model_path or not model_path.is_file():
        return []
    model = json.loads(model_path.read_text(encoding="utf-8"))
    movies = model.get("movies") or ()
    version = int(movies[0].get("directorVersion") or 600) if movies else 600
    extended = bool(model.get("extendedD6", False))
    full_engine = bool(model.get("fullEngine", False)) or any(
        bool(mv.get("fullEngine", False)) for mv in movies
    )
    d10 = version >= 850 or full_engine
    d85 = version == 850
    d8 = version == 800
    d5 = version == 500
    program = json.loads(program_path.read_text(encoding="utf-8"))
    handlers = program.get("handlers", ())
    defined = {str(h.get("name", "")).lower() for h in handlers}
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, str]] = set()

    def record(
        movie: str, member: int, handler_name: str, line: int, feature: str, summary: str
    ) -> None:
        key = (movie, line, feature)
        if key in seen:
            return
        seen.add(key)
        findings.append(
            GlitchFinding(
                kind="profile_gating_mismatch",
                severity="error",
                movie=movie,
                frame=0,
                context=f"static:{movie}:{member}:{handler_name}",
                summary=summary,
                details={
                    "member": member,
                    "handler": handler_name,
                    "line": line,
                    "feature": feature,
                    "director_version": version,
                    "extended_d6": extended,
                    "full_engine": full_engine,
                },
            )
        )

    def walk(node: object, movie: str, handler_name: str, member: int, cur_line: int) -> None:
        if isinstance(node, dict):
            ln = int(node.get("line", cur_line)) if isinstance(node.get("line"), int) else cur_line
            if node.get("op") == "set" and not d10:
                tgt = node.get("target")
                if isinstance(tgt, list) and len(tgt) == 2 and tgt[0] == "the" and isinstance(
                    tgt[1], str
                ):
                    prop = tgt[1].lower()
                    if prop in D10_ONLY_THE_SET and not (d5 and prop == "actorlist"):
                        record(
                            movie,
                            member,
                            handler_name,
                            ln,
                            f"set:the:{prop}",
                            f"`set the {prop}` requires D10/full_engine (profile ver={version})",
                        )
                    if (
                        prop in ("mousedownscript", "keydownscript", "keyupscript")
                        and not extended
                        and not (d5 and prop == "mousedownscript")
                    ):
                        record(
                            movie,
                            member,
                            handler_name,
                            ln,
                            f"set:the:{prop}",
                            f"`set the {prop}` requires extended_d6 (profile ver={version})",
                        )
            for v in node.values():
                if isinstance(v, (dict, list)):
                    walk(v, movie, handler_name, member, ln)
            return
        if isinstance(node, list) and node:
            tag = node[0]
            if tag == "the" and len(node) == 2 and isinstance(node[1], str):
                prop = node[1].lower()
                if not d85 and prop in D85_ONLY_THE_GET:
                    record(
                        movie,
                        member,
                        handler_name,
                        cur_line,
                        f"get:the:{prop}",
                        f"`the {prop}` requires D8.5 profile (profile ver={version})",
                    )
                elif not d10 and prop in D10_ONLY_THE_GET and not (
                    d5 and prop in ("actorlist", "rollover")
                ):
                    record(
                        movie,
                        member,
                        handler_name,
                        cur_line,
                        f"get:the:{prop}",
                        f"`the {prop}` requires D10/full_engine (profile ver={version})",
                    )
            elif tag == "get" and len(node) == 3 and isinstance(node[1], str):
                prop = node[1].lower()
                if not d85 and prop in D85_ONLY_MEMBER_GET and _typed_receiver(node[2]) == "member":
                    record(
                        movie,
                        member,
                        handler_name,
                        cur_line,
                        f"get:member.{prop}",
                        f"`member.{prop}` requires D8.5 profile (profile ver={version})",
                    )
                elif not d10 and not d8 and prop in (
                    "image",
                    "usealpha",
                    "vertexlist",
                    "centerregpoint",
                ):
                    record(
                        movie,
                        member,
                        handler_name,
                        cur_line,
                        f"get:.{prop}",
                        f"`.{prop}` imaging requires D8+/full_engine (profile ver={version})",
                    )
            elif tag == "call" and len(node) == 3 and isinstance(node[1], str):
                fn = node[1].lower()
                if fn not in defined:
                    if not d85 and fn in D85_ONLY_CALLS:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            f"call:{fn}",
                            f"`{fn}()` requires D8.5 profile (profile ver={version})",
                        )
                    elif not d10 and fn in D10_ONLY_CALLS:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            f"call:{fn}",
                            f"`{fn}()` requires D10/full_engine (profile ver={version})",
                        )
            elif tag == "method" and len(node) == 4 and isinstance(node[1], str):
                meth = node[1].lower()
                if meth not in defined:
                    if not d85 and meth in D85_ONLY_CALLS:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            f"method:.{meth}",
                            f"`.{meth}()` requires D8.5 profile (profile ver={version})",
                        )
                    elif not d10 and not d8 and meth in IMAGING_METHODS:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            f"method:.{meth}",
                            f"`.{meth}()` imaging requires D8+/full_engine (profile ver={version})",
                        )
                    elif not d10 and meth in D10_ONLY_CALLS:
                        record(
                            movie,
                            member,
                            handler_name,
                            cur_line,
                            f"method:.{meth}",
                            f"`.{meth}()` requires D10/full_engine (profile ver={version})",
                        )
            for item in node:
                if isinstance(item, (dict, list)):
                    walk(item, movie, handler_name, member, cur_line)

    for handler in handlers:
        walk(
            handler.get("body"),
            str(handler.get("movie", "")),
            str(handler.get("name", "")),
            int(handler.get("member", 0)),
            0,
        )
    return findings


def detect_rewind_reversions(samples: list[dict], context: str) -> list[GlitchFinding]:
    """Detect mass collapse of distinct sprite members into a single placeholder on rewind."""
    if len(samples) < 2:
        return []
    findings: list[GlitchFinding] = []
    seen: set[tuple[str, int, int, int]] = set()
    for i in range(1, len(samples)):
        prev = samples[i - 1]
        cur = samples[i]
        movie = str(cur.get("movie", ""))
        if not movie or movie != str(prev.get("movie", "")):
            continue
        f_prev = int(prev.get("frame", 0))
        f_cur = int(cur.get("frame", 0))
        if f_cur >= f_prev:
            continue
        prev_by_ch = {
            int(sp["channel"]): sp
            for sp in prev.get("sprites", ())
            if sp.get("visible", True) and int(sp.get("member", 0))
        }
        reverted_by_target: dict[int, list[tuple[int, int, str]]] = {}
        for sp in cur.get("sprites", ()):
            if not sp.get("visible", True):
                continue
            ch = int(sp["channel"])
            cur_mem = int(sp.get("member", 0))
            if not cur_mem or ch not in prev_by_ch:
                continue
            old_mem = int(prev_by_ch[ch].get("member", 0))
            if old_mem and old_mem != cur_mem:
                reverted_by_target.setdefault(cur_mem, []).append(
                    (ch, old_mem, str(sp.get("name", "")))
                )
        for target_mem, entries in reverted_by_target.items():
            distinct_prev = {old_mem for _ch, old_mem, _nm in entries}
            if len(entries) >= 4 and len(distinct_prev) >= 3:
                key = (movie, f_prev, f_cur, target_mem)
                if key in seen:
                    continue
                seen.add(key)
                target_name = entries[0][2] or str(target_mem)
                channels = [ch for ch, _old, _nm in entries]
                findings.append(
                    GlitchFinding(
                        kind="rewind_placeholder_reversion",
                        severity="error",
                        movie=movie,
                        frame=f_cur,
                        context=context,
                        summary=(
                            f"{len(entries)} sprites collapsed to shared member {target_name!r} "
                            f"on rewind {movie} f{f_prev} -> f{f_cur}"
                        ),
                        details={
                            "from_frame": f_prev,
                            "to_frame": f_cur,
                            "target_member": target_mem,
                            "target_name": target_name,
                            "reverted_count": len(entries),
                            "distinct_previous_members": len(distinct_prev),
                            "channels": channels[:24],
                        },
                    )
                )
    return findings


def tile_hashes_and_luma(
    raw: bytes, width: int, height: int, cols: int = GRID_COLS, rows: int = GRID_ROWS
) -> tuple[list[int], float, float]:
    """Return per-tile CRC32 hashes (subsampled 4x4), mean luma (0..255), and dark fraction."""
    tile_w = max(1, width // cols)
    tile_h = max(1, height // rows)
    hashes: list[int] = []
    luma_sum = 0
    dark_count = 0
    total_samples = 0
    row_bytes = width * 4
    for ry in range(rows):
        y0 = ry * tile_h
        y1 = height if ry == rows - 1 else (ry + 1) * tile_h
        for rx in range(cols):
            x0 = rx * tile_w
            x1 = width if rx == cols - 1 else (rx + 1) * tile_w
            rs = bytearray()
            gs = bytearray()
            bs = bytearray()
            for y in range(y0, y1, 4):
                start = y * row_bytes + x0 * 4
                end = y * row_bytes + x1 * 4
                rs.extend(raw[start:end:16])
                gs.extend(raw[start + 1 : end : 16])
                bs.extend(raw[start + 2 : end : 16])
            crc = zlib.crc32(rs)
            crc = zlib.crc32(gs, crc)
            crc = zlib.crc32(bs, crc)
            hashes.append(crc & 0xFFFFFFFF)
            for r, g, b in zip(rs, gs, bs, strict=True):
                lum = (r * 77 + g * 150 + b * 29) >> 8
                luma_sum += lum
                if lum < 12:
                    dark_count += 1
            total_samples += len(rs)
    mean_luma = luma_sum / total_samples if total_samples else 0.0
    dark_frac = dark_count / total_samples if total_samples else 0.0
    return hashes, mean_luma, dark_frac


def frame_diff_fraction(a: bytes, b: bytes, width: int, height: int) -> float:
    """Subsampled fraction (0..1) of pixels whose RGB changed by > 8 in any channel."""
    if len(a) != len(b) or not a:
        return 0.0
    changed = 0
    total = 0
    row_bytes = width * 4
    for y in range(0, height, 4):
        base = y * row_bytes
        for x in range(0, width, 4):
            off = base + x * 4
            if (
                abs(a[off] - b[off]) > 8
                or abs(a[off + 1] - b[off + 1]) > 8
                or abs(a[off + 2] - b[off + 2]) > 8
            ):
                changed += 1
            total += 1
    return changed / total if total else 0.0


def detect_film_oscillations(samples: list[dict], context: str) -> list[GlitchFinding]:
    """Detect A->B->A film_frame ping-pong on any active film-loop channel.

    Each sample is {"movie": str, "frame": int, "tick": int, "sprites": list[dict]}.
    Normal film loops advance monotonically (k -> k+1, wrapping last -> 0).
    Competing controllers (e.g. leaked FilmschleifenObjekt instances) fight over
    the same channel, producing rapid A->B->A reversals on consecutive ticks.
    """
    by_channel: dict[int, list[tuple[int, int, str, int, int]]] = {}
    for idx, sample in enumerate(samples):
        frame = int(sample.get("frame", 0))
        for sp in sample.get("sprites", ()):
            if sp.get("member_type") != 2 or not sp.get("visible", True):
                continue
            ch = int(sp["channel"])
            mem = int(sp["member"])
            ff = int(sp.get("film_frame", 0))
            by_channel.setdefault(ch, []).append((idx, mem, sp.get("name", ""), ff, frame))
    findings: list[GlitchFinding] = []
    for ch, seq in sorted(by_channel.items()):
        # Split into contiguous same-member segments.
        run: list[tuple[int, int, str, int, int]] = []
        segments: list[list[tuple[int, int, str, int, int]]] = []
        for entry in seq:
            if not run or (entry[0] == run[-1][0] + 1 and entry[1] == run[-1][1]):
                run.append(entry)
            else:
                segments.append(run)
                run = [entry]
        if run:
            segments.append(run)
        for seg in segments:
            if len(seg) < 6:
                continue
            # Compress identical consecutive film_frame values into (ff, duration, sample_idx).
            runs: list[tuple[int, int, int]] = []
            for s_idx, _mem, _name, ff, _fr in seg:
                if runs and runs[-1][0] == ff:
                    runs[-1] = (ff, runs[-1][1] + 1, runs[-1][2])
                else:
                    runs.append((ff, 1, s_idx))
            aba_hits = 0
            short_reversals = 0
            for k in range(2, len(runs)):
                f0, d0, _ = runs[k - 2]
                f1, d1, _ = runs[k - 1]
                f2, d2, _ = runs[k]
                # A->B->A ping-pong with short dwell (<= 3 ticks) is a classic
                # fighting-controller or mid-tick rewind glitch.
                if f0 == f2 and f0 != f1 and d1 <= 3:
                    aba_hits += 1
                # Non-wrap backward step with rapid return (d1 <= 2) e.g. 3->1->3->2->3;
                # ignore normal forward loop wraps (e.g. 5->0->1 or 5->1->2).
                is_loop_wrap = f1 <= 1 and f2 == f1 + 1
                if f1 < f0 and f2 > f1 and d1 <= 2 and f0 - f1 > 1 and not is_loop_wrap:
                    short_reversals += 1
            if aba_hits >= 3 or short_reversals >= 3:
                sample0 = samples[seg[0][0]]
                frames_preview = [r[0] for r in runs[:16]]
                findings.append(
                    GlitchFinding(
                        kind="film_oscillation",
                        severity="error",
                        movie=sample0.get("movie", ""),
                        frame=int(sample0.get("frame", 0)),
                        context=context,
                        summary=(
                            f"sprite {ch} ({seg[0][2] or seg[0][1]}) film_frame oscillates "
                            f"({aba_hits} A-B-A cycles, {short_reversals} rapid reversals): "
                            f"{frames_preview}"
                        ),
                        details={
                            "channel": ch,
                            "member": seg[0][1],
                            "name": seg[0][2],
                            "aba_cycles": aba_hits,
                            "rapid_reversals": short_reversals,
                            "sequence": frames_preview,
                        },
                    )
                )
                break
    return findings


def detect_sprite_dropouts(samples: list[dict], context: str) -> list[GlitchFinding]:
    """Detect sprites vanishing or toggling member for 1-2 ticks on the same score frame."""
    if len(samples) < 5:
        return []
    # Track per-channel state at each tick: (present, member, visible, rect).
    channels: set[int] = set()
    for s in samples:
        for sp in s.get("sprites", ()):
            channels.add(int(sp["channel"]))
    findings: list[GlitchFinding] = []
    for ch in sorted(channels):
        states: list[tuple[str, int, int, tuple[int, ...] | None, str]] = []
        for s in samples:
            found = None
            for sp in s.get("sprites", ()):
                if int(sp["channel"]) == ch and sp.get("visible", True):
                    found = sp
                    break
            if found is None:
                states.append((s.get("movie", ""), int(s.get("frame", 0)), 0, None, ""))
            else:
                rect = tuple(int(v) for v in found.get("rect", ()))
                states.append(
                    (
                        s.get("movie", ""),
                        int(s.get("frame", 0)),
                        int(found.get("member", 0)),
                        rect,
                        str(found.get("name", "")),
                    )
                )
        dropouts = 0
        sample_hit = None
        for i in range(1, len(states) - 1):
            m_prev, f_prev, mem_prev, r_prev, name_prev = states[i - 1]
            m_cur, f_cur, mem_cur, _r_cur, _ = states[i]
            m_next, f_next, mem_next, r_next, _ = states[i + 1]
            if not (m_prev == m_cur == m_next and f_prev == f_cur == f_next):
                continue
            # Present on i-1 and i+1 with same member/rect, missing on single tick i.
            if mem_prev != 0 and mem_cur == 0 and mem_next == mem_prev and r_prev == r_next:
                dropouts += 1
                if sample_hit is None:
                    sample_hit = (m_cur, f_cur, mem_prev, name_prev, r_prev, i)
        if dropouts >= 2 and sample_hit is not None:
            movie, frame, mem, name, rect, idx = sample_hit
            findings.append(
                GlitchFinding(
                    kind="sprite_dropout",
                    severity="error",
                    movie=movie,
                    frame=frame,
                    context=context,
                    summary=(
                        f"sprite {ch} ({name or mem}) blinked off for 1 tick {dropouts}x "
                        f"on {movie} f{frame}"
                    ),
                    details={
                        "channel": ch,
                        "member": mem,
                        "name": name,
                        "rect": list(rect) if rect else [],
                        "dropouts": dropouts,
                        "first_offset": idx,
                    },
                )
            )
    return findings


def detect_pixel_flicker(
    tile_series: list[list[int]],
    samples: list[dict],
    width: int,
    height: int,
    context: str,
) -> list[GlitchFinding]:
    """Detect spatial tiles oscillating A->B->A rapidly (dwell <= 2 ticks) on the same frame."""
    if len(tile_series) < 6:
        return []
    num_tiles = len(tile_series[0])
    tile_w = max(1, width // GRID_COLS)
    tile_h = max(1, height // GRID_ROWS)
    flagged_tiles: list[dict] = []
    for t_idx in range(num_tiles):
        runs: list[tuple[int, int, int]] = []
        for s_idx, hashes in enumerate(tile_series):
            # Ignore text-entry caret blink windows.
            if samples[s_idx].get("text_pending"):
                runs.clear()
                continue
            h = hashes[t_idx]
            if runs and runs[-1][0] == h:
                runs[-1] = (h, runs[-1][1] + 1, runs[-1][2])
            else:
                runs.append((h, 1, s_idx))
        aba = 0
        for k in range(2, len(runs)):
            h0, _d0, i0 = runs[k - 2]
            h1, d1, i1 = runs[k - 1]
            h2, _d2, i2 = runs[k]
            if (
                h0 == h2
                and h0 != h1
                and d1 <= 2
                and samples[i0].get("movie") == samples[i1].get("movie") == samples[i2].get("movie")
            ):
                aba += 1
        if aba >= 3:
            rx = t_idx % GRID_COLS
            ry = t_idx // GRID_COLS
            box = [rx * tile_w, ry * tile_h, (rx + 1) * tile_w, (ry + 1) * tile_h]
            flagged_tiles.append({"tile": [rx, ry], "rect": box, "aba_cycles": aba})
    if not flagged_tiles:
        return []
    # Find sprites overlapping the worst tile on the first sample.
    worst = max(flagged_tiles, key=lambda x: x["aba_cycles"])
    bl, bt, br, bb = worst["rect"]
    overlapping = []
    for sp in samples[len(samples) // 2].get("sprites", ()):
        if not sp.get("visible", True):
            continue
        r = sp.get("rect")
        if r and len(r) == 4 and r[0] < br and r[2] > bl and r[1] < bb and r[3] > bt:
            overlapping.append(f"ch{sp['channel']}:{sp.get('name') or sp.get('member')}")
    s0 = samples[0]
    return [
        GlitchFinding(
            kind="pixel_flicker",
            severity="error",
            movie=s0.get("movie", ""),
            frame=int(s0.get("frame", 0)),
            context=context,
            summary=(
                f"{len(flagged_tiles)} stage tile(s) oscillating A-B-A "
                f"(peak {worst['aba_cycles']} cycles in rect {worst['rect']}; "
                f"sprites: {', '.join(overlapping[:6])})"
            ),
            details={"tiles": flagged_tiles[:8], "sprites": overlapping[:12]},
        )
    ]


def detect_transition_flashes(
    raw_frames: list[bytes],
    samples: list[dict],
    width: int,
    height: int,
    context: str,
) -> list[GlitchFinding]:
    """Detect 1-2 tick full-screen flash frames (e.g. raw black abdecker or target flash).

    Looks for a brief frame B (1-2 ticks) between A and C where B differs sharply
    from BOTH A and C (>30% pixels changed in both transitions, or >45% sudden
    jump to near-black followed by return to non-black).
    """
    if len(raw_frames) < 4:
        return []
    lumas: list[tuple[float, float]] = []
    for raw in raw_frames:
        _, mean_luma, dark_frac = tile_hashes_and_luma(raw, width, height)
        lumas.append((mean_luma, dark_frac))
    findings: list[GlitchFinding] = []
    i = 1
    while i < len(raw_frames) - 1:
        # Check 1-tick and 2-tick flash spans [i .. i+span-1] bounded by i-1 and i+span.
        matched = False
        for span in (1, 2):
            if i + span >= len(raw_frames):
                continue
            prev_raw = raw_frames[i - 1]
            mid_raw = raw_frames[i]
            next_raw = raw_frames[i + span]
            d_in = frame_diff_fraction(prev_raw, mid_raw, width, height)
            d_out = frame_diff_fraction(mid_raw, next_raw, width, height)
            d_bridge = frame_diff_fraction(prev_raw, next_raw, width, height)
            # Case 1: Brief transient flash where stage jumps >35% away and then snaps back
            # (d_bridge much smaller than d_in and d_out).
            snap_back = d_in > 0.35 and d_out > 0.35 and d_bridge < 0.20
            # Case 2: Brief 1-2 tick black flash (>85% dark pixels) sandwiched between two
            # bright frames (<50% dark pixels) — e.g. unheld abdecker before a wipe.
            black_flash = (
                lumas[i][1] > 0.85
                and lumas[i - 1][1] < 0.50
                and lumas[i + span][1] < 0.50
                and d_in > 0.30
                and d_out > 0.30
            )
            if snap_back or black_flash:
                s = samples[i]
                reason = "black flash" if black_flash else "transient full-stage flash"
                findings.append(
                    GlitchFinding(
                        kind="transition_flash",
                        severity="error",
                        movie=s.get("movie", ""),
                        frame=int(s.get("frame", 0)),
                        context=context,
                        summary=(
                            f"{span}-tick {reason} at {s.get('movie')} f{s.get('frame')} "
                            f"(in={d_in:.0%}, out={d_out:.0%}, bridge={d_bridge:.0%})"
                        ),
                        details={
                            "span_ticks": span,
                            "offset": i,
                            "diff_in": round(d_in, 3),
                            "diff_out": round(d_out, 3),
                            "diff_bridge": round(d_bridge, 3),
                            "dark_frac": round(lumas[i][1], 3),
                            "black_flash": black_flash,
                        },
                    )
                )
                i += span + 1
                matched = True
                break
        if not matched:
            i += 1
    return findings


def detect_revisit_leaks(
    visits: list[dict],
) -> list[GlitchFinding]:
    """Detect monotonic growth in runtime handles or idle/actor lists across room revisits.

    Each visit record is {"movie": str, "frame": int, "object_handles": int,
    "heap_bytes": int, "idle_count": int | None, "session": str (optional)}.
    Only compares genuine revisits within the same session (A -> B -> A),
    collapsing consecutive snapshots taken during one continuous stay in A.
    """
    by_session: dict[str, list[dict]] = {}
    for v in visits:
        by_session.setdefault(str(v.get("session", "default")), []).append(v)

    by_session_movie: dict[tuple[str, str], list[dict]] = {}
    for sid, seq in by_session.items():
        # Collapse consecutive visits to the same movie into one stay (keeping the last sample).
        stays: list[dict] = []
        for v in seq:
            if stays and stays[-1]["movie"] == v["movie"]:
                stays[-1] = v
            else:
                stays.append(v)
        for v in stays:
            by_session_movie.setdefault((sid, v["movie"]), []).append(v)

    findings: list[GlitchFinding] = []
    for (_sid, movie), recs in sorted(by_session_movie.items()):
        if len(recs) < 2:
            continue
        # Check gIdleObj / idle_count if available.
        idle_vals = [r["idle_count"] for r in recs if r.get("idle_count") is not None]
        if (
            len(idle_vals) >= 2
            and idle_vals[-1] > idle_vals[0]
            and all(b >= a for a, b in zip(idle_vals, idle_vals[1:], strict=False))
        ):
            findings.append(
                GlitchFinding(
                    kind="idle_registry_leak",
                    severity="error",
                    movie=movie,
                    frame=int(recs[-1]["frame"]),
                    context="room-revisit",
                    summary=(
                        f"idle registry grew across {len(idle_vals)} visits to {movie}: {idle_vals}"
                    ),
                    details={"movie": movie, "idle_counts": idle_vals},
                )
            )
        # Check object_handles growth across >= 3 visits (> 25% and > 100 handles every revisit).
        handles = [int(r["object_handles"]) for r in recs]
        if len(handles) >= 3:
            deltas = [b - a for a, b in zip(handles, handles[1:], strict=False)]
            if all(d > 100 for d in deltas) and handles[-1] > handles[0] * 1.25:
                findings.append(
                    GlitchFinding(
                        kind="object_handle_leak",
                        severity="warning",
                        movie=movie,
                        frame=int(recs[-1]["frame"]),
                        context="room-revisit",
                        summary=(
                            f"object_handles grew steadily across {len(handles)} visits to "
                            f"{movie}: {handles}"
                        ),
                        details={"movie": movie, "object_handles": handles},
                    )
                )
    return findings


NATIVE_TRACE_ANOMALY_PREFIXES: tuple[str, ...] = (
    "LABEL_UNKNOWN ",
    "BEHAVIOR_MEMBER_ABSENT ",
    "FRAME_CLAMPED ",
    "XTRA_UNAVAILABLE ",
    "MEMBER_RENAME_PENDING",
    "CURSOR_MEMBER_EMPTY",
    "CURSOR_MEMBER_NOT_BITMAP",
    "TEXT_TARGET_DISAPPEARED",
    "FLASH_FORMAT_RANGE_PENDING",
    "SCORE_PALETTE_UNAVAILABLE ",
)


def detect_native_traces(
    stderr_text: str,
    context: str,
    *,
    movie: str = "",
    frame: int = 0,
) -> list[GlitchFinding]:
    """Parse probe stderr NATIVE_TRACE lines for actionable runtime anomalies."""
    counts: Counter[str] = Counter()
    for line in stderr_text.splitlines():
        if not line.startswith("NATIVE_TRACE "):
            continue
        msg = line[len("NATIVE_TRACE ") :].strip()
        if any(msg.startswith(prefix) for prefix in NATIVE_TRACE_ANOMALY_PREFIXES):
            counts[msg] += 1
    out: list[GlitchFinding] = []
    for msg, count in counts.most_common():
        token = msg.split(" ", 1)[0]
        out.append(
            GlitchFinding(
                kind="runtime_trace_anomaly",
                severity="warning",
                movie=movie,
                frame=frame,
                context=context,
                summary=f"{count}x NATIVE_TRACE {msg}",
                details={"token": token, "message": msg, "count": count},
            )
        )
    return out


class ProbeSession:
    """Thin RPC wrapper around platforms/web/node/probe.mjs with alert & capture tracking."""

    def __init__(
        self,
        site_dir: Path,
        entry_movie: str,
        capture_dir: Path,
        width: int,
        height: int,
        *,
        date: str | None = None,
    ) -> None:
        self.site_dir = site_dir
        self.entry_movie = entry_movie
        self.capture_dir = capture_dir
        self.width = width
        self.height = height
        self.capture_dir.mkdir(parents=True, exist_ok=True)
        env = dict(os.environ)
        env["DIRECTOR64_PROBE_CAPTURE"] = str(self.capture_dir)
        if date:
            env["DIRECTOR64_PROBE_DATE"] = date
        # Spool stderr to an unlinked temp file instead of an undrained PIPE so
        # verbose native traces can never fill the 64 KiB pipe buffer and deadlock.
        self._stderr = tempfile.TemporaryFile(  # noqa: SIM115
            mode="w+t", encoding="utf-8", errors="replace"
        )
        self.proc = subprocess.Popen(
            ["node", "platforms/web/node/probe.mjs", str(site_dir), entry_movie, "rpc"],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self._stderr,
            text=True,
            env=env,
        )
        assert self.proc.stdout is not None and self.proc.stdin is not None
        boot_line = state_line(self.proc.stdout)
        if not boot_line:
            err = self._read_stderr()
            raise RuntimeError(f"probe exited before boot: {err[-500:]}")
        self.last_state: dict = json.loads(boot_line)
        stage = self.last_state.get("stage")
        if isinstance(stage, list) and len(stage) == 2:
            self.width = int(stage[0])
            self.height = int(stage[1])
        self.seen_script_errors = int(self.last_state.get("script_errors", 0))
        self.script_error_counts: Counter[tuple[str, int, str]] = Counter()
        self.runtime_failures: list[GlitchFinding] = []
        self._capture_seq = 0

    def _record_errors(self, st: dict, context: str) -> None:
        if st.get("error"):
            self.runtime_failures.append(
                GlitchFinding(
                    kind="runtime_error",
                    severity="error",
                    movie=st.get("movie", ""),
                    frame=int(st.get("frame", 0)),
                    context=context,
                    summary=f"runtime error: {st['error']}",
                    details={"error": st["error"]},
                )
            )
        cur = int(st.get("script_errors", 0))
        if cur > self.seen_script_errors:
            delta = cur - self.seen_script_errors
            self.seen_script_errors = cur
            msg = str(st.get("last_script_error") or "<unknown script error>")
            self.script_error_counts[(st.get("movie", ""), int(st.get("frame", 0)), msg)] += delta

    def _read_stderr(self) -> str:
        self._stderr.flush()
        self._stderr.seek(0)
        return self._stderr.read()

    def cmd(self, line: str, context: str = "") -> dict:
        assert self.proc.stdin is not None and self.proc.stdout is not None
        try:
            self.proc.stdin.write(line + "\n")
            self.proc.stdin.flush()
        except BrokenPipeError as exc:
            stderr = self._read_stderr()
            raise RuntimeError(f"probe exited before {line!r}: {stderr[-500:]}") from exc
        reply = state_line(self.proc.stdout)
        if not reply:
            stderr = self._read_stderr()
            raise RuntimeError(f"probe exited on {line!r}: {stderr[-500:]}")
        parsed = json.loads(reply)
        if "movie" in parsed and "frame" in parsed:
            self.last_state = parsed
            self._record_errors(parsed, context or line)
        return parsed

    def state(self) -> dict:
        return self.cmd("state")

    def sprites(self) -> list[dict]:
        return list(self.cmd("sprites").get("sprites", ()))

    def inspect_global(self, *words: str) -> str:
        return str(self.cmd("inspect " + " ".join(words)).get("inspect", ""))

    def idle_list_count(self) -> int | None:
        obj = self.inspect_global("gidleobj")
        if not obj or obj in {"0", "VOID", "<Void>", "<void>", "<format failed>"}:
            return None
        if not (obj.startswith("<offspring") or obj.startswith("[")):
            return None
        raw = self.inspect_global("gidleobj", "mupdateobjectlist")
        if not raw or raw == "0" or raw == "VOID":
            return None
        if raw == "[]":
            return 0
        if raw.startswith("[") and raw.endswith("]"):
            return len(raw[1:-1].split(","))
        return None

    def step(self, ticks: int, x: int = 0, y: int = 0, down: int = 0, context: str = "") -> dict:
        return self.cmd(f"step {ticks} {x} {y} {down}", context=context)

    def click(self, x: int, y: int, settle: int = 0, context: str = "") -> dict:
        self.step(1, x, y, 1, context=context)
        st = self.step(1, x, y, 0, context=context)
        if settle > 0:
            st = self.step(settle, x, y, 0, context=context)
        return st

    def click_sprite(self, sprite_num: int, settle: int = 0, context: str = "") -> dict:
        pt = self.cmd(f"point {sprite_num}", context=context).get("point")
        if not pt:
            raise ValueError(f"sprite {sprite_num} has no point")
        return self.click(int(pt[0]), int(pt[1]), settle=settle, context=context)

    def capture_raw(self) -> tuple[dict, bytes]:
        self._capture_seq += 1
        name = f"cap_{self._capture_seq:05d}.rgba"
        st = self.cmd(f"capture {name}")
        path = self.capture_dir / name
        data = path.read_bytes()
        path.unlink(missing_ok=True)
        return st, data

    def sample_window(
        self,
        ticks: int,
        context: str,
        x: int = 0,
        y: int = 0,
        sweep_pointer: bool = False,
        anomaly_dir: Path | None = None,
    ) -> list[GlitchFinding]:
        """Step single ticks and run flicker, oscillation, dropout, and flash detectors."""
        samples: list[dict] = []
        raw_frames: list[bytes] = []
        tile_series: list[list[int]] = []
        for i in range(ticks):
            st, raw = self.capture_raw()
            sps = self.sprites()
            samples.append(
                {
                    "movie": st.get("movie", ""),
                    "frame": int(st.get("frame", 0)),
                    "tick": int(st.get("tick", 0)),
                    "text_pending": bool(st.get("text_pending", False)),
                    "sprites": sps,
                }
            )
            raw_frames.append(raw)
            hashes, _, _ = tile_hashes_and_luma(raw, self.width, self.height)
            tile_series.append(hashes)
            if i + 1 < ticks:
                px = (120 + (i * 19) % max(1, self.width - 240)) if sweep_pointer else x
                py = (self.height * 2 // 3) if sweep_pointer else y
                self.step(1, px, py, 0, context=context)

        findings: list[GlitchFinding] = []
        findings.extend(detect_film_oscillations(samples, context))
        findings.extend(detect_sprite_dropouts(samples, context))
        findings.extend(detect_rewind_reversions(samples, context))
        findings.extend(
            detect_pixel_flicker(tile_series, samples, self.width, self.height, context)
        )
        findings.extend(
            detect_transition_flashes(raw_frames, samples, self.width, self.height, context)
        )

        if findings and anomaly_dir is not None:
            safe = "".join(c if c.isalnum() or c in "-_" else "_" for c in context)
            for idx in range(min(8, len(raw_frames))):
                save_rgb_png(
                    anomaly_dir / f"{safe}_t{idx:02d}.png",
                    self.width,
                    self.height,
                    rgba_to_rgb(raw_frames[idx], self.width, self.height),
                )
        return findings

    def script_error_findings(self) -> list[GlitchFinding]:
        out: list[GlitchFinding] = []
        for (movie, frame, msg), count in self.script_error_counts.most_common():
            out.append(
                GlitchFinding(
                    kind="script_error",
                    severity="error",
                    movie=movie,
                    frame=frame,
                    context="runtime",
                    summary=f"{count}x SCRIPT_ERROR at {movie} f{frame}: {msg}",
                    details={"count": count, "message": msg},
                )
            )
        return out

    def native_trace_findings(self, context: str = "runtime") -> list[GlitchFinding]:
        return detect_native_traces(
            self._read_stderr(),
            context,
            movie=str(self.last_state.get("movie", "")),
            frame=int(self.last_state.get("frame", 0)),
        )

    def close(self) -> None:
        try:
            if self.proc.stdin and not self.proc.stdin.closed:
                self.proc.stdin.write("quit\n")
                self.proc.stdin.flush()
        except OSError:
            pass
        try:
            self.proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        self._stderr.close()


def _matches_condition(state: dict, target: dict) -> bool:
    for k, expected in target.items():
        val = state.get(k)
        if isinstance(expected, dict):
            if "gte" in expected and (val or 0) < expected["gte"]:
                return False
            if "lte" in expected and (val or 0) > expected["lte"]:
                return False
            if "ne" in expected and str(val).upper() == str(expected["ne"]).upper():
                return False
        elif str(val).upper() != str(expected).upper():
            return False
    return True


def _run_step(
    session: ProbeSession,
    step: dict,
    context: str,
    watch_transitions: bool,
    anomaly_dir: Path | None,
) -> list[GlitchFinding]:
    """Execute one journey/visual step, sampling transitions if requested."""
    findings: list[GlitchFinding] = []
    if "when" in step and not _matches_condition(session.last_state, step["when"]):
        return findings
    before_movie = session.last_state.get("movie", "")
    if "idle" in step or "step" in step:
        ticks = int(step.get("idle", step.get("step", 0)))
        if watch_transitions and ticks >= 60:
            head = min(24, ticks)
            findings.extend(
                session.sample_window(head, f"{context}:idle_head", anomaly_dir=anomaly_dir)
            )
            if ticks > head:
                session.step(ticks - head, context=context)
        else:
            session.step(ticks, context=context)
    elif "command" in step:
        session.cmd(str(step["command"]), context=context)
    elif "sprite" in step:
        sp = int(step["sprite"])
        settle = int(step.get("settle", 0))
        pt = session.cmd(f"point {sp}", context=context).get("point")
        if pt:
            session.click(int(pt[0]), int(pt[1]), settle=0, context=context)
            if watch_transitions and settle >= 30:
                findings.extend(
                    session.sample_window(
                        min(30, settle), f"{context}:sp{sp}", anomaly_dir=anomaly_dir
                    )
                )
                if settle > 30:
                    session.step(settle - 30, context=context)
            elif settle > 0:
                session.step(settle, context=context)
    elif "click" in step:
        x, y = int(step["click"][0]), int(step["click"][1])
        settle = int(step.get("settle", 0))
        session.click(x, y, settle=0, context=context)
        if watch_transitions and settle >= 30:
            findings.extend(
                session.sample_window(
                    min(30, settle), f"{context}:click_{x}_{y}", anomaly_dir=anomaly_dir
                )
            )
            if settle > 30:
                session.step(settle - 30, context=context)
        elif settle > 0:
            session.step(settle, context=context)

    if "wait" in step:
        target = step["wait"]
        max_ticks = int(step.get("ticks", 18000))
        elapsed = 0
        chunk = 30
        while elapsed < max_ticks:
            st = session.state()
            if _matches_condition(st, target):
                break
            prev_m = st.get("movie", "")
            nxt = session.step(chunk, context=context)
            elapsed += chunk
            if watch_transitions and nxt.get("movie", "") != prev_m:
                mname = nxt.get("movie")
                findings.extend(
                    session.sample_window(18, f"{context}:enter_{mname}", anomaly_dir=anomaly_dir)
                )
    elif watch_transitions and session.last_state.get("movie", "") != before_movie:
        mname = session.last_state.get("movie")
        findings.extend(
            session.sample_window(18, f"{context}:switch_{mname}", anomaly_dir=anomaly_dir)
        )
    return findings


def _discover_hotspots(session: ProbeSession) -> list[tuple[int, int, str]]:
    """Find interactive hotspots on the current screen by probing cursor changes."""
    # Park pointer at corner to establish the neutral cursor hash.
    base_cursor = session.step(2, 2, 2, 0, context="hotspot_base").get("cursor", {}).get("hash")
    hits: list[tuple[int, int, str]] = []
    sps = session.sprites()
    seen_pts: list[tuple[int, int]] = []
    for sp in sps:
        if not sp.get("visible", True):
            continue
        r = sp.get("rect") or [0, 0, 0, 0]
        w, h = r[2] - r[0], r[3] - r[1]
        if w < 12 or h < 12 or (w >= session.width - 10 and h >= session.height - 10):
            continue
        cx = max(0, min(session.width - 1, (r[0] + r[2]) // 2))
        cy = max(0, min(session.height - 1, (r[1] + r[3]) // 2))
        if cy > session.height - 75:
            continue
        if any(abs(cx - ox) < 28 and abs(cy - oy) < 28 for ox, oy in seen_pts):
            continue
        st = session.step(2, cx, cy, 0, context="hotspot_probe")
        cur_hash = st.get("cursor", {}).get("hash")
        if cur_hash != base_cursor:
            seen_pts.append((cx, cy))
            hits.append((cx, cy, f"ch{sp['channel']}:{sp.get('name') or sp.get('member')}"))
    # Coarse grid fallback catches matte/invisible hotspots without distinct bounding rects.
    for gy in range(80, session.height - 90, 90):
        for gx in range(60, session.width - 40, 110):
            if any(abs(gx - ox) < 40 and abs(gy - oy) < 40 for ox, oy in seen_pts):
                continue
            st = session.step(2, gx, gy, 0, context="hotspot_grid")
            if st.get("cursor", {}).get("hash") != base_cursor:
                seen_pts.append((gx, gy))
                hits.append((gx, gy, f"grid_{gx}_{gy}"))
    return hits


def scan_game(
    game: GameSpec,
    *,
    output_dir: Path | None = None,
    window_ticks: int = 36,
    explore: bool = True,
    max_rooms: int = 12,
    date: str | None = None,
) -> dict:
    """Run the Layer-1 automated glitch scan against a built game web site."""
    site_dir = game.dist / "web"
    if not (site_dir / "build.json").exists():
        raise ValueError(
            f"missing web build at {site_dir}; run `director64 web --game {game.slug}` first"
        )
    build = json.loads((site_dir / "build.json").read_text(encoding="utf-8"))
    entry_movie = build["game"]["entry_movie"]
    stage_w = int(build["game"].get("stage_width") or build["game"].get("width") or 800)
    stage_h = int(build["game"].get("stage_height") or build["game"].get("height") or 600)

    out_dir = output_dir or (game.work / "scan")
    out_dir.mkdir(parents=True, exist_ok=True)
    anomaly_dir = out_dir / "anomalies"

    findings: list[GlitchFinding] = []
    # 1. Conversion, static stream, and builtin-arity audits
    model_path = game.work / "model.json"
    program_path = game.work / "program.json"
    findings.extend(audit_conversion(model_path))
    findings.extend(
        audit_program_streams(
            program_path,
            game.work / "converted" / "streams.json",
            model_path,
            media_root=str(game.data.get("port", {}).get("media_root", "")),
            stream_paths=bool(game.data.get("player", {}).get("stream_paths", False)),
        )
    )
    findings.extend(audit_builtin_arities(program_path))
    findings.extend(audit_system_properties(program_path))
    findings.extend(audit_system_property_setters(program_path))
    findings.extend(audit_typed_members_and_methods(program_path))
    findings.extend(audit_member_constructors(program_path, model_path))
    findings.extend(audit_profile_gating(program_path, model_path))
    total_movies = 0
    if model_path.is_file():
        model_meta = json.loads(model_path.read_text(encoding="utf-8"))
        total_movies = len(model_meta.get("movies", ()))

    # 2. Collect authored journeys & visual routes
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
    visits: list[dict] = []
    # Map each movie reached along authored routes to the shortest step prefix
    # that lands on it so BFS explores intermediate hubs (not only dead-end leaves).
    seed_prefixes: dict[str, list[dict]] = {}

    with tempfile.TemporaryDirectory(prefix="d64-scan-") as tmp:
        cap_dir = Path(tmp)

        # Run every authored journey / visual route with single-tick observation windows.
        for rname, steps in routes:
            session = ProbeSession(site_dir, entry_movie, cap_dir, stage_w, stage_h, date=date)
            try:
                for idx, step in enumerate(steps):
                    lbl = step.get("label") or f"step{idx}"
                    ctx = f"{rname}/{lbl}"
                    findings.extend(_run_step(session, step, ctx, True, anomaly_dir))
                    st = session.state()
                    cur_movie = str(st.get("movie", ""))
                    if cur_movie:
                        visited_movies.add(cur_movie)
                        prefix = list(steps[: idx + 1])
                        if cur_movie not in seed_prefixes or len(prefix) < len(
                            seed_prefixes[cur_movie]
                        ):
                            seed_prefixes[cur_movie] = prefix
                    if "label" in step:
                        findings.extend(
                            session.sample_window(
                                window_ticks,
                                f"{ctx}:sample",
                                sweep_pointer=True,
                                anomaly_dir=anomaly_dir,
                            )
                        )
                        visits.append(
                            {
                                "session": rname,
                                "movie": st.get("movie", ""),
                                "frame": int(st.get("frame", 0)),
                                "object_handles": int(st.get("object_handles", 0)),
                                "heap_bytes": int(st.get("heap_bytes", 0)),
                                "idle_count": session.idle_list_count(),
                            }
                        )
                findings.extend(session.runtime_failures)
                findings.extend(session.script_error_findings())
                findings.extend(session.native_trace_findings(rname))
            except RuntimeError as exc:
                st = session.last_state
                findings.append(
                    GlitchFinding(
                        kind="runtime_error",
                        severity="error",
                        movie=str(st.get("movie", "")),
                        frame=int(st.get("frame", 0)),
                        context=rname,
                        summary=str(exc),
                        details={"error": str(exc)},
                    )
                )
            finally:
                session.close()

        # 3. Automated BFS hub/room exploration: seed from every distinct movie
        # reached along authored route prefixes (deepest first, skipping the raw
        # entry movie when deeper movies exist), discover clickable hotspots, enter
        # each reachable room (up to depth 3), and inspect transitions + leaks.
        if explore and routes:

            def _click_and_wait_movie(
                sess: ProbeSession,
                px: int,
                py: int,
                src_movie: str,
                tag: str,
                *,
                watch: bool = True,
            ) -> str | None:
                sess.click(px, py, settle=120, context=f"{tag}_click1")
                if sess.last_state.get("movie") == src_movie:
                    sess.step(600, context=f"{tag}_wait1")
                    sess.click(px, py, settle=0, context=f"{tag}_click2")
                    if watch:
                        findings.extend(
                            sess.sample_window(
                                min(24, window_ticks),
                                f"{tag}:exit_transition",
                                anomaly_dir=anomaly_dir,
                            )
                        )
                    sess.step(96, context=f"{tag}_click2_post")
                for _ in range(15):
                    st_now = sess.step(60, context=f"{tag}_settle")
                    if st_now.get("movie") != src_movie:
                        return str(st_now.get("movie", ""))
                return None

            def _boot_to_path(
                sess: ProbeSession,
                prelude_steps: list[dict],
                path: list[tuple[int, int, str]],
            ) -> str:
                for idx, step in enumerate(prelude_steps):
                    _run_step(sess, step, f"explore/prelude{idx}", False, None)
                cur = str(sess.state().get("movie", ""))
                for step_i, (px, py, plbl) in enumerate(path):
                    nxt = _click_and_wait_movie(
                        sess, px, py, cur, f"explore/replay{step_i}_{plbl}", watch=False
                    )
                    if not nxt:
                        return ""
                    sess.step(1800, context=f"explore/replay_intro_{nxt}")
                    cur = str(sess.state().get("movie", ""))
                return cur

            # BFS queue entries: (prelude_steps, click_path_from_prelude, movie_name)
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
                # Discover hotspots in base_movie.
                disc = ProbeSession(site_dir, entry_movie, cap_dir, stage_w, stage_h, date=date)
                try:
                    if _boot_to_path(disc, base_prelude, base_path) != base_movie:
                        continue
                    hotspots = _discover_hotspots(disc)
                finally:
                    disc.close()

                for hx, hy, hlabel in hotspots:
                    if explored >= max_rooms or attempts >= max_attempts:
                        break
                    attempts += 1
                    session = ProbeSession(
                        site_dir, entry_movie, cap_dir, stage_w, stage_h, date=date
                    )
                    try:
                        if _boot_to_path(session, base_prelude, base_path) != base_movie:
                            continue
                        room_movie = _click_and_wait_movie(
                            session,
                            hx,
                            hy,
                            base_movie,
                            f"explore/{base_movie}/{hlabel}",
                            watch=True,
                        )
                        if not room_movie or room_movie in explored_movies:
                            findings.extend(session.runtime_failures)
                            findings.extend(session.script_error_findings())
                            continue
                        explored_movies.add(room_movie)
                        visited_movies.add(room_movie)
                        explored += 1
                        new_path = [*base_path, (hx, hy, hlabel)]
                        queue.append((base_prelude, new_path, room_movie))

                        # Sample right after room entry (catches transitions & intro glitches).
                        findings.extend(
                            session.sample_window(
                                window_ticks,
                                f"explore/{room_movie}:entry",
                                anomaly_dir=anomaly_dir,
                            )
                        )
                        # Let room intro settle, then sample the active scene.
                        session.step(1800, context=f"explore/{room_movie}_intro")
                        findings.extend(
                            session.sample_window(
                                window_ticks,
                                f"explore/{room_movie}:active",
                                sweep_pointer=True,
                                anomaly_dir=anomaly_dir,
                            )
                        )
                        # Exercise up to 3 interactive spots inside the room.
                        room_spots = _discover_hotspots(session)
                        for rx, ry, rlabel in room_spots[:3]:
                            session.click(
                                rx, ry, settle=180, context=f"explore/{room_movie}/{rlabel}"
                            )
                            if session.last_state.get("movie") != room_movie:
                                break
                            findings.extend(
                                session.sample_window(
                                    window_ticks,
                                    f"explore/{room_movie}/{rlabel}:play",
                                    sweep_pointer=True,
                                    anomaly_dir=anomaly_dir,
                                )
                            )
                        st = session.state()
                        visits.append(
                            {
                                "session": f"explore:{room_movie}",
                                "movie": st.get("movie", ""),
                                "frame": int(st.get("frame", 0)),
                                "object_handles": int(st.get("object_handles", 0)),
                                "heap_bytes": int(st.get("heap_bytes", 0)),
                                "idle_count": session.idle_list_count(),
                            }
                        )
                        findings.extend(session.runtime_failures)
                        findings.extend(session.script_error_findings())
                        findings.extend(session.native_trace_findings(f"explore/{room_movie}"))
                    except RuntimeError as exc:
                        st = session.last_state
                        findings.append(
                            GlitchFinding(
                                kind="runtime_error",
                                severity="error",
                                movie=str(st.get("movie", "")),
                                frame=int(st.get("frame", 0)),
                                context=f"explore/{base_movie}/{hlabel}",
                                summary=str(exc),
                                details={"error": str(exc)},
                            )
                        )
                    finally:
                        session.close()

    findings.extend(detect_revisit_leaks(visits))

    # Deduplicate identical findings across routes.
    deduped: list[GlitchFinding] = []
    seen_keys: set[tuple[str, str, int, str]] = set()
    for f in findings:
        key = (f.kind, f.movie, f.frame, f.summary)
        if key not in seen_keys:
            seen_keys.add(key)
            deduped.append(f)

    visited_sorted = sorted(m for m in visited_movies if m)
    report = {
        "game": game.slug,
        "date": date,
        "visited_movies": visited_sorted,
        "total_movies": total_movies,
        "coverage_ratio": round(len(visited_sorted) / total_movies, 4) if total_movies else None,
        "finding_count": len(deduped),
        "error_count": sum(1 for f in deduped if f.severity == "error"),
        "warning_count": sum(1 for f in deduped if f.severity == "warning"),
        "findings": [f.to_dict() for f in deduped],
        "visits": visits,
    }
    (out_dir / "scan-report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return report


def main(game: GameSpec, argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="director64 scan")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--window-ticks", type=int, default=36)
    parser.add_argument("--no-explore", action="store_true")
    parser.add_argument("--max-rooms", type=int, default=10)
    parser.add_argument(
        "--date",
        help="virtual calendar date YYYY-MM-DD (DIRECTOR64_PROBE_DATE)",
    )
    parser.add_argument(
        "--strict",
        action="store_true",
        help="exit non-zero if any error finding is reported",
    )
    args = parser.parse_args(argv)
    if args.date is not None:
        try:
            datetime.strptime(args.date, "%Y-%m-%d")
        except ValueError:
            parser.error("--date must be a valid YYYY-MM-DD calendar date")

    report = scan_game(
        game,
        output_dir=args.output,
        window_ticks=args.window_ticks,
        explore=not args.no_explore,
        max_rooms=args.max_rooms,
        date=args.date,
    )
    cov = (
        f"{len(report['visited_movies'])}/{report['total_movies']}"
        if report.get("total_movies")
        else str(len(report["visited_movies"]))
    )
    print(
        f"{game.slug}: visited {cov} movie(s) "
        f"({', '.join(report['visited_movies'])}) — "
        f"{report['error_count']} error(s), {report['warning_count']} warning(s)"
    )
    for item in report["findings"]:
        sev = item["severity"].upper()
        print(f"  [{sev:7}] {item['kind']:24} {item['movie']} f{item['frame']}: {item['summary']}")
    out_path = (args.output or (game.work / "scan")) / "scan-report.json"
    print(f"report: {out_path}")
    return 1 if (args.strict and report["error_count"] > 0) else 0
