"""Resolve authored gameplay once, replay exactly those inputs in observation backends."""

from __future__ import annotations

import hashlib
import json
import os
from collections import defaultdict
from pathlib import Path

from .. import convert, web
from . import journeys
from .fuzz import Probe, ProbeFailure


def verified_build(game) -> dict:
    if os.getenv("DIRECTOR64_PROBE_FLASH") or os.getenv("DIRECTOR64_PROBE_SEED", "42") != "42":
        raise ValueError("unset probe flash and seed overrides before validating a build")
    site = game.dist / "web"
    b = json.loads((site / "build.json").read_text())
    manifest = json.loads((game.work / "converted/manifest.json").read_text())
    if not (
        b["game"]["slug"] == game.slug
        and b["profile"]["source"] == game.source["id"]
        and manifest["source_sha256"] == game.source["sha256"]
        and all(manifest.get(k) == v for k, v in game.image_identity.items())
        and manifest["profile_sha256"] == convert.profile_sha256(game)
        and b["conversion"] == manifest["converter"] == convert.converter_revision(game.root)
        and b["runtime"]["inputs_sha256"] == web.runtime_inputs(game)
        and b["runtime"]["abi"] == manifest["abi"] == web.abi_digest(game.root).hex()
        and web.sha256(site / "director64.wasm") == b["runtime"]["wasm_sha256"]
        and web.sha256(site / "game.d64p")
        == b["package"]["sha256"]
        == manifest["sha256"]["game.d64p"]
        and web.sha256(site / "director64.mjs")
        == web.sha256(game.root / "platforms/web/director64.mjs")
        and all(web.sha256(site / file) == digest for file, digest in b["player_sha256"].items())
    ):
        raise ValueError(f"{game.slug}: stale player or package, rebuild with director64 web")
    for kind in web.PACKS:
        if manifest["bytes"][kind + ".bin"]:
            asset = site / "assets" / kind
            if web.sha256(asset.with_suffix(".bin")) != manifest["sha256"][
                kind + ".bin"
            ] or json.loads(asset.with_suffix(".json").read_text()) != json.loads(
                (game.work / "converted" / f"{kind}.json").read_text()
            ):
                raise ValueError(f"{game.slug}: stale {kind} pack")
    return b


def from_journey(record: dict) -> list[dict]:
    """Turn state-indexed checkpoints into annotations on the command that reached them."""
    if record.get("error"):
        raise ValueError(record["error"])
    states = record["states"]
    commands = record["commands"]
    if len(states) != len(commands) + 1:
        raise ValueError("journey lost a command or state")
    labels = defaultdict(list)
    for cp in record["checkpoints"]:
        if not 0 <= cp["state"] < len(states):
            raise ValueError("unreached checkpoint")
        labels[cp["state"]].append(cp["label"])
    if not labels:
        raise ValueError("route reached no checkpoints")
    steps = []
    for index, (cmd, st) in enumerate(zip(["state", *commands], states, strict=True)):
        keys = ("movie", "frame", "tick", "save_generation", "saves", "globals", "sounds")
        step = {"command": cmd, "expected": {k: st[k] for k in keys if k in st}}
        if labels[index]:
            step["label"] = "+".join(labels[index])
        steps.append(step)
    for check in record.get("checks", []):
        steps[check["at"]].setdefault("checks", []).append(check)
    return steps


def from_metrics(path: Path) -> list[dict]:
    """A legacy worker can own multiple fresh boots. Reboots within one keep their saves."""
    steps = []
    for line in path.read_text().splitlines():
        row = json.loads(line)
        cmd = row["command"]
        verb = cmd.split()[0]
        if verb in ("point", "inspect", "sprites"):
            continue
        if verb not in ("boot", "state", "step", "pad", "key", "text", "reboot", "document"):
            raise ValueError(f"unsupported recorded command {verb}")
        if row.get("script_errors"):
            raise ValueError(f"script error at command {row['index']}")
        expected = {
            key: row[key] for key in ("movie", "frame", "tick", "save_generation") if key in row
        }
        step = {"command": "state" if cmd == "boot" else cmd, "expected": expected}
        if steps and steps[-1]["expected"]["movie"] != row["movie"]:
            step["label"] = f"enter-{row['index']}"
        steps.append(step)
    if len(steps) < 2:
        raise ValueError("empty legacy replay")
    steps[-1].setdefault("label", "complete")
    return steps


def recorded_sessions(plan, folder):
    if not plan.get("legacy"):
        return [from_journey(json.loads((folder / "replay.json").read_text()))]
    cases = [from_metrics(p) for p in sorted((folder / "metrics").glob("*.jsonl"))]
    if not cases:
        raise ValueError("legacy journey recorded no sessions")
    return cases


def verify_sessions(game, plan, folder, date, timeout):
    """Check all ordinary playback boundaries against an instrumented replay."""
    env = os.environ | {"DIRECTOR64_PROBE_DATE": date, "DIRECTOR64_PROBE_DIAGNOSTICS": "coverage"}
    env.pop("DIRECTOR64_PROBE_METRICS", None)
    sessions = []
    for i, steps in enumerate(recorded_sessions(plan, folder), 1):
        ids = InstanceIds()
        probe = Probe(web.probe_path(game), game.data["port"]["entry_movie"],
                      folder / f"verify-{i}.stderr", env, timeout=timeout)
        try:
            for index, step in enumerate(steps):
                cmd = step["command"]
                ticks = int(cmd.split()[1]) if cmd.startswith(("step ", "pad ")) else 0
                state = probe.send(cmd, ticks) if index else probe.receive(120)
                if "diagnostics" not in state:
                    raise RuntimeError("missing instrumented state")
                verify_step(state, step, ids)
            outcome = probe.close()
            if outcome.kind != "ok":
                raise ProbeFailure(outcome)
        except (RuntimeError, ProbeFailure) as error:
            raise ValueError(f"session {i}, command {index} ({cmd}): {error}") from error
        finally:
            if not probe.stderr_file.closed:
                probe.kill()
        session = {"seed": 42, "date": date, "source": game.source["sha256"],
                   "initial_save": "erased", "commands_sha256": command_hash(steps),
                   "boundaries": len(steps)}
        (folder / f"verified-{i}.json").write_text(json.dumps(session | {"steps": steps}) + "\n")
        sessions.append(session)
    return sessions


def resolve(game, output: Path, date: str | None = None, *, extra_plans=()) -> tuple[list, list]:
    """Only import successful live executions. Keep each session independently replayable."""
    if not output.resolve().is_relative_to((game.root / "build").resolve()):
        raise ValueError("route evidence must stay under build/")
    date = date or journeys.calendar_date()
    routes, failed = [], []
    sources = [("journey:" + p["name"], p) for p in journeys.plans(game)]
    for path in sorted(game.directory.glob("visual*.json")):
        sources.append(("route:" + path.stem, json.loads(path.read_text())))
    sources.extend(("breadth:" + p["name"], p) for p in extra_plans)
    for name, plan in sources:
        folder = output / "routes" / name.replace(":", "-")
        try:
            if plan.get("legacy"):
                result = journeys.run_case(game, plan, folder, 600, None, 1.25, 1.1, date=date)
                if result["status"] != "passing":
                    raise ValueError(
                        result.get("detail") or result.get("error") or "legacy failure"
                    )
            else:
                journeys.run_script(game, plan, folder, date=date)
            cases = recorded_sessions(plan, folder)
            for i, steps in enumerate(cases, 1):
                route = name if len(cases) == 1 else f"{name}-{i}"
                if "keyboard-shortcut" in plan.get("covers", []):
                    steps[0]["shortcut"] = True
                routes.append((route, steps))
                (folder / f"resolved-{i}.json").write_text(
                    json.dumps(
                        {
                            "route": route,
                            "seed": 42,
                            "date": date or os.getenv("DIRECTOR64_PROBE_DATE"),
                            "source": game.source["sha256"],
                            "initial_save": "erased",
                            "steps": steps,
                            "commands_sha256": command_hash(steps),
                        }
                    )
                    + "\n"
                )
        except (ValueError, RuntimeError, OSError, ProbeFailure) as exc:
            failed.append({"route": name, "error": str(exc)})
    return routes, failed


def command_hash(steps):
    return hashlib.sha256(json.dumps([s["command"] for s in steps]).encode()).hexdigest()


class InstanceIds:
    """Compare aliases and lifetime across checkpoints, independent of temporary allocations."""

    def __init__(self):
        self.ids = ({}, {})

    def normalize(self, value, side):
        from .parity import INSTANCE

        if isinstance(value, dict):
            return {k: self.normalize(value[k], side) for k in sorted(value)}
        if isinstance(value, list):
            return [self.normalize(v, side) for v in value]
        if isinstance(value, str):
            ids = self.ids[side]
            return INSTANCE.sub(lambda m: f"<instance #{ids.setdefault(m[1], len(ids))}>", value)
        return value


def verify_step(state, step, identities=None):
    if state.get("script_errors") or state.get("error") or state.get("quit"):
        raise RuntimeError(
            state.get("error") or state.get("last_script_error") or "unexpected exit"
        )
    if identities is None:
        identities = InstanceIds()
    if step.get("command") == "reboot":
        identities.ids = ({}, {})
    for key, expected in step["expected"].items():
        actual = state.get(key)
        if key == "globals":
            expected = identities.normalize(expected, 0)
            actual = identities.normalize(actual, 1)
        if key not in state or actual != expected:
            raise RuntimeError(
                f"{key}: expected {str(expected)[:180]}, got {str(state.get(key))[:180]}"
            )


def split_tail(command, samples, stride=1):
    """Return a prefix and an observation interval ending on the last requested tick."""
    if samples < 1 or stride < 1:
        raise ValueError("sample count and stride must be positive")
    if not command.startswith(("step ", "pad ")):
        return command, 1, None
    verb, count, args = command.split(" ", 2)
    ticks = int(count)
    count = min(samples, 1 + max(0, ticks - 1) // stride)
    return f"{verb} {ticks - (count - 1) * stride} {args}", count, f"{verb} {stride} {args}"
