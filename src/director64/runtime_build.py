"""Shared C runtime build metadata, profile generation and package validation.

Both the standalone web player (`web.py`) and the Android TV player (`android.py`)
compile the same portable C engine with the same per-game `game_profile.h` and
preprocessor switches. Keeping those definitions here removes cross-platform
coupling between the web and Android drivers.
"""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
from pathlib import Path

from .project import GameSpec

# CC0 (datagoblin): the builtin font unstyled text prints with.
FONT = Path("third_party/fonts/monogram.ttf")
WEBP = Path("third_party/libwebp")
COMMON_CFLAGS = ("-std=c17", "-O2", "-Wall", "-Wextra", "-Werror", "-pedantic")


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def git_revision(root: Path) -> dict:
    def git(*args):
        return subprocess.run(
            ["git", *args], cwd=root, capture_output=True, text=True, check=False
        ).stdout.strip()

    return {"commit": git("rev-parse", "HEAD"), "dirty": bool(git("status", "--porcelain"))}


def notices(root: Path, header: str) -> str:
    """The player's NOTICES.txt: the repository's license, its third-party
    notices and every license text they refer to."""
    parts = [header] + [
        (root / name).read_text(encoding="utf-8") for name in ("LICENSE", "THIRD_PARTY_NOTICES.md")
    ]
    for text in sorted((root / "licenses").glob("*.txt")):
        parts.append(f"{text.stem}\n{'=' * len(text.stem)}\n\n{text.read_text(encoding='utf-8')}")
    return "\n\n".join(part.rstrip("\n") for part in parts) + "\n"


def web_policy(game: GameSpec) -> dict:
    """The game's conversion policy (games/<slug>/host/source-policy.json)."""
    return json.loads((game.directory / "host/source-policy.json").read_text())


def native_stage(game: GameSpec) -> bool:
    """Whether the game's authored stage is 800x600 (the policy's
    `native_stage`), which the players draw unscaled; otherwise it is
    640x480."""
    return bool(web_policy(game).get("native_stage"))


def player(game: GameSpec) -> dict:
    """The game's [player] table in its game.toml: the files its Lingo reads
    and writes (runtime/storage/saves.c) and declarative input/stage config."""
    game.require_port()
    table = game.data.get("player", {})
    known = {"saves", "files", "folders", "long_date", "movie_path", "data_folder",
             "key_field", "right_mouse_movie", "pad_arrows_movie", "color_depth",
             "stream_paths", "save_paths", "save_slot_bytes"}
    if set(table) - known:
        raise ValueError(f"{game.slug}: unknown [player] keys {sorted(set(table) - known)}")
    size = table.get("save_slot_bytes", 65536)
    if type(size) is not int or not 65536 <= size <= 16 * 1024 * 1024:
        raise ValueError(
            f"{game.slug}: player.save_slot_bytes must be an integer from 65536 to 16777216")
    return table


def c_string(text: str) -> str:
    """A C string literal of `text`'s windows-1252 bytes."""
    out = []
    for byte in text.encode("cp1252"):
        char = chr(byte)
        out.append(char if 32 <= byte < 127 and char not in '"\\?' else f"\\{byte:03o}")
    return '"' + "".join(out) + '"'


def abi_digest(root: Path) -> bytes:
    """The runtime ABI a package binds to (docs/package-format.md): name ids and
    opcodes are positions in these two files."""
    digest = hashlib.sha256()
    for name in ("runtime/lingo/names.txt", "runtime/lingo/lingo_bytecode.h"):
        digest.update((root / name).read_bytes())
    return digest.digest()[:16]


def profile_header(game: GameSpec) -> str:
    """game_profile.h: the entry movie, the runtime ABI and the [player] table."""
    port, table = game.data["port"], player(game)
    abi = ",".join(f"0x{b:02x}" for b in abi_digest(game.root))
    lines = [
        "// Generated from the game's game.toml by director64; do not edit.",
        "#ifndef DIRECTOR64_GAME_PROFILE_H", "#define DIRECTOR64_GAME_PROFILE_H",
        f"#define DIRECTOR64_ENTRY_MOVIE {c_string(port['entry_movie'])}",
        f"#define DIRECTOR64_ABI {{{abi}}}",
    ]
    if table.get("saves"):
        lines.append("#define GAME_SAVES " + ", ".join(c_string(n) for n in table["saves"]))
    lines.append(f"#define DIRECTOR64_SAVE_SLOT_BYTES {table.get('save_slot_bytes', 65536)}u")
    if table.get("save_paths"):
        lines.append("#define GAME_SAVE_PATHS 1")
    if table.get("files"):
        lines.append("#define GAME_FILES " + ", ".join(
            f"{{{c_string(name)}, {c_string(text)}}}" for name, text in table["files"].items()))
    if table.get("folders"):
        lines.append("#define GAME_FOLDERS " + ", ".join(
            f"{{{c_string(folder[0].lower())}, {c_string(name)}}}"
            for folder in table["folders"] for name in folder[1:]))
    if table.get("stream_paths"):
        policy = web_policy(game)
        folders = []
        for directory in policy["directories"]:
            if directory == ".":
                continue
            last = directory.rsplit("/", 1)[-1].upper()
            name = policy.get("folder_aliases", {}).get(last, last).upper()
            name = "".join(c if c.isascii() and (c.isalnum() or c in "_-") else "_"
                           for c in name)
            path = "C:\\" + port["media_root"].replace("/", "\\") + "\\"
            folders.append((name, path + directory.replace("/", "\\") + "\\"))
        entries = [f"{{{c_string(name)}, {c_string(path)}}}" for name, path in folders]
        lines.append("#define GAME_MOVIE_FOLDERS " + ", ".join([*entries, "{NULL,NULL}"]))
        lines.append("#define GAME_STREAM_ROOT " + c_string("C:\\" + port["media_root"] + "\\"))
        manifest = game.work / "conversion/analysis/source/manifest.json"
        if manifest.is_file():
            paths = []
            for record in json.loads(manifest.read_text())["files"]:
                folder = Path(record["source_path"]).parent.as_posix()
                path = "C:\\" + port["media_root"].replace("/", "\\") + "\\"
                if folder != ".":
                    path += folder.replace("/", "\\") + "\\"
                paths.append(f"{{{c_string(record['name'])}, {c_string(path)}}}")
            lines.append("#define GAME_MOVIE_PATHS " + ", ".join([*paths, "{NULL,NULL}"]))
    stream_index = game.work / "converted/streams.json"
    if stream_index.is_file() and (names := json.loads(stream_index.read_text())):
        lines.append("#define GAME_STREAM_NAMES " + ", ".join(
            [*(c_string(n) for n in sorted(names)), "NULL"]))
    for key, macro in (("long_date", "GAME_LONG_DATE"), ("movie_path", "GAME_MOVIE_PATH"),
                       ("data_folder", "GAME_DATA_FOLDER"),
                       ("right_mouse_movie", "GAME_RIGHT_MOUSE_MOVIE"),
                       ("pad_arrows_movie", "GAME_PAD_ARROWS_MOVIE")):
        if key in table:
            lines.append(f"#define {macro} {c_string(table[key])}")
    if field := table.get("key_field"):
        lines.append(f"#define GAME_KEY_FIELD_MOVIE {c_string(field['movie'])}")
        if "sprite" in field:
            lines += [
                f"#define GAME_KEY_FIELD_SPRITE {int(field['sprite'])}u",
                f"#define GAME_KEY_FIELD_GLOBAL {c_string(field['global'])}",
                f"#define GAME_KEY_FIELD_VALUE {c_string(field['value'])}",
            ]
        else:
            lines += [
                f"#define GAME_KEY_FIELD_MEMBER {c_string(field['member'])}",
                "#define GAME_KEY_FIELD_FRAMES "
                + ", ".join(str(int(f)) for f in field["frames"]),
            ]
    return "\n".join([*lines, "#endif", ""])


def profile_entry(game: GameSpec) -> dict:
    """What a conversion depends on besides the disc and the converter: the
    game's pinned edition, port settings and policy. No disc content."""
    port = game.data["port"]
    return {
        "slug": game.slug,
        "title": game.data["title"],
        "source": {
            "id": game.source["id"],
            "file": game.source["file"],
            "sha256": game.source["sha256"],
            "bytes": game.source["bytes"],
            "kind": game.source["kind"],
            "alternates": [
                {key: image[key] for key in ("file", "sha256", "bytes")}
                for image in game.images[1:]
            ],
        },
        "port": {
            key: port[key]
            for key in (
                "director_version",
                "media_root",
                "entry_movie",
                "extended_d6",
                "full_engine",
                "sources",
                "launcher_movie",
                "defer_video",
            )
            if key in port
        },
        "policy": web_policy(game),
        "convert": game.data.get("convert", {}),
    }


def webp_decoder_sources(root: Path) -> list[str]:
    """The vendored libwebp decoder (third_party/libwebp), for the images the
    importer packs as WebP (runtime/compositor/webp_image.c)."""
    found = []
    for folder in ("src/dec", "src/dsp", "src/utils"):
        for p in sorted((root / WEBP / folder).glob("*.c")):
            name = p.name
            if any(tag in name for tag in ("_mips", "_msa", "_enc", "enc_", "cost", "ssim",
                                           "histogram", "picture", "huffman_encode",
                                           "quant_levels_utils", "bit_writer")) or name == "enc.c":
                continue
            found.append(p.relative_to(root).as_posix())
    return found


def runtime_sources(game: GameSpec) -> list[str]:
    """Platform-neutral C engine sources (identical across all games)."""
    return [
        "runtime/package/packed_asset.c",
        "runtime/session/web_runtime.c",
        "runtime/session/session_input.c",
        "runtime/session/printing.c",
        "runtime/compositor/compositor.c",
        "runtime/compositor/compositor_images.c",
        "runtime/compositor/compositor_text.c",
        "runtime/compositor/compositor_cursor.c",
        "runtime/compositor/webp_image.c",
        *webp_decoder_sources(game.root),
        "runtime/lingo/lingo_runtime.c",
        "runtime/director/director.c",
        "runtime/director/properties.c",
        "runtime/director/d5.c",
        "runtime/director/d6.c",
        "runtime/director/d10.c",
        "runtime/director/media.c",
        "runtime/director/text_fields.c",
        "runtime/director/film_children.c",
        "runtime/director/linked_windows.c",
        "runtime/director/imaging.c",
        "runtime/director/user_files.c",
        "runtime/director/shape.c",
        "runtime/flash/avm1.c",
        "runtime/flash/avm1_native.c",
        "runtime/flash/flash_runtime.c",
        "runtime/flash/flash_bridge.c",
        "runtime/interaction/input.c",
        "runtime/package/package.c",
        "runtime/storage/saves.c",
    ]


def runtime_includes(game: GameSpec, output: Path) -> list[str]:
    generated = output.relative_to(game.root).as_posix()
    return [
        "runtime",
        "runtime/director",
        "runtime/flash",
        "runtime/lingo",
        "runtime/interaction",
        "runtime/storage",
        "runtime/package",
        "runtime/compositor",
        "runtime/session",
        f"{generated}/gen",
        WEBP.as_posix(),
    ]


def family_defines(game: GameSpec) -> list[str]:
    """Host and game defaults for the unified runtime (runtime/lingo/family.h).
    Director version, extended_d6, full_engine, and D8.5 semantics come from
    the D64P v10 package header at load time."""
    port = game.data["port"]
    defines = []
    if port.get("full_engine") and not port.get("extended_d6"):
        raise ValueError(f"{game.slug}: full_engine requires extended_d6")
    if game.data.get("player", {}).get("stream_paths"):
        defines.append("-DDIRECTOR64_STREAM_PATHS=1")
    if port["director_version"] == 850 or port.get("full_engine"):
        # The disc folder the movies sit in, for the moviePath of a movie in a
        # subfolder (Löwenzahn's DATA\LABYRINTH\).
        root = str(port.get("media_root", ".")).strip("./\\")
        if root.isalnum():
            defines.append(f"-DDIRECTOR64_MEDIA_ROOT={root}")
    if depth := game.data.get("player", {}).get("color_depth"):
        if depth not in (8, 16, 32):
            raise ValueError(f"{game.slug}: color_depth must be 8, 16 or 32")
        defines.append(f"-DDIRECTOR64_COLOR_DEPTH={depth}")
    # An 800x600 game plays its authored stage unscaled (ink.h).
    if native_stage(game):
        defines.append("-DDIRECTOR64_NATIVE_STAGE=1")
    return defines


def game_defines(game: GameSpec) -> list[str]:
    """Per-game save capacity and executable cursor mask defines."""
    defines = []
    if player(game).get("save_slot_bytes", 65536) != 65536:
        defines.append(f"-DDIRECTOR64_SAVE_SLOT_BYTES={player(game)['save_slot_bytes']}u")
    if cursors := web_policy(game).get("executable_cursors"):
        ids = [entry["id"] for entry in cursors["entries"]]
        if any(type(value) is not int or not 0 <= value < 32 for value in ids):
            raise ValueError("executable cursor runtime IDs must be integers from 0 to 31")
        if len(ids) != len(set(ids)):
            raise ValueError("duplicate executable cursor runtime ID")
        defines.append(f"-DDIRECTOR64_SOURCE_CURSOR_MASK={sum(1 << value for value in ids)}u")
    return defines


def runtime_flags(game: GameSpec, output: Path) -> list[str]:
    return [
        *COMMON_CFLAGS,
        *(f"-I{p}" for p in runtime_includes(game, output)),
        *family_defines(game),
        *game_defines(game),
        "-DDIRECTOR64_WEBP=1",
    ]


def package_validator(root: Path) -> Path:
    """One universal package validator binary under build/tools/package-validate."""
    from .convert import built

    def compile_tool(folder: Path) -> None:
        subprocess.run(
            [
                os.environ.get("CC", "cc"),
                "-std=c17", "-O1", "-Wall", "-Wextra", "-Werror", "-pedantic",
                *(f"-I{p}" for p in (
                    "runtime/director", "runtime/lingo", "runtime/interaction",
                    "runtime/storage", "runtime/package",
                )),
                "tools/director/validate-package.c", "runtime/package/package.c",
                "-o", str(folder / "package-validate"),
            ],
            cwd=root,
            check=True,
        )

    inputs = [
        "tools/director/validate-package.c",
        "runtime/package",
        "runtime/director/director.h",
        "runtime/director/cursor.h",
        "runtime/director/imaging.h",
        "runtime/director/film_track.h",
        "runtime/lingo/family.h",
        "runtime/lingo/lingo_runtime.h",
        "runtime/lingo/lingo_bytecode.h",
        "runtime/lingo/lingo_names.h",
    ]
    return built(root, "package-validate", inputs, compile_tool) / "package-validate"


def validate_package(game: GameSpec, output: Path, package: Path) -> dict:
    """Load every package record with the universal C package loader."""
    del output
    tool = package_validator(game.root)
    result = subprocess.run(
        [tool, package, abi_digest(game.root).hex()], capture_output=True, text=True, check=False
    )
    if result.returncode:
        raise ValueError(f"{package}: runtime rejected converted package:\n{result.stderr}")
    return json.loads(result.stdout)
