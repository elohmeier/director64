"""Contract tests keeping runtime/spec/api.toml and its generated outputs in sync."""

from __future__ import annotations

from director64 import api_spec


def test_api_spec_is_valid() -> None:
    spec = api_spec.load()
    assert api_spec.validate(spec) == []


def test_generated_rust_and_c_match_api_toml() -> None:
    spec = api_spec.load()
    assert api_spec.RUST_OUT.read_text(encoding="utf-8") == api_spec.render_rust(spec)
    assert api_spec.C_OUT.read_text(encoding="utf-8") == api_spec.render_c_header(spec)
