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
        ("old-stage-bounds", "probe_state", "session/probe_state.inc",
         "director.profile.stage_width ? director.profile.stage_width : 640u", "639u"),
        ("stale-scene", "web_metamorphic", "src/compositor/core.rs",
         "&& (*c).revision == (*d).visual_revision", ""),
        ("wrong-third-cast", "d85_cast_lookup", "src/director/core.rs",
         "        cast << 16\n", "        (cast - 1) << 17\n"),
        ("stale-sprite-cursor", "d85_cast_lookup", "src/director/core.rs",
         "next.resource = -1;", "next.resource = (*target).resource;"),
        ("ignored-behavior-swap", "d85_cast_lookup", "src/director/core.rs",
         "d10_swap_member(d, behavior.script)", "behavior.script"),
        ("opaque-popup", "director_d85_blend", "src/director/properties.rs",
         "(*s).auto_mask |= DG_BLEND;", ""),
        ("full-film-scan", "web_film_work", "src/compositor/core.rs",
         "!(*c).film_clip_disabled", "false"),
        ("film-axis-phase", "web_film_work", "src/compositor/core.rs",
         "x as f32 + 0.5, &mut sample_x", "x as f32 + 0.25, &mut sample_x"),
        ("ignored-idle-period", "idle_period", "src/director/core.rs",
         "if (*d).idle_handler_period > 0 {", "if false {"),
        ("hidden-inverse-offender", "web_film_work", "src/compositor/core.rs",
         "&& waste > bad.pixels", "&& waste > previous && waste > bad.pixels"),
        ("mask-ink-fallback", "mask_ink_work", "src/compositor/core.rs",
         "mask_ink_fallback_pixels += work.mask_fallback;",
         "mask_ink_fallback_pixels += work.mask_fallback + work.mask_fast;"),
        ("disabled-damage-rects", "mask_ink_work", "src/compositor/core.rs",
         "&& !(*c).damage_disabled", "&& false"),
    ]
    # Use one isolated crate and one incremental target. Restore each source
    # before the next build so only the requested change is ever under test.
    tree = output / "tree"
    if tree.exists():
        shutil.rmtree(tree)
    shutil.copytree(root / "runtime", tree / "runtime", copy_function=shutil.copy, ignore=shutil.ignore_patterns("target"))
    target = output / "target"
    env = os.environ | {"CARGO_PROFILE_RELEASE_OPT_LEVEL": "1",
                        "CARGO_PROFILE_RELEASE_INCREMENTAL": "true"}
    env.pop("DIRECTOR64_PROFILE_RS", None)

    def build():
        subprocess.run(["cargo", "build", "--release", "--lib", "--locked",
                        "--target-dir", str(target)], cwd=tree / "runtime", env=env, check=True)

    def run(test, name):
        folder = output / name
        folder.mkdir(exist_ok=True)
        source = tree / "tests/native" / f"test_{test}.c"
        source.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(root / source.relative_to(tree), source)
        binary = folder / test
        subprocess.run([os.environ.get("CC", "cc"), *flags, str(source),
                        str(target / "release/libdirector64_runtime.a"),
                        "-lpthread", "-ldl", "-lm", "-o", str(binary)], check=True)
        with (folder / f"{test}.log").open("w") as log:
            return subprocess.run([binary], stdout=log, stderr=log, timeout=60).returncode

    build()
    controls = {test: run(test, "controls") for test in sorted({c[1] for c in cases})}
    if any(controls.values()):
        raise RuntimeError(f"unmodified controls failed: {controls}")
    results = []
    for name, test, source, before, after in cases:
        path = tree / "runtime" / source
        original = path.read_text()
        if before not in original:
            raise ValueError(f"mutation no longer applies: {name}")
        try:
            path.write_text(original.replace(before, after))
            build()
            code = run(test, name)
        finally:
            path.write_text(original)
        result = {"id": name, "control_exit": controls[test], "mutant_exit": code,
                  "source_sha256": hashlib.sha256(original.encode()).hexdigest(),
                  "passing": code > 0 or code == -6}
        results.append(result)
        print(json.dumps(result), flush=True)
    report = {"schema_version": 1, "status": "passing" if all(r["passing"] for r in results)
              else "failed", "results": results}
    (output / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    return int(report["status"] != "passing")


if __name__ == "__main__":
    raise SystemExit(main())
