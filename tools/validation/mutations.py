#!/usr/bin/env python3
"""Prove regression oracles reject historical classes of silent faults.

Only isolated copies under build/ are mutated; the worktree and game data are
never modified. Controls must pass and each injected defect must be detected.
"""

from __future__ import annotations

import hashlib
import json
import os
import resource
import shutil
import subprocess
from pathlib import Path


def main() -> int:
    root = Path(__file__).resolve().parents[2]
    output = root / "build/validation/mutations"
    output.mkdir(parents=True, exist_ok=True)
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    flags = ["-std=c17", "-O1", "-g", "-Wall", "-Wextra", "-Werror", "-pedantic",
             "-DDIRECTOR64_DIRECTOR_VERSION=10", "-DDIRECTOR64_EXTENDED_D6=1",
             "-DDIRECTOR64_NATIVE_STAGE=1", "-DDIRECTOR64_D85=1"]
    flags += [f"-I{root / path}" for path in (
        "runtime/director", "runtime/flash", "runtime/lingo", "runtime/interaction",
        "runtime/storage", "runtime/compositor", "runtime/session")]
    cases = [
        {"id": "old-stage-bounds", "test": "tests/native/test_probe_state.c",
         "source": "runtime/session/probe_state.inc", "compositor": False,
         "replace": [
             ("director.profile.stage_width ? director.profile.stage_width : 640u", "639u"),
             ("director.profile.stage_height ? director.profile.stage_height : 480u", "479u"),
         ]},
        {"id": "stale-scene", "test": "tests/native/test_web_metamorphic.c",
         "source": "runtime/compositor/compositor.c", "compositor": True,
         "replace": [("c->revision == d->visual_revision &&", "")]},
        {"id": "opaque-popup", "test": "tests/native/test_director_d85_blend.c",
         "source": "runtime/director/properties.c", "compositor": False,
         "replace": [("s->auto_mask |= DG_BLEND;", "")]},
        {"id": "full-film-scan", "test": "tests/native/test_web_film_work.c",
         "source": "runtime/compositor/compositor.c", "compositor": True,
         # Separable film axes also keep the scan tight; remove both.
         "replace": [("if(!c->film_clip_disabled) {cl=tl;ct=tt;cr=tr;cb=tb;}",
                      "if(false) {cl=tl;ct=tt;cr=tr;cb=tb;}"),
                     ("!c->film_clip_disabled &&\n      dg_film_transform_separable",
                      "false &&\n      dg_film_transform_separable")]},
        {"id": "film-axis-phase", "test": "tests/native/test_web_film_work.c",
         "source": "runtime/compositor/compositor.c", "compositor": True,
         "replace": [("x + 0.5f, &sample_x)", "x + 0.25f, &sample_x)")]},
        {"id": "ignored-idle-period", "test": "tests/native/test_idle_period.c",
         "source": "runtime/director/director.c", "compositor": False,
         "replace": [("d->idle_handler_period > 0 ?", "false ?")]},
        {"id": "hidden-inverse-offender", "test": "tests/native/test_web_film_work.c",
         "source": "runtime/compositor/compositor.c", "compositor": True,
         "replace": [("if(pixels>samples*WC_INVERSE_SCAN_RATIO && "
                      "waste>bad->pixels-bad->sampled_pixels)",
                      "if(pixels>samples*WC_INVERSE_SCAN_RATIO && waste>previous && "
                      "waste>bad->pixels-bad->sampled_pixels)")]},
        {"id": "mask-ink-fallback", "test": "tests/native/test_mask_ink_work.c",
         "source": "runtime/compositor/compositor.c", "compositor": True,
         "replace": [("if (d85 && ink == 9 && opacity && (row[x] >> 24) == 255)",
                      "if (false && d85 && ink == 9 && opacity && (row[x] >> 24) == 255)")]},
        {"id": "disabled-damage-rects", "test": "tests/native/test_mask_ink_work.c",
         "source": "runtime/compositor/compositor.c", "compositor": True,
         "replace": [("if (snap_ok && !c->damage_disabled && c->damage_valid && c->drawn &&",
                      "if (false && snap_ok && !c->damage_disabled && c->damage_valid && c->drawn &&")]},
    ]
    results = []
    for case in cases:
        case_dir = output / case["id"]
        case_dir.mkdir(exist_ok=True)
        source = (root / case["source"]).read_text()
        changed = source
        for before, after in case["replace"]:
            if before not in changed:
                raise ValueError(f"mutation no longer applies: {case['id']}")
            changed = changed.replace(before, after)
        runs = {}
        for kind, content in (("control", source), ("mutant", changed)):
            tree = case_dir / kind
            for name in (case["source"], case["test"]):
                (tree / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(root / name, tree / name)
            (tree / case["source"]).write_text(content)
            binary = tree / "contract"
            director = (tree if case["source"] == "runtime/director/director.c" else root)
            properties = (tree if case["source"] == "runtime/director/properties.c" else root)
            sources = [tree / case["test"], director / "runtime/director/director.c",
                       properties / "runtime/director/properties.c",
                       root / "runtime/director/d5.c",
                       root / "runtime/director/d6.c",
                       root / "runtime/director/d10.c",
                       root / "runtime/director/media.c",
                       root / "runtime/director/text_fields.c",
                       root / "runtime/director/film_children.c",
                       root / "runtime/director/linked_windows.c",
                       root / "runtime/director/imaging.c", root / "runtime/director/user_files.c",
                       root / "runtime/flash/avm1.c", root / "runtime/flash/avm1_native.c",
                       root / "runtime/flash/flash_runtime.c", root / "runtime/flash/flash_bridge.c",
                       root / "runtime/lingo/lingo_runtime.c"]
            if case["compositor"]:
                sources += [tree / case["source"],
                            root / "runtime/compositor/compositor_images.c",
                            root / "runtime/compositor/compositor_text.c",
                            root / "runtime/compositor/compositor_cursor.c",
                            root / "runtime/director/shape.c"]
            subprocess.run([os.environ.get("CC", "cc"), *flags, *map(str, sources),
                            "-lm", "-o", str(binary)], cwd=root, check=True)
            with (tree / "result.log").open("w") as log:
                result = subprocess.run([binary], stdout=log, stderr=log, timeout=60, check=False)
            runs[kind] = result.returncode
        result = {"id": case["id"], "control_exit": runs["control"], "mutant_exit": runs["mutant"],
                  "source_sha256": hashlib.sha256(source.encode()).hexdigest(),
                  "passing": runs["control"] == 0 and runs["mutant"] != 0}
        results.append(result)
        print(json.dumps(result), flush=True)
    report = {"schema_version": 1, "status": "passing" if all(r["passing"] for r in results)
              else "failed", "results": results}
    (output / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    return int(report["status"] != "passing")


if __name__ == "__main__":
    raise SystemExit(main())
