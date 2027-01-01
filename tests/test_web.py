"""The web and Android runtime builds: Rust game profile, Cargo flags and site packs."""

from __future__ import annotations

import fcntl
import json
import struct
import zlib
from dataclasses import replace

import pytest

from director64 import runtime_build, web
from director64.project import GameSpec, repository


def test_profile_rust_carries_the_player_table():
    profile = web.profile_rust(GameSpec.load("findus-circus"))
    assert 'entry_movie: b"PF2\\0"' in profile
    assert 'saves: &[b"score.dat\\0", b"pf2.ini\\0"]' in profile
    assert f"movie_path: Some({web.rust_cbytes('C:\\PF2\\')})" in profile
    assert "frames: &[105, 114, 175, 184]" in profile
    assert "saves: &[]" in web.profile_rust(GameSpec.load("loewenzahn-1"))


def test_source_absent_streams_are_scoped_to_the_pinned_edition():
    game = GameSpec.load("findus-ghosts")
    assert 'absent_streams: &[b"sounds/292\\0"]' in web.profile_rust(game)
    other = replace(game, source={key: value for key, value in game.source.items()
                                  if key != "absent_streams"})
    assert "absent_streams: &[]" in web.profile_rust(other)


def test_runtime_profile_uses_unambiguous_color_index_metadata(tmp_path):
    game = replace(GameSpec.load("findus-circus"), root=tmp_path)
    game.work.mkdir(parents=True)
    bitmap = {"cast": 1, "type": 1, "depth": 4, "palette": -101}
    model = game.work / "model.json"
    before = web.runtime_inputs(game)
    assert runtime_build.system_win_4_bit_assets(game) == []
    model.write_text(json.dumps({
        "movies": [{"name": "MASK.DXR", "members": [
            dict(bitmap, number=1, asset="verified.fdi"),
            dict(bitmap, number=2, asset="ambiguous.fdi"),
            dict(bitmap, number=3, asset="ambiguous.fdi", palette=0),
            dict(bitmap, number=4, asset="eight-bit.fdi", depth=8),
            dict(bitmap, number=5, asset="repaired.fdi"),
        ]}],
        "approximations": [{
            "kind": "source-palette-reference-repair", "movie": "MASK.DXR", "cast": 1, "member": 5,
        }],
    }))
    assert runtime_build.system_win_4_bit_assets(game) == ["verified.fdi"]
    assert web.runtime_inputs(game) != before


def test_full_engine_keeps_source_family_and_exact_stream_directories():
    flags = web.family_defines(GameSpec.load("loewenzahn-3"))
    assert "-DDIRECTOR64_STREAM_PATHS=1" in flags
    assert not any(f.startswith("-DDIRECTOR64_DIRECTOR_VERSION=") for f in flags)
    assert "-DDIRECTOR64_D85=1" not in flags
    profile = web.profile_rust(GameSpec.load("loewenzahn-4"))
    path = web.rust_cbytes("C:\\DATA\\SLIDE\\BRUECK\\")
    assert f'(b"BRUECK\\0", {path})' in profile
    assert "stream_root: Some(" in profile
    assert "-DDIRECTOR64_COLOR_DEPTH=8" in web.family_defines(GameSpec.load("findus-garden"))
    assert "-DDIRECTOR64_SOURCE_CURSOR_MASK=12u" in web.game_defines(GameSpec.load("loewenzahn-1"))
    assert "source_cursor_mask: 12," in web.profile_rust(GameSpec.load("loewenzahn-1"))


def test_unknown_player_keys_are_refused():
    game = GameSpec.load("findus-workshop")
    game = replace(game, data={**game.data, "player": {"save_files": []}})
    with pytest.raises(ValueError, match="unknown \\[player\\] keys"):
        web.player(game)


@pytest.mark.parametrize("size", [False, 65535, 16777217, 65536.0, "65536"])
def test_save_capacity_rejects_invalid_values(size):
    game = GameSpec.load("findus-workshop")
    game = replace(game, data={**game.data, "player": {"save_slot_bytes": size}})
    with pytest.raises(ValueError, match="save_slot_bytes must be an integer"):
        web.profile_rust(game)


def test_painting_profiles_have_large_binary_cast_storage_only_where_required():
    for slug in ("loewenzahn-6", "loewenzahn-7", "loewenzahn-advent"):
        game = GameSpec.load(slug)
        profile = web.profile_rust(game)
        assert "save_slot_bytes: 16777216," in profile
        assert "-DDIRECTOR64_SAVE_SLOT_BYTES=16777216u" in web.game_defines(game)
        assert "temp.cst|temp" in web.player(game)["saves"]
        for cast in ("images", "library"):
            aliases = f"{cast}.cst|{cast}"
            if slug == "loewenzahn-7":
                aliases += f"|fotolabor__{cast}.cxt"
            assert aliases in web.player(game)["saves"]
    assert "tempimages.cst|tempimages" in web.player(GameSpec.load("loewenzahn-7"))["saves"]
    for slug in ("findus-birthday", "loewenzahn-8"):
        profile = web.profile_rust(GameSpec.load(slug))
        assert "save_slot_bytes: 65536," in profile


def test_runtime_is_built_with_cargo_wasm32_and_expected_exports():
    willy = GameSpec.load("willy-werkel-cars")
    assert web.family_defines(willy) == ["-DDIRECTOR64_MEDIA_ROOT=Willy1"]
    assert 'right_mouse_movie: Some(b"05.DXR\\0")' in web.profile_rust(willy)
    mucklas = GameSpec.load("findus-mucklas")
    mucklas_profile = web.profile_rust(mucklas)
    assert 'pad_arrows_movie: Some(b"KR.DXR\\0")' in mucklas_profile
    assert "sprite: 39," in mucklas_profile
    assert web.game_defines(willy) == []
    command = web.compile_command(willy, willy.work / "web")
    assert command[:4] == ["cargo", "build", "--release", "--locked"]
    assert web.WASM_TARGET in command
    assert "platforms/web/rust/Cargo.toml" in command
    assert "d64_load_package" in web.EXPORTS and "d64_rpc" in web.EXPORTS
    assert "d64_step_pad" in web.EXPORTS and "d64_native_cursor" in web.EXPORTS
    assert "d64_pointer_player" not in web.EXPORTS and "d64_render_pads" not in web.EXPORTS


def test_site_packs_keep_images_compressed(tmp_path):
    raw = b"pixels" * 50
    deflate = zlib.compressobj(9, zlib.DEFLATED, -15)
    stored = b"D64Z" + struct.pack(">I", len(raw)) + deflate.compress(raw) + deflate.flush()
    source, assets = tmp_path / "game", tmp_path / "assets"
    source.mkdir()
    assets.mkdir()
    (source / "images.bin").write_bytes(b"D64W" + stored)
    (source / "images.json").write_text(json.dumps({"a.fdi": [4, len(stored)], "w.fdi": [0, 4]}))
    web.write_pack(source, "images", assets)
    assert json.loads((assets / "images.json").read_text()) == {
        "w.fdi": [0, 4],
        "a.fdi": [4, len(stored)],
    }
    assert (assets / "images.bin").read_bytes() == b"D64W" + stored
    with pytest.raises(ValueError, match="length"):
        web.inflated(b"D64Z" + struct.pack(">I", 1) + stored[8:])


def test_notices_carry_every_license_text_they_cite():
    root = repository()
    text = web.notices(root, "header\n")
    assert text.startswith("header\n") and "MIT License" in text
    for path in (root / "licenses").glob("*.txt"):
        assert path.read_text(encoding="utf-8").splitlines()[0] in text


def test_runtime_receipt_detects_source_changes_during_compile(tmp_path, monkeypatch):
    game = replace(GameSpec.load("findus-birthday"), root=tmp_path)
    source = tmp_path / "runtime/src/fixture.rs"
    source.parent.mkdir(parents=True)
    source.write_text("before")
    monkeypatch.setattr(web, "profile_rust", lambda game: "synthetic profile")
    monkeypatch.setattr(web, "compile_command", lambda game, output: ["compiler"])
    monkeypatch.setattr(web, "cargo_wasm", lambda *args: source.write_text("after"))
    output = tmp_path / "build/runtime"
    with pytest.raises(ValueError, match="inputs changed"):
        web.build_runtime(game, output)
    assert not (output / "runtime-inputs.sha256").exists()
    monkeypatch.setattr(web, "cargo_wasm", lambda *args: None)
    web.build_runtime(game, output)
    receipt = (output / "runtime-inputs.sha256").read_text().strip()
    assert receipt == web.runtime_inputs(game)
    source.write_text("next change")
    assert receipt != web.runtime_inputs(game)


def test_web_build_holds_conversion_lock_until_shared_assets_are_consumed(tmp_path, monkeypatch):
    game = replace(GameSpec.load("findus-birthday"), root=tmp_path)
    observed = []

    def held(stage):
        with (
            (game.work / ".conversion.lock").open("a+") as contender,
            pytest.raises(BlockingIOError),
        ):
            fcntl.flock(contender, fcntl.LOCK_EX | fcntl.LOCK_NB)
        observed.append(stage)

    def convert(*args):
        held("conversion")
        return game.work / "converted"

    def runtime(*args):
        held("compilation")
        return []

    def site(*args):
        held("asset-copy")
        return game.dist / "web"

    monkeypatch.setattr(web, "convert", convert)
    monkeypatch.setattr(web, "build_runtime", runtime)
    monkeypatch.setattr(web, "build_site", site)
    assert web.build(game) == game.dist / "web"
    assert observed == ["conversion", "compilation", "asset-copy"]
    with (game.work / ".conversion.lock").open("a+") as contender:
        fcntl.flock(contender, fcntl.LOCK_EX | fcntl.LOCK_NB)
