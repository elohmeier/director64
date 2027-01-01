"""Conservative dispatch analysis for the current player, independent of coverage credit."""

from __future__ import annotations

import re
from collections import defaultdict

# Include callbacks even when a profile lacks the corresponding service.
# Keep in sync with runtime/src/director/ and compiler/src/normalize.rs.
ROOTS = frozenset(
    [
        "preparemovie",
        "startmovie",
        "stopmovie",
        "beginsprite",
        "endsprite",
        "prepareframe",
        "enterframe",
        "exitframe",
        "keydown",
        "keyup",
        "mousedown",
        "mouseup",
        "mouseupoutside",
        "mouseenter",
        "mouseleave",
        "mousewithin",
        "mouseoutside",
        "rightmousedown",
        "rightmouseup",
        "startrollover",
        "endrollover",
        "cuepassed",
        "hyperlinkclicked",
        "idle",
        "stepframe",
        "timeout",
        "miawzu",
        "new",
        "openwindow",
        "closewindow",
        "activatewindow",
        "deactivatewindow",
        "resizewindow",
        # Calls inserted by the compiler during statement lowering.
        "count",
        "getat",
        "tell_stage",
        "tell_end",
        "tell_window",
        "tell_child",
        "undecompiled_bytecode",
        "sprite_frame",
        "sprite_lastframe",
        "sprite_lastchannel",
        "sprite_go",
        "sendsprite",
    ]
)
PRIMARY = {"mousedownscript", "mouseupscript", "keydownscript", "keyupscript", "timeoutscript"}
SELECTORS = {"call": 0, "sendallsprites": 0, "sendsprite": 1}


def inventory(lines):
    boundary = lines.index("")
    profile = lines[0]
    if profile not in {"plain", "extended", "other"}:
        raise ValueError("unknown dispatch profile")
    scripts = {tuple(map(int, row.split("\t"))) for row in lines[1:boundary]}
    owners = {}
    for row in lines[boundary + 1 :]:
        file, key = row.split("\t", 1)
        if key in owners:
            raise ValueError("duplicate packaged handler")
        owners[key] = int(file)
    return profile, scripts, owners


def _nodes(value, extended):
    if isinstance(value, dict):
        yield value
        for key, child in value.items():
            # d6_get reports Projector for the extended profile. Omit only
            # branches guarded exclusively by a literal Author comparison.
            if (
                extended
                and key == "branches"
                and value.get("op") == "case"
                and value.get("selector") == ["the", "runmode"]
            ):
                child = [b for b in child if b.get("values") != [["string", "Author"]]]
            yield from _nodes(child, extended)
    elif isinstance(value, list):
        if value and isinstance(value[0], str):
            yield value
        for child in value:
            yield from _nodes(child, extended)


def _targets(handler, extended, shadows_empty, shadows_script):
    """Yield every named edge or None for a computed selector."""
    for node in _nodes(handler["body"], extended):
        if isinstance(node, dict):
            if node.get("op") not in {"set", "delete"}:
                continue
            target = node.get("target", [])
            if not any(
                len(n) > 1 and isinstance(n[1], str) and n[1].lower() in PRIMARY
                for n in _nodes(target, extended)
                if isinstance(n, list)
            ):
                continue
            if node["op"] != "set" or target[0] != "the":
                # A chunk edit can assemble a name from partial strings.
                yield None
                continue
            selector = node["value"]
            if selector == ["variable", "empty"] and not shadows_empty:
                continue
        elif node[0] in ("call", "method") and len(node) >= 3:
            name = node[1].lower()
            yield name
            args = node[2] if node[0] == "call" else [node[2], *node[3]]
            if name == "do":
                yield None
                continue
            if name == "new" and len(args) in (3, 4):
                # Timeout.new(delay, selector [, target]). A script
                # reference constructs an ordinary script instance.
                if not shadows_script and args[0][:2] == ["call", "script"]:
                    continue
                selector = args[2]
            elif name in SELECTORS and len(args) > SELECTORS[name]:
                selector = args[SELECTORS[name]]
            else:
                continue
        else:
            continue
        if selector[0] not in ("string", "symbol"):
            yield None
        else:
            text = selector[1].lower()
            yield text
            yield from re.findall(r"[a-z0-9_]+", text)
            # Fixed buffers for timeout objects, timeoutScript, primary
            # input scripts and sendSprite include a trailing NUL.
            raw = text.encode()
            for limit in (23, 31, 63, 79):
                if len(raw) > limit:
                    yield raw[:limit].decode(errors="ignore")


def _shadows_empty(handler):
    # The compiler can bind a variable to a global declared in another script.
    for field in ("parameters", "script_globals", "properties"):
        if any(name.lower() == "empty" for name in handler[field]):
            return True
    return any(
        isinstance(node, dict)
        and (
            node.get("target") == ["variable", "empty"]
            or node.get("variable") == "empty"
            or "empty" in node.get("names", ())
        )
        for node in _nodes(handler["body"], False)
    )


def audit(handlers, package, player):
    """Merge same-named callees across all casts, movies and receiver types."""
    profile, scripts, owners = package
    shadows_empty = any(_shadows_empty(h) for h in handlers.values())
    shadows_script = any(h["name"].lower() == "script" for h in handlers.values())
    edges = defaultdict(set)
    for h in handlers.values():
        edges[h["name"].lower()].update(
            _targets(h, profile == "extended", shadows_empty, shadows_script)
        )
    reachable = set(ROOTS)
    pending = list(reachable)
    unresolved = set()
    while pending:
        caller = pending.pop()
        for target in edges.get(caller, ()):
            if target is None:
                unresolved.add(caller)
            elif target not in reachable:
                reachable.add(target)
                pending.append(target)
    result = dict(unresolved=sorted(unresolved), no_path=[], no_score=[], conflicts=[])
    if unresolved:
        return result
    explicit_exit = any("exitframe" in targets for targets in edges.values())
    for key, h in handlers.items():
        name = h["name"].lower()
        if not name.isascii():
            continue
        if name not in reachable:
            result["no_path"].append(key)
        elif (
            name == "exitframe"
            and profile == "plain"
            and not explicit_exit
            and h["script_type"] == "BehaviorScript"
            and (owners[key], h["member"]) not in scripts
        ):
            result["no_score"].append(key)
    conflicts = set(player).intersection(result["no_path"] + result["no_score"])
    if conflicts:
        result.update(conflicts=sorted(conflicts), no_path=[], no_score=[])
    return result
