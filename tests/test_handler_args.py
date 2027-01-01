"""Synthetic ASTs exercise the smoke probe's input choices."""

import pytest

from director64.validate.handler_args import HandlerArguments, has_receiver


def handler(name, params=(), *body, member=1, script_type="MovieScript", movie="ROOM.DXR"):
    return {
        "movie": movie,
        "cast": "Internal",
        "member": member,
        "script_type": script_type,
        "name": name,
        "parameters": list(params),
        "body": [
            {"op": "call", "value": expr} if isinstance(expr, list) else expr for expr in body
        ],
    }


def test_direct_calls_keep_typed_arguments_together():
    arguments = [
        ["number", 4],
        ["string", "test input"],
        ["symbol", "mode"],
        ["list", []],
        ["proplist", []],
        ["variable", "VOID"],
        ["reference", "sprite", ["number", 2], None],
        ["call", "point", [["number", 5], ["number", 6]]],
        ["call", "rect", [["number", 0], ["number", 0], ["number", 5], ["number", 6]]],
        ["reference", "member", ["number", 1200], None],
    ]
    target = handler("paint", [f"arg{i}" for i in range(len(arguments))])
    caller = handler("visit", (), ["call", "Paint", arguments])
    args = HandlerArguments({"handlers": [target, caller]}).candidates(target)
    assert args[0] == (
        "n:4",
        "s:test input",
        "y:mode",
        "l:",
        "p:",
        "z:",
        "c:2",
        "t:5,6",
        "r:0,0,5,6",
        "m:1200",
    )
    assert 1 <= len(args) <= 3


def test_method_calls_resolve_a_named_script_and_keep_me_out_of_arguments():
    receiver = ["call", "script", [["string", "Knob"]]]
    caller = handler(
        "visit",
        (),
        ["method", "new", receiver, [["symbol", "active"]]],
        ["call", "new", [receiver, ["symbol", "active"]]],
        ["call", "new", [["string", "Knob"], ["symbol", "inactive"]]],
    )
    target = handler("new", ["Me", "mode", "optional"], member=2, script_type="ParentScript")
    other = handler("new", ["me", "mode"], member=3, script_type="ParentScript")
    model = {
        "movies": [
            {
                "sourceName": "ROOM.DXR",
                "casts": [{"number": 1, "name": "Internal"}],
                "members": [{"number": 2, "cast": 1, "name": "Knob", "type": 11}],
            }
        ]
    }
    args = HandlerArguments({"handlers": [target, caller, other]}, model)
    assert has_receiver(target)
    assert args.candidates(target)[:2] == (("y:active",), ("y:inactive",))
    assert args.candidates(other)[0] == ("n:1",)


def test_sprite_messages_do_not_shift_legacy_parameters():
    target = handler("adjust", ["amount"], member=2, script_type="BehaviorScript")
    caller = handler(
        "visit",
        (),
        ["call", "sendsprite", [["number", 8], ["symbol", "adjust"], ["number", 9]]],
    )
    assert not has_receiver(target)
    assert HandlerArguments({"handlers": [target, caller]}).candidates(target)[0] == ("n:9",)


def test_legacy_me_method_call_removes_the_explicit_receiver():
    target = handler("adjust", ["me", "amount"], script_type="BehaviorScript")
    caller = handler(
        "visit",
        ["me"],
        ["call", "adjust", [["variable", "me"], ["number", 4]]],
        script_type="BehaviorScript",
    )
    assert HandlerArguments({"handlers": [target, caller]}).candidates(target)[0] == ("n:4",)


def test_event_vectors_follow_runtime_dispatch():
    mouse = handler("mouseDown", ["me", "unused"], script_type="BehaviorScript")
    cue = handler(
        "cuePassed",
        ["me", "channel", "number", "cueName"],
        ["binary", "=", ["variable", "cueName"], ["string", "end"]],
        script_type="BehaviorScript",
    )
    model = {
        "movies": [
            {
                "sourceName": "ROOM.DXR",
                "casts": [{"number": 1, "name": "Internal"}],
                "members": [
                    {"type": 6, "cast": 1, "cuePoints": [{"name": "start"}, {"name": "end"}]}
                ],
            }
        ]
    }
    args = HandlerArguments({"handlers": [mouse, cue]}, model)
    assert args.candidates(mouse)[0] == ()
    assert args.candidates(cue)[0] == ("y:sound1", "n:2", "s:end")


def test_body_operations_infer_types_and_boundary_values():
    target = handler(
        "adjust",
        ["a", "b", "c", "d"],
        ["get", "locH", ["variable", "a"]],
        ["call", "getaprop", [["variable", "b"], ["symbol", "key"]]],
        ["binary", "/", ["number", 1], ["variable", "c"]],
        {
            "op": "case",
            "selector": ["variable", "d"],
            "branches": [
                {"values": [["symbol", "open"]], "body": []},
                {"values": [["symbol", "closed"]], "body": []},
            ],
        },
    )
    args = HandlerArguments({"handlers": [target]}).candidates(target, sprite=7)
    assert args == (("c:7", "p:", "n:1", "y:open"), ("c:7", "p:", "n:0", "y:closed"))


@pytest.mark.parametrize("value", ["é", "a\tb", "a\nb", "a\x00b", "a" * 101])
def test_transport_uses_printable_ascii_values_of_at_most_100_bytes(value):
    target = handler("label", ["captionText", "modeSymbol"])
    caller = handler("visit", (), ["call", "label", [["string", value], ["symbol", value]]])
    args = HandlerArguments({"handlers": [target, caller]}).candidates(target)
    assert args[0] == ("s:test", "y:test")
    assert all(0x20 <= ord(char) <= 0x7E for row in args for arg in row for char in arg)
