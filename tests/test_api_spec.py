"""Contract tests keeping runtime/spec/api.toml and its generated outputs in sync."""

from __future__ import annotations

import re

from director64 import api_spec


def test_api_spec_is_valid() -> None:
    spec = api_spec.load()
    assert api_spec.validate(spec) == []


def test_generated_rust_and_c_match_api_toml() -> None:
    spec = api_spec.load()
    assert api_spec.RUST_OUT.read_text(encoding="utf-8") == api_spec.render_rust(spec)
    assert api_spec.C_OUT.read_text(encoding="utf-8") == api_spec.render_c_header(spec)


def test_every_api_spec_symbol_is_present_in_rust_runtime() -> None:
    """Guard against api.toml declaring properties/methods missing from runtime/src."""
    spec = api_spec.load()
    all_rt = "\n".join(
        p.read_text(encoding="utf-8") for p in sorted((api_spec.ROOT / "runtime/src").rglob("*.rs"))
    )
    rt_syms = {m.group(1).lower() for m in re.finditer(r"\bLN_([A-Z0-9_]+)\b", all_rt)}
    rt_syms |= {m.group(1).lower() for m in re.finditer(r'b?"([A-Za-z0-9_]+)"', all_rt)}

    missing: list[str] = []
    for k in spec.the_get:
        if k not in rt_syms:
            missing.append(f"the.get.{k}")
    for k in spec.the_set:
        if k not in rt_syms:
            missing.append(f"the.set.{k}")
    for recv, props in spec.receiver_get.items():
        for k in props:
            if k not in rt_syms:
                missing.append(f"receiver.{recv}.get.{k}")
    for recv, props in spec.receiver_set.items():
        for k in props:
            if k not in rt_syms:
                missing.append(f"receiver.{recv}.set.{k}")
    for recv, methods in spec.receiver_methods.items():
        for k in methods:
            if k not in rt_syms:
                missing.append(f"receiver.{recv}.methods.{k}")
    for k in spec.builtin_calls:
        if k not in rt_syms:
            missing.append(f"builtins.calls.{k}")
    for k in spec.gated_calls:
        if k not in rt_syms:
            missing.append(f"builtins.gated_calls.{k}")
    assert missing == []
