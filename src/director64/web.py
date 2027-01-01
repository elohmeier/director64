"""The standalone web player: one game, converted from the user's own disc
image, as a static site (docs/web.md).

    director64 web --game SLUG [--serve]   dist/<slug>/<source>/web/

The game is converted as for its Android TV APK (convert.py); the engine
is the pure-Rust runtime compiled to `wasm32-unknown-unknown` via Cargo,
and the page is the player under `platforms/web/site`. Like an APK, the
site contains the converted game and must not be redistributed.
"""

from __future__ import annotations

import argparse
import functools
import http.server
import json
import os
import shutil
import subprocess
import zlib
from pathlib import Path

from .convert import convert
from .project import GameSpec
from .runtime_build import (
    FONT,
    abi_digest,
    c_string,
    family_defines,
    game_defines,
    git_revision,
    native_stage,
    notices,
    package_validator,
    player,
    profile_entry,
    profile_rust,
    rust_cbytes,
    sha256,
    validate_package,
    web_policy,
)

__all__ = [
    "EXPORTS",
    "FONT",
    "NOTICES",
    "PACKS",
    "SITE_FILES",
    "WASM_STACK_BYTES",
    "WASM_TARGET",
    "abi_digest",
    "build",
    "build_runtime",
    "build_site",
    "c_string",
    "cargo_wasm",
    "compile_command",
    "family_defines",
    "game_defines",
    "git_revision",
    "inflated",
    "main",
    "native_stage",
    "notices",
    "package_validator",
    "player",
    "probe_path",
    "profile_entry",
    "profile_rust",
    "runtime_inputs",
    "rust_cbytes",
    "serve",
    "sha256",
    "site_path",
    "validate_package",
    "web_policy",
    "write_pack",
    "write_probe",
]

WASM_TARGET = "wasm32-unknown-unknown"
WASM_STACK_BYTES = 8 * 1024 * 1024
EXPORTS = (
    "main",
    "malloc",
    "free",
    "d64_flash",
    "d64_flash_bytes",
    "d64_flash_import",
    "d64_boot",
    "d64_boot_rpc",
    "d64_step",
    "d64_render",
    "d64_dirty_rect",
    "d64_pixels",
    "d64_stage_width",
    "d64_stage_height",
    "d64_error",
    "d64_movie",
    "d64_ticks",
    "d64_frame",
    "d64_script_errors",
    "d64_last_script_error",
    "d64_save_generation",
    "d64_image_bytes",
    "d64_image_loads",
    "d64_rpc",
    "d64_probe_render",
    "d64_probe_trace",
    "d64_probe_trace_data",
    "d64_probe_trace_count",
    "d64_render_cache",
    "d64_render_clip",
    "d64_render_work_reset",
    "d64_render_work_json",
    "d64_render_budget",
    "d64_text_field",
    "d64_text_field_rect",
    "d64_text_value",
    "d64_edit_text",
    "d64_key",
    "d64_key_capacity",
    "d64_type_key",
    "d64_key_field",
    "d64_print_request",
    "d64_user_request_id",
    "d64_user_request_kind",
    "d64_user_title",
    "d64_user_name",
    "d64_user_filter",
    "d64_user_data",
    "d64_user_size",
    "d64_user_reply",
    "d64_user_cancel",
    "d64_user_complete",
    "d64_pad",
    "d64_pointer_warp",
    "d64_pointer_x",
    "d64_pointer_y",
    "d64_native_cursor",
    "d64_step_pad",
    "d64_load_package",
    "d64_package_error",
    "d64_unpack_asset",
)
# The asset packs a game plays from.
PACKS = ("images", "audio", "fonts", "streams", "data", "video", "print")
SITE_FILES = (
    "index.html",
    "app.js",
    "player.js",
    "validation.js",
    "ui.js",
    "audio.js",
    "packed.js",
    "flash-audio.js",
    "saves.js",
    "video.js",
    "gamepad.js",
    "cursor.js",
    "keyboard.js",
    "screen.js",
    "settings.js",
    "strings.js",
    "style.css",
    "print.html",
    "print.css",
    "user-files.js",
    "rich-text.js",
    "print-image.html",
    "print-image.css",
)
NOTICES = """Director64 web player
======================

Revision {commit}. Source: https://github.com/elohmeier/director64

"""


def compile_command(game: GameSpec, output: Path) -> list[str]:
    """The pure-Rust Cargo command building `director64_web.wasm` for `game`."""
    del game
    target_dir = output / "target"
    return [
        "cargo",
        "build",
        "--release",
        "--locked",
        "--target",
        WASM_TARGET,
        "--manifest-path",
        "platforms/web/rust/Cargo.toml",
        "--target-dir",
        str(target_dir),
    ]


def cargo_wasm(root: Path, output: Path, profile_path: Path, command: list[str]) -> None:
    env = dict(os.environ)
    env["DIRECTOR64_PROFILE_RS"] = str(profile_path.resolve())
    existing = env.get("RUSTFLAGS", "").strip()
    wasm_flags = f"-C target-feature=+simd128 -C link-arg=-zstack-size={WASM_STACK_BYTES}"
    env["RUSTFLAGS"] = f"{existing} {wasm_flags}".strip() if existing else wasm_flags
    subprocess.run(command, cwd=root, env=env, check=True)
    wasm_src = output / "target" / WASM_TARGET / "release" / "director64_web.wasm"
    shutil.copyfile(wasm_src, output / "director64.wasm")
    shutil.copyfile(root / "platforms/web/director64.mjs", output / "director64.mjs")


def build_runtime(game: GameSpec, output: Path, _engine: str | None = None) -> list[str]:
    identity = runtime_inputs(game)
    receipt = output / "runtime-inputs.sha256"
    receipt.unlink(missing_ok=True)
    (output / "gen").mkdir(parents=True, exist_ok=True)
    profile_path = output / "gen/game_profile.rs"
    profile_text = profile_rust(game)
    if not profile_path.is_file() or profile_path.read_text() != profile_text:
        profile_path.write_text(profile_text)
    command = compile_command(game, output)
    cargo_wasm(game.root, output, profile_path, command)
    if runtime_inputs(game) != identity:
        raise ValueError("runtime inputs changed during compilation; rebuild the web player")
    receipt.write_text(identity + "\n")
    return command


def runtime_inputs(game: GameSpec) -> str:
    """Content identity including Rust runtime, Wasm loader, and game profile."""
    from .convert import tree_digest

    paths = [
        "runtime",
        "platforms/web",
        "src/director64/web.py",
        "src/director64/runtime_build.py",
        "third_party/fonts/monogram.ttf",
        f"games/{game.slug}/game.toml",
        f"games/{game.slug}/host/source-policy.json",
    ]
    if game.data["port"].get("director_version", 0) >= 800:
        paths.append(str((game.work / "model.json").relative_to(game.root)))
    return tree_digest(game.root, paths)


def write_probe(game: GameSpec, site: Path) -> Path:
    """An executable speaking the probe line protocol over the site's Wasm
    runtime (platforms/web/node/probe.mjs), for `director64 fuzz`, `perf`,
    `parity` and the games' journey scripts."""
    probe = site.parent / "director-web-probe"
    harness = game.root / "platforms/web/node/probe.mjs"
    probe.write_text(f'#!/bin/sh\nexec node "{harness}" "{site}" "$@"\n')
    probe.chmod(0o755)
    return probe


def site_path(game: GameSpec) -> Path:
    return game.dist / "web"


def probe_path(game: GameSpec) -> Path:
    """The web build's probe (write_probe); `director64 web` makes it."""
    probe = game.dist / "director-web-probe"
    if not probe.is_file():
        raise ValueError(f"no web build to probe; run director64 web --game {game.slug}")
    return probe


# "D64Z", the raw length (u32 big-endian) and a raw deflate stream: an image
# the converter kept deflated (compiler/src/convert/files.rs), stored inflated
# here so the page reads it as it is; HTTP compresses it on the way.
def inflated(data: bytes) -> bytes:
    if data[:4] != b"D64Z":
        return data
    raw = zlib.decompress(data[8:], -15)
    if len(raw) != int.from_bytes(data[4:8], "big"):
        raise ValueError("deflated image length differs from its header")
    return raw


def write_pack(source: Path, kind: str, assets: Path) -> dict:
    """Copy encoded records unchanged; players decode assets on demand."""
    index = json.loads((source / f"{kind}.json").read_text())
    blob = (source / f"{kind}.bin").read_bytes()
    (assets / f"{kind}.bin").write_bytes(blob)
    (assets / f"{kind}.json").write_text(json.dumps(index, separators=(",", ":")) + "\n")
    return {"file": f"assets/{kind}.bin", "index": f"assets/{kind}.json", "bytes": len(blob)}


def _rustc_version() -> str:
    res = subprocess.run(["rustc", "--version"], capture_output=True, text=True, check=False)
    return (res.stdout or "rustc").strip()


def build_site(game: GameSpec, runtime: Path, converted: Path, command: list[str]) -> Path:
    """The page, the runtime and the converted game as one static site."""
    root = game.root
    receipt = runtime / "runtime-inputs.sha256"
    identity = runtime_inputs(game)
    if not receipt.is_file() or receipt.read_text().strip() != identity:
        raise ValueError("compiled runtime is stale; rebuild the web player")
    site = site_path(game)
    if site.exists():
        shutil.rmtree(site)
    (site / "assets").mkdir(parents=True)
    for name in SITE_FILES:
        shutil.copyfile(root / "platforms/web/site" / name, site / name)
    shutil.copyfile(root / FONT, site / "monogram.ttf")
    for name in ("director64.mjs", "director64.wasm"):
        shutil.copyfile(runtime / name, site / name)
    shutil.copyfile(converted / "game.d64p", site / "game.d64p")
    packs = {
        kind: write_pack(converted, kind, site / "assets")
        for kind in PACKS
        if (converted / f"{kind}.bin").stat().st_size
    }
    revision = git_revision(root)
    (site / "NOTICES.txt").write_text(notices(root, NOTICES.format(commit=revision["commit"])))
    title = game.data["title"]
    (site / "manifest.webmanifest").write_text(
        json.dumps(
            {
                "name": title,
                "short_name": title,
                "start_url": ".",
                "display": "fullscreen",
                "background_color": "#000000",
            },
            indent=2,
        )
        + "\n"
    )
    port = game.data["port"]
    manifest = {
        "schema_version": 3,
        "revision": revision,
        "game": {"slug": game.slug, "entry_movie": port["entry_movie"]},
        "profile": {
            "slug": game.slug,
            "title": title,
            "source": game.source["id"],
            "port": {"director_version": port["director_version"]},
            "saves": bool(player(game).get("saves")),
            "save_bytes": 2 * player(game).get("save_slot_bytes", 65536),
        },
        "runtime": {
            "toolchain": f"{_rustc_version()} ({WASM_TARGET})",
            "wasm_sha256": sha256(site / "director64.wasm"),
            "flags": command,
            "abi": abi_digest(root).hex(),
            "inputs_sha256": identity,
        },
        "player_sha256": {name: sha256(site / name) for name in (*SITE_FILES, "monogram.ttf")},
        "package": {"file": "game.d64p", "sha256": sha256(site / "game.d64p")},
        "packs": packs,
        "conversion": json.loads((converted / "manifest.json").read_text())["converter"],
    }
    (site / "build.json").write_text(json.dumps(manifest, indent=2) + "\n")
    write_probe(game, site)
    return site


class Handler(http.server.SimpleHTTPRequestHandler):
    extensions_map = {
        **http.server.SimpleHTTPRequestHandler.extensions_map,
        ".mjs": "text/javascript",
        ".js": "text/javascript",
        ".wasm": "application/wasm",
        ".json": "application/json",
        ".webmanifest": "application/manifest+json",
        ".ttf": "font/ttf",
    }

    def end_headers(self):
        # Local testing: always revalidate, so a rebuild is what loads.
        self.send_header("Cache-Control", "no-cache")
        super().end_headers()


def serve(site: Path, port: int) -> None:
    handler = functools.partial(Handler, directory=str(site))
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), handler) as server:
        print(f"serving {site} at http://127.0.0.1:{port}/", flush=True)
        server.serve_forever()


def build(game: GameSpec, reconvert: bool = False) -> Path:
    from .build_lock import conversion

    game.require_port()
    with conversion(game):
        converted = convert(game, game.work / "converted", reconvert)
        runtime = game.work / "web"
        command = build_runtime(game, runtime)
        return build_site(game, runtime, converted, command)


def main(game: GameSpec, argv: list[str]) -> int:
    parser = argparse.ArgumentParser(prog="director64 web", description=__doc__)
    parser.add_argument("--reconvert", action="store_true", help="convert the disc image again")
    parser.add_argument("--serve", action="store_true", help="serve the site on localhost")
    parser.add_argument("--port", type=int, default=18064)
    parser.add_argument("--no-build", action="store_true", help="serve the existing build")
    args = parser.parse_args(argv)
    site = site_path(game) if args.no_build else build(game, args.reconvert)
    print(site)
    if args.serve:
        serve(site, args.port)
    return 0
