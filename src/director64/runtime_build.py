"""Shared Rust runtime build metadata, profile generation, and package validation.

Both the standalone web player (`web.py`) and the Android TV player (`android.py`)
compile the same portable Rust engine (`runtime/`) with a per-game generated
`game_profile.rs` embedded via `DIRECTOR64_PROFILE_RS`.
"""

from __future__ import annotations

import hashlib
import json
import subprocess
from pathlib import Path

from .project import GameSpec

# CC0 (datagoblin): the builtin font unstyled text prints with.
FONT = Path("third_party/fonts/monogram.ttf")
DEFAULT_WEB_IMAGE_BUDGET = 192 * 1024 * 1024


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
    and writes (`runtime/src/storage.rs`) and declarative input/stage config."""
    game.require_port()
    table = game.data.get("player", {})
    known = {
        "saves",
        "files",
        "folders",
        "long_date",
        "movie_path",
        "data_folder",
        "key_field",
        "right_mouse_movie",
        "pad_arrows_movie",
        "color_depth",
        "stream_paths",
        "save_paths",
        "save_slot_bytes",
    }
    if set(table) - known:
        raise ValueError(f"{game.slug}: unknown [player] keys {sorted(set(table) - known)}")
    size = table.get("save_slot_bytes", 65536)
    if type(size) is not int or not 65536 <= size <= 16 * 1024 * 1024:
        raise ValueError(
            f"{game.slug}: player.save_slot_bytes must be an integer from 65536 to 16777216"
        )
    return table


def c_string(text: str) -> str:
    """A C string literal of `text`'s windows-1252 bytes."""
    out = []
    for byte in text.encode("cp1252"):
        char = chr(byte)
        out.append(char if 32 <= byte < 127 and char not in '"\\?' else f"\\{byte:03o}")
    return '"' + "".join(out) + '"'


def rust_cbytes(text: str) -> str:
    """A NUL-terminated Rust byte string literal of `text`'s windows-1252 bytes."""
    out = []
    for byte in text.encode("cp1252"):
        char = chr(byte)
        out.append(char if 32 <= byte < 127 and char not in '"\\' else f"\\x{byte:02x}")
    return 'b"' + "".join(out) + '\\0"'


def abi_digest(root: Path) -> bytes:
    """The runtime ABI a package binds to (docs/package-format.md): name ids and
    opcodes are positions in these two files."""
    digest = hashlib.sha256()
    for name in ("runtime/lingo/names.txt", "runtime/lingo/lingo_bytecode.h"):
        digest.update((root / name).read_bytes())
    return digest.digest()[:16]


def source_cursor_mask(game: GameSpec) -> int:
    cursors = web_policy(game).get("executable_cursors")
    if not cursors:
        return 0
    ids = [entry["id"] for entry in cursors["entries"]]
    if any(type(value) is not int or not 0 <= value < 32 for value in ids):
        raise ValueError("executable cursor runtime IDs must be integers from 0 to 31")
    if len(ids) != len(set(ids)):
        raise ValueError("duplicate executable cursor runtime ID")
    return sum(1 << value for value in ids)


def _media_root(game: GameSpec) -> str | None:
    port = game.data["port"]
    if port.get("full_engine") and not port.get("extended_d6"):
        raise ValueError(f"{game.slug}: full_engine requires extended_d6")
    if port["director_version"] == 850 or port.get("full_engine"):
        root = str(port.get("media_root", ".")).strip("./\\")
        if root.isalnum():
            return root
    return None


def _color_depth(game: GameSpec) -> int:
    depth = game.data.get("player", {}).get("color_depth", 0)
    if depth and depth not in (8, 16, 32):
        raise ValueError(f"{game.slug}: color_depth must be 8, 16 or 32")
    return int(depth or 0)


def system_win_4_bit_assets(game: GameSpec) -> list[str]:
    """Find bitmaps whose converted colors identify their original palette indices."""
    path = game.work / "model.json"
    if game.data["port"].get("director_version", 0) < 800 or not path.is_file():
        return []
    model = json.loads(path.read_text())
    repaired = {
        (row["movie"], row["cast"], row["member"])
        for row in model.get("approximations", ())
        if row.get("kind") == "source-palette-reference-repair"
    }
    system_win, other = set(), set()
    for movie in model["movies"]:
        for member in movie["members"]:
            if asset := member.get("asset"):
                encoding = (member["type"], member.get("depth"), member.get("palette"))
                key = (movie["name"], member["cast"], member["number"])
                if encoding == (1, 4, -101) and key not in repaired:
                    system_win.add(asset)
                else:
                    other.add(asset)
    return sorted(system_win - other)


def profile_rust(game: GameSpec, *, image_budget: int = DEFAULT_WEB_IMAGE_BUDGET) -> str:
    """Generate `game_profile.rs` embedded into `director64-runtime` via `DIRECTOR64_PROFILE_RS`."""
    port, table = game.data["port"], player(game)
    abi = ", ".join(f"0x{b:02x}" for b in abi_digest(game.root))
    saves = [rust_cbytes(n) for n in table.get("saves", ())]
    files = [
        f"({rust_cbytes(name)}, {rust_cbytes(text)})"
        for name, text in table.get("files", {}).items()
    ]
    folders = [
        f"({rust_cbytes(folder[0].lower())}, {rust_cbytes(name)})"
        for folder in table.get("folders", ())
        for name in folder[1:]
    ]
    movie_folders: list[str] = []
    stream_root: str | None = None
    movie_paths: list[str] = []
    if table.get("stream_paths"):
        policy = web_policy(game)
        for directory in policy["directories"]:
            if directory == ".":
                continue
            last = directory.rsplit("/", 1)[-1].upper()
            name = policy.get("folder_aliases", {}).get(last, last).upper()
            name = "".join(c if c.isascii() and (c.isalnum() or c in "_-") else "_" for c in name)
            path = "C:\\" + port["media_root"].replace("/", "\\") + "\\"
            folder_path = path + directory.replace("/", "\\") + "\\"
            movie_folders.append(f"({rust_cbytes(name)}, {rust_cbytes(folder_path)})")
        stream_root = "C:\\" + port["media_root"] + "\\"
        manifest = game.work / "conversion/analysis/source/manifest.json"
        if manifest.is_file():
            for record in json.loads(manifest.read_text())["files"]:
                source = Path(record["source_path"])
                folder = source.parent.as_posix()
                path = "C:\\" + port["media_root"].replace("/", "\\") + "\\"
                if folder != ".":
                    path += folder.replace("/", "\\") + "\\"
                alias_key = f"{source.parent.name}/{source.name}".upper()
                filename = policy.get("file_aliases", {}).get(alias_key, source.name)
                movie_paths.append(
                    f"({rust_cbytes(record['name'])}, {rust_cbytes(path)}, "
                    f"{rust_cbytes(path + filename)})"
                )
    movie_sizes = []
    inventory = game.work / "conversion/analysis/inventory.json"
    if (
        port.get("director_version") in (600, 700)
        and port.get("full_engine")
        and inventory.is_file()
    ):
        for record in json.loads(inventory.read_text())["files"]:
            stage = record.get("stage") or {}
            width, height = stage.get("width"), stage.get("height")
            if width and height:
                movie_sizes.append(f"({rust_cbytes(record['name'])}, {width}, {height})")
    stream_names: list[str] = []
    stream_index = game.work / "converted/streams.json"
    if stream_index.is_file() and (names := json.loads(stream_index.read_text())):
        stream_names = [rust_cbytes(n) for n in sorted(names)]

    absent_streams = game.source.get("absent_streams", [])
    if not isinstance(absent_streams, list) or any(
        not isinstance(name, str) or name != name.lower() or any(c in name for c in "\0\\:")
        or any(part in ("", ".", "..") for part in name.split("/"))
        for name in absent_streams
    ):
        raise ValueError(f"{game.slug}: absent_streams must list normalized stream names")

    def opt_bytes(val: str | None) -> str:
        return f"Some({rust_cbytes(val)})" if val is not None else "None"

    field = table.get("key_field")
    if not field:
        key_field = "KeyFieldProfile::None"
    elif "sprite" in field:
        key_field = (
            f"KeyFieldProfile::Sprite {{ "
            f"movie: {rust_cbytes(field['movie'])}, "
            f"sprite: {int(field['sprite'])}, "
            f"global: {rust_cbytes(field['global'])}, "
            f"value: {rust_cbytes(field['value'])} }}"
        )
    else:
        frames = ", ".join(str(int(f)) for f in field["frames"])
        key_field = (
            f"KeyFieldProfile::Member {{ "
            f"movie: {rust_cbytes(field['movie'])}, "
            f"member: {rust_cbytes(field['member'])}, "
            f"frames: &[{frames}] }}"
        )

    stage_w, stage_h = (800, 600) if native_stage(game) else (640, 480)
    indexed_assets = ", ".join(map(rust_cbytes, system_win_4_bit_assets(game)))
    lines = [
        "// Generated from the game's game.toml by director64; do not edit.",
        "pub static COMPILED_GAME_PROFILE: GameProfile = GameProfile {",
        f"    entry_movie: {rust_cbytes(port['entry_movie'])},",
        f"    abi: [{abi}],",
        f"    save_slot_bytes: {table.get('save_slot_bytes', 65536)},",
        f"    save_paths: {'true' if table.get('save_paths') else 'false'},",
        f"    saves: &[{', '.join(saves)}],",
        f"    files: &[{', '.join(files)}],",
        f"    folders: &[{', '.join(folders)}],",
        f"    movie_folders: &[{', '.join(movie_folders)}],",
        f"    stream_root: {opt_bytes(stream_root)},",
        f"    movie_paths: &[{', '.join(movie_paths)}],",
        f"    movie_sizes: &[{', '.join(movie_sizes)}],",
        f"    stream_names: &[{', '.join(stream_names)}],",
        f"    absent_streams: &[{', '.join(map(rust_cbytes, absent_streams))}],",
        f"    system_win_4_bit_assets: &[{indexed_assets}],",
        f"    long_date: {opt_bytes(table.get('long_date'))},",
        f"    movie_path: {opt_bytes(table.get('movie_path'))},",
        f"    data_folder: {opt_bytes(table.get('data_folder'))},",
        f"    right_mouse_movie: {opt_bytes(table.get('right_mouse_movie'))},",
        f"    pad_arrows_movie: {opt_bytes(table.get('pad_arrows_movie'))},",
        f"    key_field: {key_field},",
        f"    stream_paths: {'true' if table.get('stream_paths') else 'false'},",
        f"    media_root: {opt_bytes(_media_root(game))},",
        f"    color_depth: {_color_depth(game)},",
        f"    stage_width: {stage_w},",
        f"    stage_height: {stage_h},",
        f"    source_cursor_mask: {source_cursor_mask(game)},",
        f"    image_budget: {image_budget},",
        "};",
        "",
    ]
    return "\n".join(lines)


def family_defines(game: GameSpec) -> list[str]:
    """Host and game defaults for the unified runtime."""
    defines = []
    if game.data.get("player", {}).get("stream_paths"):
        defines.append("-DDIRECTOR64_STREAM_PATHS=1")
    if root := _media_root(game):
        defines.append(f"-DDIRECTOR64_MEDIA_ROOT={root}")
    if depth := _color_depth(game):
        defines.append(f"-DDIRECTOR64_COLOR_DEPTH={depth}")
    if native_stage(game):
        defines.append("-DDIRECTOR64_NATIVE_STAGE=1")
    return defines


def game_defines(game: GameSpec) -> list[str]:
    """Per-game save capacity and executable cursor mask defines."""
    defines = []
    if player(game).get("save_slot_bytes", 65536) != 65536:
        defines.append(f"-DDIRECTOR64_SAVE_SLOT_BYTES={player(game)['save_slot_bytes']}u")
    if mask := source_cursor_mask(game):
        defines.append(f"-DDIRECTOR64_SOURCE_CURSOR_MASK={mask}u")
    return defines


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


def package_validator(root: Path) -> Path:
    """Universal Rust package validator binary (`runtime/src/bin/package_validate.rs`)."""
    subprocess.run(
        [
            "cargo",
            "build",
            "--release",
            "--locked",
            "--quiet",
            "--manifest-path",
            root / "runtime/Cargo.toml",
            "--bin",
            "package_validate",
        ],
        cwd=root,
        check=True,
    )
    return root / "runtime/target/release/package_validate"


def validate_package(game: GameSpec, output: Path, package: Path) -> dict:
    """Load every package record with the universal Rust package loader."""
    del output
    tool = package_validator(game.root)
    result = subprocess.run(
        [tool, package, abi_digest(game.root).hex()], capture_output=True, text=True, check=False
    )
    if result.returncode:
        raise ValueError(f"{package}: runtime rejected converted package:\n{result.stderr}")
    return json.loads(result.stdout)
