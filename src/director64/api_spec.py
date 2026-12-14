"""Single-source-of-truth Director/Lingo runtime API and profile specification.

`runtime/spec/api.toml` is the authoritative specification for:
- `the <prop>` system property getters/setters and profile gates
- typed receiver properties and methods (`member`, `sprite`, `image`, `color`,
  `sound`, `window`, `timeout`, `stage`, `castlib`, `script`, `xtra`)
- fixed-arity builtin calls/methods and profile-gated runtime calls
- `new(#memberType, ...)` dynamic member constructors

`python -m director64.api_spec` validates `runtime/spec/api.toml` and regenerates:
- `compiler/src/api_spec_gen.rs` (used by `compiler/src/verify.rs`)
- `runtime/director/api_guards.h` (C profile-guard predicates sharing the same matrix)

`src/director64/validate/scan.py` loads directly from this module instead of
maintaining duplicate allowlists.
"""

from __future__ import annotations

import functools
import re
import tomllib
from dataclasses import dataclass
from pathlib import Path

from director64 import names as lingo_names

ROOT = Path(__file__).resolve().parents[2]
SPEC_PATH = ROOT / "runtime/spec/api.toml"
RUST_OUT = ROOT / "compiler/src/api_spec_gen.rs"
C_OUT = ROOT / "runtime/director/api_guards.h"

VALID_GATES: tuple[str, ...] = (
    "any",
    "modern",
    "d7_or_extended",
    "extended",
    "extended_or_d5",
    "d8_or_d10",
    "d10",
    "d10_or_d5",
    "d85_only",
)

GATE_RUST_ENUM: dict[str, str] = {
    "any": "Gate::Any",
    "modern": "Gate::Modern",
    "d7_or_extended": "Gate::D7OrExtended",
    "extended": "Gate::Extended",
    "extended_or_d5": "Gate::ExtendedOrD5",
    "d8_or_d10": "Gate::D8OrD10",
    "d10": "Gate::D10",
    "d10_or_d5": "Gate::D10OrD5",
    "d85_only": "Gate::D85Only",
}

GATE_C_ENUM: dict[str, str] = {
    "any": "DG_GATE_ANY",
    "modern": "DG_GATE_MODERN",
    "d7_or_extended": "DG_GATE_D7_OR_EXTENDED",
    "extended": "DG_GATE_EXTENDED",
    "extended_or_d5": "DG_GATE_EXTENDED_OR_D5",
    "d8_or_d10": "DG_GATE_D8_OR_D10",
    "d10": "DG_GATE_D10",
    "d10_or_d5": "DG_GATE_D10_OR_D5",
    "d85_only": "DG_GATE_D85_ONLY",
}

RECEIVER_KINDS: tuple[str, ...] = (
    "castlib",
    "color",
    "date",
    "image",
    "list",
    "member",
    "point",
    "proplist",
    "rect",
    "script",
    "sound",
    "sprite",
    "stage",
    "timeout",
    "window",
    "xtra",
    "xtra_amplitude",
    "xtra_directimage",
    "xtra_fileio",
    "xtra_filextra4",
    "xtra_glu32",
    "xtra_mui",
    "xtra_paintx",
    "xtra_printomatic",
    "xtra_sharpexport",
    "xtra_xmlparser",
)


@dataclass(frozen=True)
class MethodSpec:
    arity: frozenset[int]
    gate: str


@dataclass(frozen=True)
class BuiltinSpec:
    arity: frozenset[int]
    gate: str
    as_method: bool


@dataclass(frozen=True)
class ApiSpec:
    the_get: dict[str, str]
    the_get_authoring_only: frozenset[str]
    the_set: dict[str, str]
    the_set_authoring_only: frozenset[str]
    receiver_get: dict[str, dict[str, str]]
    receiver_set: dict[str, dict[str, str]]
    receiver_authoring_only: dict[str, frozenset[str]]
    receiver_methods: dict[str, dict[str, MethodSpec]]
    builtin_calls: dict[str, BuiltinSpec]
    gated_calls: dict[str, str]
    xtra_calls: dict[str, str]
    member_constructors: dict[str, MethodSpec]


def gate_allows(
    gate: str,
    *,
    version: int,
    extended: bool,
    full_engine: bool,
) -> bool:
    """Evaluate a profile gate identically to runtime/lingo/family.h."""
    d5 = version == 500
    d8 = version == 800
    d85 = version == 850
    d10 = version >= 850 or full_engine
    modern = not (version == 600 and not extended)
    if gate == "any":
        return True
    if gate == "modern":
        return modern
    if gate == "d7_or_extended":
        return extended or version >= 700 or full_engine
    if gate == "extended":
        return extended or d10
    if gate == "extended_or_d5":
        return extended or d10 or d5
    if gate == "d8_or_d10":
        return d8 or d10
    if gate == "d10":
        return d10
    if gate == "d10_or_d5":
        return d10 or d5
    if gate == "d85_only":
        return d85
    raise ValueError(f"unknown gate: {gate!r}")


def _parse_method_spec(raw: object, context: str) -> MethodSpec:
    if isinstance(raw, list):
        arity = frozenset(int(x) for x in raw)
        gate = "any"
    elif isinstance(raw, dict):
        arity = frozenset(int(x) for x in raw.get("arity", ()))
        gate = str(raw.get("gate", "any"))
    else:
        raise ValueError(f"{context}: expected arity list or table, got {type(raw).__name__}")
    if not arity or any(n < 0 for n in arity):
        raise ValueError(f"{context}: invalid arity {sorted(arity)}")
    if gate not in VALID_GATES:
        raise ValueError(f"{context}: unknown gate {gate!r}")
    return MethodSpec(arity=arity, gate=gate)


def load(path: Path = SPEC_PATH) -> ApiSpec:
    if path == SPEC_PATH:
        return _load_default()
    return _load_uncached(path)


@functools.lru_cache(maxsize=1)
def _load_default() -> ApiSpec:
    return _load_uncached(SPEC_PATH)


def _load_uncached(path: Path) -> ApiSpec:
    raw = tomllib.loads(path.read_text(encoding="utf-8"))
    the = raw.get("the", {})
    the_get = {k.lower(): str(v) for k, v in the.get("get", {}).items()}
    the_get_auth = frozenset(str(x).lower() for x in the.get("get_authoring_only", ()))
    the_set = {k.lower(): str(v) for k, v in the.get("set", {}).items()}
    the_set_auth = frozenset(str(x).lower() for x in the.get("set_authoring_only", ()))

    receiver_get: dict[str, dict[str, str]] = {}
    receiver_set: dict[str, dict[str, str]] = {}
    receiver_auth: dict[str, frozenset[str]] = {}
    receiver_methods: dict[str, dict[str, MethodSpec]] = {}

    receivers = raw.get("receiver", {})
    for kind, body in receivers.items():
        k = kind.lower()
        if "get" in body:
            receiver_get[k] = {p.lower(): str(g) for p, g in body["get"].items()}
        if "set" in body:
            receiver_set[k] = {p.lower(): str(g) for p, g in body["set"].items()}
        if "authoring_only" in body:
            receiver_auth[k] = frozenset(str(x).lower() for x in body["authoring_only"])
        if "methods" in body:
            receiver_methods[k] = {
                m.lower(): _parse_method_spec(spec, f"receiver.{k}.methods.{m}")
                for m, spec in body["methods"].items()
            }

    builtins = raw.get("builtins", {})
    builtin_calls: dict[str, BuiltinSpec] = {}
    for fn, spec in builtins.get("calls", {}).items():
        if isinstance(spec, list):
            builtin_calls[fn.lower()] = BuiltinSpec(
                arity=frozenset(int(x) for x in spec), gate="any", as_method=False
            )
        elif isinstance(spec, dict):
            builtin_calls[fn.lower()] = BuiltinSpec(
                arity=frozenset(int(x) for x in spec.get("arity", ())),
                gate=str(spec.get("gate", "any")),
                as_method=bool(spec.get("method", False)),
            )
        else:
            raise ValueError(f"builtins.calls.{fn}: invalid entry")

    gated_calls = {fn.lower(): str(g) for fn, g in builtins.get("gated_calls", {}).items()}
    xtra_calls = {fn.lower(): str(g) for fn, g in builtins.get("xtra_calls", {}).items()}

    member_ctors = {
        sym.lower(): _parse_method_spec(spec, f"member_constructors.{sym}")
        for sym, spec in raw.get("member_constructors", {}).items()
    }

    spec = ApiSpec(
        the_get=the_get,
        the_get_authoring_only=the_get_auth,
        the_set=the_set,
        the_set_authoring_only=the_set_auth,
        receiver_get=receiver_get,
        receiver_set=receiver_set,
        receiver_authoring_only=receiver_auth,
        receiver_methods=receiver_methods,
        builtin_calls=builtin_calls,
        gated_calls=gated_calls,
        xtra_calls=xtra_calls,
        member_constructors=member_ctors,
    )
    errors = validate(spec)
    if errors:
        raise ValueError("invalid api.toml:\n" + "\n".join(f"  - {e}" for e in errors))
    return spec


def validate(spec: ApiSpec) -> list[str]:
    """Validate internal consistency of the API specification."""
    errs: list[str] = []
    ident = re.compile(r"^[a-z_][a-z0-9_]*$")

    def check_gate(where: str, gate: str) -> None:
        if gate not in VALID_GATES:
            errs.append(f"{where}: invalid gate {gate!r}")

    def check_ident(where: str, name: str) -> None:
        if not ident.fullmatch(name):
            errs.append(f"{where}: invalid identifier {name!r}")

    for k, g in spec.the_get.items():
        check_ident("the.get", k)
        check_gate(f"the.get.{k}", g)
    for k, g in spec.the_set.items():
        check_ident("the.set", k)
        check_gate(f"the.set.{k}", g)
    for overlap in sorted(spec.the_get_authoring_only & set(spec.the_get)):
        errs.append(f"the.get.{overlap}: listed in both get and get_authoring_only")
    for overlap in sorted(spec.the_set_authoring_only & set(spec.the_set)):
        errs.append(f"the.set.{overlap}: listed in both set and set_authoring_only")

    all_kinds = set(spec.receiver_get) | set(spec.receiver_set) | set(spec.receiver_methods)
    for kind in sorted(all_kinds):
        if kind not in RECEIVER_KINDS:
            errs.append(f"receiver.{kind}: unknown receiver kind")
        gets = spec.receiver_get.get(kind, {})
        sets = spec.receiver_set.get(kind, {})
        auth = spec.receiver_authoring_only.get(kind, frozenset())
        for p, g in gets.items():
            check_ident(f"receiver.{kind}.get", p)
            check_gate(f"receiver.{kind}.get.{p}", g)
        for p, g in sets.items():
            check_ident(f"receiver.{kind}.set", p)
            check_gate(f"receiver.{kind}.set.{p}", g)
        for overlap in sorted(auth & (set(gets) | set(sets))):
            errs.append(f"receiver.{kind}.{overlap}: listed in both supported and authoring_only")
        for m, ms in spec.receiver_methods.get(kind, {}).items():
            check_ident(f"receiver.{kind}.methods", m)
            check_gate(f"receiver.{kind}.methods.{m}", ms.gate)
            if not ms.arity:
                errs.append(f"receiver.{kind}.methods.{m}: empty arity")

    for fn, bs in spec.builtin_calls.items():
        check_ident("builtins.calls", fn)
        check_gate(f"builtins.calls.{fn}", bs.gate)
        if not bs.arity or any(n < 0 for n in bs.arity):
            errs.append(f"builtins.calls.{fn}: invalid arity")
    for fn, g in spec.gated_calls.items():
        check_ident("builtins.gated_calls", fn)
        check_gate(f"builtins.gated_calls.{fn}", g)
    for fn, g in spec.xtra_calls.items():
        check_ident("builtins.xtra_calls", fn)
        check_gate(f"builtins.xtra_calls.{fn}", g)
    for sym, ms in spec.member_constructors.items():
        check_ident("member_constructors", sym)
        check_gate(f"member_constructors.{sym}", ms.gate)
    return errs


def _rust_arity_slice(arity: frozenset[int]) -> str:
    return "&[" + ", ".join(str(n) for n in sorted(arity)) + "]"


def render_rust(spec: ApiSpec) -> str:
    lines: list[str] = [
        "// Generated by `python -m director64.api_spec` from runtime/spec/api.toml;",
        "// do not edit directly.",
        "",
        "use crate::scene::Profile;",
        "",
        "#[derive(Clone, Copy, Debug, PartialEq, Eq)]",
        "pub enum Gate {",
        "    Any,",
        "    Modern,",
        "    D7OrExtended,",
        "    Extended,",
        "    ExtendedOrD5,",
        "    D8OrD10,",
        "    D10,",
        "    D10OrD5,",
        "    D85Only,",
        "}",
        "",
        "impl Gate {",
        "    pub fn allows(self, p: Profile) -> bool {",
        "        match self {",
        "            Gate::Any => true,",
        "            Gate::Modern => p.modern(),",
        "            Gate::D7OrExtended => p.extended || p.version >= 700 || p.full_engine,",
        "            Gate::Extended => p.extended || p.d10(),",
        "            Gate::ExtendedOrD5 => p.extended || p.d10() || p.d5(),",
        "            Gate::D8OrD10 => p.d8() || p.d10(),",
        "            Gate::D10 => p.d10(),",
        "            Gate::D10OrD5 => p.d10() || p.d5(),",
        "            Gate::D85Only => p.d85(),",
        "        }",
        "    }",
        "",
        "    pub fn describe(self) -> &'static str {",
        "        match self {",
        '            Gate::Any => "any profile",',
        '            Gate::Modern => "modern (non-plain-D6)",',
        '            Gate::D7OrExtended => "D7+, extended_d6, or full_engine",',
        '            Gate::Extended => "extended_d6 or D10/full_engine",',
        '            Gate::ExtendedOrD5 => "D5, extended_d6, or D10/full_engine",',
        '            Gate::D8OrD10 => "D8+ or full_engine",',
        '            Gate::D10 => "D10/full_engine",',
        '            Gate::D10OrD5 => "D5 or D10/full_engine",',
        '            Gate::D85Only => "D8.5 profile",',
        "        }",
        "    }",
        "}",
        "",
    ]

    # the.get
    lines.append("pub fn the_get_gate(prop: &str) -> Option<Gate> {")
    lines.append("    match prop {")
    for k in sorted(spec.the_get):
        lines.append(f'        "{k}" => Some({GATE_RUST_ENUM[spec.the_get[k]]}),')
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # the.get_authoring_only
    lines.append("pub fn is_the_get_authoring_only(prop: &str) -> bool {")
    if spec.the_get_authoring_only:
        arms = " | ".join(f'"{k}"' for k in sorted(spec.the_get_authoring_only))
        lines.append(f"    matches!(prop, {arms})")
    else:
        lines.append("    let _ = prop; false")
    lines.append("}")
    lines.append("")

    # the.set
    lines.append("pub fn the_set_gate(prop: &str) -> Option<Gate> {")
    lines.append("    match prop {")
    for k in sorted(spec.the_set):
        lines.append(f'        "{k}" => Some({GATE_RUST_ENUM[spec.the_set[k]]}),')
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # the.set_authoring_only
    lines.append("pub fn is_the_set_authoring_only(prop: &str) -> bool {")
    if spec.the_set_authoring_only:
        arms = " | ".join(f'"{k}"' for k in sorted(spec.the_set_authoring_only))
        lines.append(f"    matches!(prop, {arms})")
    else:
        lines.append("    let _ = prop; false")
    lines.append("}")
    lines.append("")

    # receiver_has_get / receiver_has_set
    lines.append("pub fn is_known_receiver(recv: &str) -> bool {")
    arms = " | ".join(f'"{k}"' for k in sorted(spec.receiver_get))
    lines.append(f"    matches!(recv, {arms})")
    lines.append("}")
    lines.append("")

    lines.append("pub fn has_receiver_setters(recv: &str) -> bool {")
    arms = " | ".join(f'"{k}"' for k in sorted(spec.receiver_set))
    lines.append(f"    matches!(recv, {arms})")
    lines.append("}")
    lines.append("")

    lines.append("pub fn has_receiver_methods(recv: &str) -> bool {")
    arms = " | ".join(f'"{k}"' for k in sorted(spec.receiver_methods))
    lines.append(f"    matches!(recv, {arms})")
    lines.append("}")
    lines.append("")

    # receiver_get_gate
    lines.append("pub fn receiver_get_gate(recv: &str, prop: &str) -> Option<Gate> {")
    lines.append("    match (recv, prop) {")
    for kind in sorted(spec.receiver_get):
        for prop in sorted(spec.receiver_get[kind]):
            gate = GATE_RUST_ENUM[spec.receiver_get[kind][prop]]
            lines.append(f'        ("{kind}", "{prop}") => Some({gate}),')
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # receiver_set_gate
    lines.append("pub fn receiver_set_gate(recv: &str, prop: &str) -> Option<Gate> {")
    lines.append("    match (recv, prop) {")
    for kind in sorted(spec.receiver_set):
        for prop in sorted(spec.receiver_set[kind]):
            gate = GATE_RUST_ENUM[spec.receiver_set[kind][prop]]
            lines.append(f'        ("{kind}", "{prop}") => Some({gate}),')
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # receiver_authoring_only
    lines.append("pub fn is_receiver_authoring_only(recv: &str, prop: &str) -> bool {")
    pairs = [
        f'("{kind}", "{prop}")'
        for kind in sorted(spec.receiver_authoring_only)
        for prop in sorted(spec.receiver_authoring_only[kind])
    ]
    if pairs:
        lines.append("    matches!((recv, prop), " + " | ".join(pairs) + ")")
    else:
        lines.append("    let _ = (recv, prop); false")
    lines.append("}")
    lines.append("")

    # receiver_method_spec
    lines.append(
        "pub fn receiver_method_spec(recv: &str, meth: &str) -> Option<(&'static [usize], Gate)> {"
    )
    lines.append("    match (recv, meth) {")
    for kind in sorted(spec.receiver_methods):
        for meth in sorted(spec.receiver_methods[kind]):
            ms = spec.receiver_methods[kind][meth]
            lines.append(
                f'        ("{kind}", "{meth}") => Some(({_rust_arity_slice(ms.arity)}, '
                f"{GATE_RUST_ENUM[ms.gate]})),"
            )
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # builtin_call_spec
    lines.append(
        "pub fn builtin_call_spec(name: &str) -> Option<(&'static [usize], Gate)> {"
    )
    lines.append("    match name {")
    for fn in sorted(spec.builtin_calls):
        bs = spec.builtin_calls[fn]
        lines.append(
            f'        "{fn}" => Some(({_rust_arity_slice(bs.arity)}, '
            f"{GATE_RUST_ENUM[bs.gate]})),"
        )
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # builtin_method_spec
    lines.append(
        "pub fn builtin_method_spec(name: &str) -> Option<(&'static [usize], Gate)> {"
    )
    lines.append("    match name {")
    for fn in sorted(spec.builtin_calls):
        bs = spec.builtin_calls[fn]
        if bs.as_method:
            lines.append(
                f'        "{fn}" => Some(({_rust_arity_slice(bs.arity)}, '
                f"{GATE_RUST_ENUM[bs.gate]})),"
            )
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # gated_call_gate
    lines.append("pub fn gated_call_gate(name: &str) -> Option<Gate> {")
    lines.append("    match name {")
    for fn in sorted(spec.gated_calls):
        lines.append(f'        "{fn}" => Some({GATE_RUST_ENUM[spec.gated_calls[fn]]}),')
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # xtra_call_gate
    lines.append("pub fn xtra_call_gate(name: &str) -> Option<Gate> {")
    lines.append("    match name {")
    for fn in sorted(spec.xtra_calls):
        lines.append(f'        "{fn}" => Some({GATE_RUST_ENUM[spec.xtra_calls[fn]]}),')
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    # member_ctor_spec
    lines.append(
        "pub fn member_ctor_spec(sym: &str) -> Option<(&'static [usize], Gate)> {"
    )
    lines.append("    match sym {")
    for sym in sorted(spec.member_constructors):
        ms = spec.member_constructors[sym]
        lines.append(
            f'        "{sym}" => Some(({_rust_arity_slice(ms.arity)}, '
            f"{GATE_RUST_ENUM[ms.gate]})),"
        )
    lines.append("        _ => None,")
    lines.append("    }")
    lines.append("}")
    lines.append("")

    return "\n".join(lines)


def render_c_header(spec: ApiSpec, names_table: dict[str, int] | None = None) -> str:
    if names_table is None:
        names_table = lingo_names.load()
    lines: list[str] = [
        "#ifndef DIRECTOR64_API_GUARDS_H",
        "#define DIRECTOR64_API_GUARDS_H",
        "// Generated by `python -m director64.api_spec` from runtime/spec/api.toml;",
        "// do not edit directly.",
        '#include "family.h"',
        '#include "lingo_names.h"',
        "",
        "typedef enum {",
        "  DG_GATE_UNSUPPORTED = 0,",
        "  DG_GATE_ANY,",
        "  DG_GATE_MODERN,",
        "  DG_GATE_D7_OR_EXTENDED,",
        "  DG_GATE_EXTENDED,",
        "  DG_GATE_EXTENDED_OR_D5,",
        "  DG_GATE_D8_OR_D10,",
        "  DG_GATE_D10,",
        "  DG_GATE_D10_OR_D5,",
        "  DG_GATE_D85_ONLY",
        "} dg_api_gate_t;",
        "",
        "static inline bool dg_api_gate_allows(const dg_profile_t *p, dg_api_gate_t gate) {",
        "  switch (gate) {",
        "    case DG_GATE_ANY: return true;",
        "    case DG_GATE_MODERN: return dg_p_modern(p);",
        "    case DG_GATE_D7_OR_EXTENDED: return dg_p_cap_text_box(p) || dg_p_d10(p);",
        "    case DG_GATE_EXTENDED: return dg_p_extended(p) || dg_p_d10(p);",
        "    case DG_GATE_EXTENDED_OR_D5: return dg_p_extended(p) || dg_p_d10(p) || dg_p_d5(p);",
        "    case DG_GATE_D8_OR_D10: return dg_p_d8(p) || dg_p_d10(p);",
        "    case DG_GATE_D10: return dg_p_d10(p);",
        "    case DG_GATE_D10_OR_D5: return dg_p_d10(p) || dg_p_d5(p);",
        "    case DG_GATE_D85_ONLY: return dg_p_d85(p);",
        "    case DG_GATE_UNSUPPORTED:",
        "    default: return false;",
        "  }",
        "}",
        "",
        "static inline dg_api_gate_t dg_api_the_get_gate(unsigned ln) {",
        "  switch (ln) {",
    ]
    for k in sorted(spec.the_get):
        if k in names_table:
            sym = lingo_names.symbol(k)
            lines.append(f"    case {sym}: return {GATE_C_ENUM[spec.the_get[k]]};")
    lines += [
        "    default: return DG_GATE_UNSUPPORTED;",
        "  }",
        "}",
        "",
        "static inline dg_api_gate_t dg_api_the_set_gate(unsigned ln) {",
        "  switch (ln) {",
    ]
    for k in sorted(spec.the_set):
        if k in names_table:
            sym = lingo_names.symbol(k)
            lines.append(f"    case {sym}: return {GATE_C_ENUM[spec.the_set[k]]};")
    lines += [
        "    default: return DG_GATE_UNSUPPORTED;",
        "  }",
        "}",
        "",
        "static inline dg_api_gate_t dg_api_member_ctor_gate(unsigned ln) {",
        "  switch (ln) {",
    ]
    for k in sorted(spec.member_constructors):
        if k in names_table:
            ms = spec.member_constructors[k]
            lines.append(f"    case {lingo_names.symbol(k)}: return {GATE_C_ENUM[ms.gate]};")
    lines += [
        "    default: return DG_GATE_UNSUPPORTED;",
        "  }",
        "}",
        "",
        "#endif",
        "",
    ]
    return "\n".join(lines)


def main() -> None:
    spec = load()
    RUST_OUT.write_text(render_rust(spec), encoding="utf-8")
    C_OUT.write_text(render_c_header(spec), encoding="utf-8")
    print(
        f"api.toml -> {RUST_OUT.relative_to(ROOT)}, {C_OUT.relative_to(ROOT)} "
        f"({len(spec.the_get)} the.get, {len(spec.the_set)} the.set, "
        f"{sum(len(v) for v in spec.receiver_get.values())} recv.get, "
        f"{sum(len(v) for v in spec.receiver_set.values())} recv.set, "
        f"{sum(len(v) for v in spec.receiver_methods.values())} recv.methods)"
    )


if __name__ == "__main__":
    main()
