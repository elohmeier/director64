"""Choose small, typed argument vectors for isolated Lingo handler probes."""

from collections import Counter, defaultdict
from collections.abc import Iterable, Iterator
from math import isfinite

from director64.lingo import walk

type Script = tuple[str, str, int]
type Vector = tuple[str, ...]
type CallArgs = tuple[str | None, ...]

_EVENTS = frozenset(
    {
        "preparemovie",
        "startmovie",
        "stopmovie",
        "beginsprite",
        "endsprite",
        "prepareframe",
        "enterframe",
        "exitframe",
        "idle",
        "mousedown",
        "mouseup",
        "mouseupoutside",
        "mouseenter",
        "mouseleave",
        "mousewithin",
        "mouseoutside",
        "keydown",
        "keyup",
        "timeout",
        "rightmousedown",
        "rightmouseup",
        "getpropertydescriptionlist",
        "getbehaviordescription",
        "getbehaviortooltip",
    }
)
_KINDS = {
    "integer": "n:1",
    "float": "n:1.0",
    "number": "n:1",
    "string": "s:test",
    "symbol": "y:test",
    "list": "l:",
    "proplist": "p:",
    "point": "t:1,1",
    "rect": "r:0,0,1,1",
    "sprite": "c:1",
    "member": "m:1",
    "void": "z:",
}
_PREDICATES = {
    "integerp": "integer",
    "floatp": "float",
    "numberp": "number",
    "stringp": "string",
    "symbolp": "symbol",
    "listp": "list",
    "ilk": "ilk",
}
_PROPERTY_VALUES = {
    "rect": _KINDS["rect"],
    "loc": _KINDS["point"],
    "mouseloc": _KINDS["point"],
    "member": _KINDS["member"],
    "spritenum": "n:1",
    "membernum": "n:1",
    "keycode": "n:1",
    "name": "s:test",
    "text": "s:test",
    "key": "s:a",
    "filename": "s:test",
}


def has_receiver(handler: dict) -> bool:
    """Whether the recovered signature explicitly declares a leading `me`."""
    parameters = handler.get("parameters", ())
    return bool(parameters and parameters[0].lower() == "me")


def _script(handler: dict) -> Script:
    return handler["movie"].lower(), handler["cast"].lower(), handler["member"]


def _tag(node: object) -> str:
    return node[0] if isinstance(node, list) and node and isinstance(node[0], str) else ""


def _variable(node: object) -> str:
    return node[1].lower() if _tag(node) == "variable" else ""


def _text(value: str, kind: str) -> str | None:
    if len(value) <= 100 and all(" " <= char <= "~" for char in value):
        return f"{kind}:{value}"
    return None


def _number(value: int | float) -> str | None:
    return f"n:{value}" if abs(value) < 2**53 and isfinite(value) else None


def _value(expr: list) -> str | None:
    tag = _tag(expr)
    if tag == "number":
        return _number(expr[1])
    if tag in {"string", "symbol"}:
        return _text(expr[1], "s" if tag == "string" else "y")
    if tag == "unary" and expr[1] in {"-", "+"} and _tag(expr[2]) == "number":
        return _number((-1 if expr[1] == "-" else 1) * expr[2][1])
    if tag == "variable":
        return {"void": "z:", "true": "n:1", "false": "n:0"}.get(expr[1].lower())
    if tag in {"list", "proplist"}:
        return _KINDS[tag]
    if tag in {"get", "the"}:
        return _PROPERTY_VALUES.get(expr[1].lower())
    if tag == "reference":
        kind, number = expr[1:3]
        if kind in {"sprite", "member", "cast"}:
            limit = 1000 if kind == "sprite" else 65536
            if _tag(number) == "number" and type(number[1]) is int and 0 < number[1] < limit:
                return f"{'c' if kind == 'sprite' else 'm'}:{number[1]}"
            return _KINDS["sprite" if kind == "sprite" else "member"]
    if tag == "call" and (name := expr[1].lower()) in _KINDS:
        if name in {"point", "rect"} and len(expr[2]) == (2 if name == "point" else 4):
            parts = [_value(arg) for arg in expr[2]]
            if all(part and part.startswith("n:") for part in parts):
                return f"{_KINDS[name][0]}:{','.join(part[2:] for part in parts)}"
        if name in {"sprite", "member"}:
            return _value(["reference", name, expr[2][0]]) if expr[2] else None
        return _KINDS[name]
    return None


def _call(expr: list) -> tuple[str, list | None, list] | None:
    """Extract selector, receiver and explicit arguments from common call forms."""
    tag = _tag(expr)
    if tag == "method":
        return expr[1].lower(), expr[2], expr[3]
    if tag != "call":
        return None
    name, args = expr[1].lower(), expr[2]
    if name in {"call", "sendsprite", "sendallsprites"}:
        selector = 1 if name == "sendsprite" else 0
        count = 1 if name == "sendallsprites" else 2
        if len(args) >= count and _tag(args[selector]) in {"symbol", "string"}:
            return args[selector][1].lower(), args[1 - selector] if count == 2 else [], args[count:]
        return None
    if args:
        first = args[0]
        if _variable(first) == "me" or (_tag(first) == "call" and first[1].lower() == "script"):
            return name, first, args[1:]
        if name == "new" and _tag(first) in {"string", "symbol"}:
            return name, ["call", "script", [first]], args[1:]
    return name, None, args


def _model_inputs(model: dict) -> tuple[dict[str, set[Script]], dict[str, list[tuple[str, str]]]]:
    names = defaultdict(set)
    cues = defaultdict(list)
    for movie in model.get("movies", ()):
        casts = {cast["number"]: cast for cast in movie["casts"]}
        for member in movie["members"]:
            cast = casts[member["cast"]]
            owner = (cast.get("file") or movie["sourceName"]).lower()
            if member["type"] == 11 and member["name"]:
                names[member["name"].lower()].add((owner, cast["name"].lower(), member["number"]))
            for number, cue in enumerate(member.get("cuePoints", ()), 1):
                if label := _text(cue["name"], "s"):
                    cues[owner].append((f"n:{number}", label))
    return names, cues


def _statements(body: Iterable[dict]) -> Iterator[dict]:
    for stmt in body:
        yield stmt
        for key in ("body", "yes", "no"):
            yield from _statements(stmt.get(key, ()))
        for branch in stmt.get("branches", ()):
            yield from _statements(branch["body"])


def _body_hints(body: list, params: list[str], sprite: int) -> list[Counter[str]]:
    hints = {name: Counter() for name in params}

    def hint(expr: list, value: str | None, weight: int) -> None:
        if value is not None and (name := _variable(expr)) in hints:
            hints[name][value] += weight

    for stmt in _statements(body):
        if stmt["op"] == "case":
            for branch in stmt["branches"]:
                for value in branch.get("values") or ():
                    hint(stmt["selector"], _value(value), 4)
        elif stmt["op"] == "foreach":
            hint(stmt["sequence"], "l:", 3)

    for expr in walk(body):
        match _tag(expr):
            case "binary":
                op = expr[1].lower()
                for left, right in ((expr[2], expr[3]), (expr[3], expr[2])):
                    if op in {"=", "<>", "<", "<=", ">", ">="}:
                        if _tag(left) == "call" and left[1].lower() == "ilk" and left[2]:
                            if _tag(right) == "symbol":
                                hint(left[2][0], _KINDS.get(right[1].lower()), 5)
                        else:
                            hint(left, _value(right), 3 if op == "=" else 1)
                    elif op in {"+", "-", "*", "/", "mod"}:
                        hint(left, "n:1", 2)
                    elif op in {"&", "&&", "contains", "starts"}:
                        hint(left, "s:test", 1)
            case "reference" | "property":
                kind, index = expr[1:3] if expr[0] == "reference" else expr[2:4]
                if kind == "sprite":
                    hint(index, f"n:{sprite}", 4)
                elif kind in {"member", "field", "cast"}:
                    hint(index, "n:1", 1)
            case "get":
                name = expr[1].lower()
                if name in {"h", "v"}:
                    hint(expr[2], _KINDS["point"], 2)
                if name in {"left", "right", "top", "bottom"}:
                    hint(expr[2], _KINDS["rect"], 2)
                if name in {
                    "member",
                    "spritenum",
                    "blend",
                    "loc",
                    "loch",
                    "locv",
                    "visible",
                    "ink",
                    "cursor",
                }:
                    hint(expr[2], f"c:{sprite}", 3)
            case "chunk" | "last_chunk":
                hint(expr[-1], "s:test", 4)
            case "index":
                hint(expr[1], "p:" if _tag(expr[2]) == "symbol" else "l:", 2)
                hint(expr[2], "n:1", 2)
            case "call" | "method":
                name = expr[1].lower()
                args = expr[2] if expr[0] == "call" else [expr[2], *expr[3]]
                if args and (kind := _PREDICATES.get(name)):
                    if kind == "ilk" and len(args) == 2 and _tag(args[1]) == "symbol":
                        kind = args[1][1].lower()
                    hint(args[0], _KINDS.get(kind), 4)
                elif args and name in {"getat", "setat", "append", "add", "deleteat", "getone"}:
                    hint(args[0], "l:", 3)
                elif args and name in {"getaprop", "getprop", "setaprop", "addprop", "getpropat"}:
                    hint(args[0], "p:", 3)
                elif name in {"point", "rect", "random", "abs", "min", "max", "power", "sqrt"}:
                    for arg in args:
                        hint(arg, "n:1", 2)
    return [hints[name] for name in params]


def _default(param: str, sprite: int) -> str:
    param = param.replace("_", "")
    if "channel" in param or param in {"spritenr", "spritenum", "sn", "whichsprite", "spriteid"}:
        return f"n:{sprite}"
    if param.endswith(("proplist", "properties")):
        return "p:"
    if param.endswith(("list", "lista", "liste", "array")):
        return "l:"
    if param.endswith(("rect", "bounds")):
        return _KINDS["rect"]
    if param.endswith(("point", "pos", "position", "loc")):
        return _KINDS["point"]
    if param.endswith(("name", "text", "string", "path", "file", "label", "marker")):
        return "s:test"
    if param.endswith(("symbol", "selector")):
        return "y:test"
    if param.endswith(("object", "obj", "instance", "timeout")):
        return "z:"
    return "n:1"


class HandlerArguments:
    """Index recovered call sites once and propose up to three probe vectors per handler."""

    def __init__(self, program: dict, model: dict | None = None):
        self._exact: dict[tuple[Script, str], Counter[CallArgs]] = defaultdict(Counter)
        self._near: dict[tuple[str, str, bool], Counter[CallArgs]] = defaultdict(Counter)
        self._names: dict[tuple[str, bool], Counter[CallArgs]] = defaultdict(Counter)
        handlers = program["handlers"]
        known = {(_script(handler), handler["name"].lower()) for handler in handlers}
        names = {name for _, name in known}
        scripts, self._cues = _model_inputs(model or {})
        movie_handlers = defaultdict(set)
        for handler in handlers:
            if handler["script_type"] == "MovieScript":
                scope = _script(handler)
                movie_handlers[scope[0], handler["name"].lower()].add(scope)
        for handler in handlers:
            scope = _script(handler)
            for expr in walk(handler["body"]):
                if not (call := _call(expr)):
                    continue
                name, receiver, args = call
                if name not in names:
                    continue
                vector = tuple(map(_value, args))
                if receiver is None:
                    targets = {scope} if (scope, name) in known else movie_handlers[scope[0], name]
                elif _variable(receiver) == "me":
                    targets = {scope}
                elif _tag(receiver) == "call" and receiver[1].lower() == "script" and receiver[2]:
                    target = receiver[2][0]
                    targets = (
                        scripts.get(target[1].lower(), ())
                        if _tag(target) in {"string", "symbol"}
                        else ()
                    )
                else:
                    targets = ()
                for target in targets:
                    if (target, name) in known:
                        self._exact[target, name][vector] += 1
                if name != "new" and any(vector):
                    method = receiver is not None
                    self._near[scope[0], name, method][vector] += 1
                    self._names[name, method][vector] += 1

    def candidates(self, handler: dict, sprite: int = 1) -> tuple[Vector, ...]:
        """Suggest TSV-safe explicit arguments, leaving `me` to the invocation harness."""
        params = [param.lower() for param in handler["parameters"][int(has_receiver(handler)) :]]
        if not params:
            return ((),)
        name = handler["name"].lower()
        scope = _script(handler)
        script_type = handler["script_type"]
        hints = _body_hints(handler["body"], params, sprite)
        defaults = tuple(
            counter.most_common(1)[0][0] if counter else _default(param, sprite)
            for param, counter in zip(params, hints, strict=True)
        )
        vectors: list[Vector] = []
        if name == "cuepassed" and len(params) == 3:
            # Sound dispatch passes a channel symbol, 1-based cue index and cue name.
            channel = next((value for value in hints[0] if value.startswith("y:sound")), "y:sound1")
            cue = next((value for value in hints[2] if value.startswith("s:")), "s:cue")
            cue_points = self._cues.get(scope[0], ())
            number, cue = next(
                (point for point in cue_points if point[1] == cue),
                ("n:1", cue) if cue != "s:cue" or not cue_points else cue_points[0],
            )
            vectors.append((channel, number, cue))
        elif name in _EVENTS and script_type != "ParentScript":
            vectors.append(())

        method = script_type in {"BehaviorScript", "ParentScript"} or has_receiver(handler)
        exact = self._exact.get((scope, name), Counter())
        nearby = self._near.get((scope[0], name, method), Counter())
        anywhere = self._names.get((name, method), Counter())
        for calls, allow_missing in ((exact, True), (nearby, False), (anywhere, False)):
            for args, _ in calls.most_common(6):
                if (not allow_missing and len(args) != len(params)) or len(args) > len(params):
                    continue
                if args and not any(args):
                    continue
                if not allow_missing and any(
                    arg and hint and arg[0] not in {value[0] for value in hint}
                    for arg, hint in zip(args, hints, strict=True)
                ):
                    continue
                vector = tuple(arg or defaults[i] for i, arg in enumerate(args))
                if vector not in vectors:
                    vectors.append(vector)
                    if len(vectors) >= 2 or not allow_missing:
                        break
            if len(vectors) >= 2:
                break

        boundary = {"n": "n:0", "s": "s:", "c": f"c:{sprite}", "m": "m:1"}
        alternative = tuple(
            counter.most_common(2)[1][0] if len(counter) > 1 else boundary.get(value[0], value)
            for value, counter in zip(defaults, hints, strict=True)
        )
        return tuple(dict.fromkeys([*vectors, defaults, alternative]))[:3]
