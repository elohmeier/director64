"""Android build freshness and install guards, without game media or the SDK."""

from __future__ import annotations

import hashlib
import json
from types import SimpleNamespace

import pytest

from director64 import android, runtime_build
from director64.project import GameSpec


def repair_game(tmp_path):
    original, repaired = b"original disc", b"repaired disc"
    source = {
        "id": "sha256-" + hashlib.sha256(original).hexdigest()[:12],
        "file": "original.iso", "sha256": hashlib.sha256(original).hexdigest(),
        "bytes": len(original), "kind": "iso9660",
        "repairs": [{"file": "repaired.iso", "sha256": hashlib.sha256(repaired).hexdigest(),
                     "bytes": len(repaired), "recipe": "host/media-repair.json"}],
    }
    game = GameSpec(
        tmp_path, "fixture", {"title": "Fixture", "port": {"director_version": 850}}, source
    )
    game.media.parent.mkdir(parents=True)
    game.media.write_bytes(original)
    return game, game.media.parent / "repaired.iso", repaired


def test_apk_install_requires_current_source_and_untampered_build_receipt(tmp_path, monkeypatch):
    game = SimpleNamespace(
        dist=tmp_path, slug="synthetic", source={"sha256": "disc"}, image_identity={}
    )
    path = android.apk_path(game)
    path.write_bytes(b"APK")
    monkeypatch.setattr(android, "apk_input_digest", lambda game, abis: "current")
    with pytest.raises(ValueError, match="stale build receipt"):
        android.verify_apk(game)
    receipt = {
        "source_sha256": "disc",
        "abis": ["armeabi-v7a"],
        "inputs": "current",
        "apk_sha256": runtime_build.sha256(path),
    }
    stamp = android.apk_receipt_path(game)
    stamp.write_text(json.dumps(receipt))
    assert android.verify_apk(game) == path
    for key, wrong in [("inputs", "old"), ("source_sha256", "other-disc")]:
        stamp.write_text(json.dumps({**receipt, key: wrong}))
        with pytest.raises(ValueError, match="stale build receipt"):
            android.verify_apk(game)
    stamp.write_text(json.dumps(receipt))
    path.write_bytes(b"BAD")
    with pytest.raises(ValueError, match="stale build receipt"):
        android.verify_apk(game)


def test_failed_rebuild_invalidates_previous_install_receipt(tmp_path, monkeypatch):
    game = SimpleNamespace(
        root=tmp_path,
        dist=tmp_path,
        work=tmp_path / "build",
        slug="synthetic",
        source={"sha256": "disc", "id": "source"},
        require_port=lambda: None,
    )
    android.apk_receipt_path(game).write_text("previous success")
    monkeypatch.setattr(android, "apk_input_digest", lambda game, abis: "current")

    def failed(*args, **kwargs):
        raise ValueError("source media failed")

    monkeypatch.setattr(android, "convert", failed)
    with pytest.raises(ValueError, match="source media failed"):
        android.build(game, 1, ["armeabi-v7a"], False)
    assert not android.apk_receipt_path(game).exists()


def test_apk_receipt_tracks_selected_image_without_changing_edition(tmp_path, monkeypatch):
    game, repaired, data = repair_game(tmp_path)
    edition = game.source["sha256"]
    for name in (
        "src/director64/android.py", "src/director64/android_packs.py",
        "src/director64/project.py",
        "src/director64/runtime_build.py", runtime_build.FONT,
        "tools/director/validate-package.c",
    ):
        path = tmp_path / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("fixture")
    monkeypatch.setattr(runtime_build, "profile_entry", lambda game: {"source": game.source})
    monkeypatch.setattr(android, "source_digest", lambda root: "converter")
    game.dist.mkdir(parents=True)
    apk = android.apk_path(game)
    apk.write_bytes(b"APK")
    abis = ["armeabi-v7a"]

    def receipt():
        value = {
            "source_sha256": edition, "abis": abis,
            "inputs": android.apk_input_digest(game, abis),
            "apk_sha256": runtime_build.sha256(apk),
            "source_image": {key: game.image[key] for key in ("file", "sha256", "bytes")},
        }
        android.apk_receipt_path(game).write_text(json.dumps(value))
        return value

    original = receipt()
    assert android.verify_apk(game) == apk
    packer = tmp_path / "src/director64/android_packs.py"
    packer.write_text("changed packing")
    with pytest.raises(ValueError, match="stale build receipt"):
        android.verify_apk(game)
    packer.write_text("fixture")
    game.data["android"] = {"title": "Short TV title"}
    assert android.apk_input_digest(game, abis) != original["inputs"]
    with pytest.raises(ValueError, match="stale build receipt"):
        android.verify_apk(game)
    del game.data["android"]
    repaired.write_bytes(data)
    assert android.apk_input_digest(game, abis) != original["inputs"]
    with pytest.raises(ValueError, match="stale build receipt"):
        android.verify_apk(game)
    updated = receipt()
    assert android.verify_apk(game) == apk
    for field in ("file", "sha256", "bytes"):
        altered = {**updated, "source_image": {**updated["source_image"], field: "wrong"}}
        android.apk_receipt_path(game).write_text(json.dumps(altered))
        with pytest.raises(ValueError, match="stale build receipt"):
            android.verify_apk(game)
    receipt()
    repaired.unlink()
    assert android.apk_input_digest(game, abis) == original["inputs"]
    with pytest.raises(ValueError, match="stale build receipt"):
        android.verify_apk(game)
    assert game.source["sha256"] == edition


def test_cover_prefers_game_dir_and_falls_back_to_media_artwork(tmp_path):
    game = GameSpec(
        tmp_path, "fixture", {"title": "Fixture", "port": {"director_version": 850}},
        {"id": "src", "file": "disc.iso", "sha256": "0" * 64, "bytes": 1, "kind": "iso9660"},
    )
    assert android.cover(game) is None

    art_dir = tmp_path / "media" / "fixture" / "artwork"
    art_dir.mkdir(parents=True)
    (art_dir / "00_booklet.pdf").write_bytes(b"%PDF")
    (art_dir / "02_back.jpg").write_bytes(b"back")
    (art_dir / "03_disc.jpg").write_bytes(b"disc")
    assert android.cover(game) is None

    box_front = art_dir / "01_box_front.jpg"
    box_front.write_bytes(b"box")
    assert android.cover(game) == box_front

    jewel_front = art_dir / "03_jewelcase_front.jpg"
    jewel_front.write_bytes(b"jewel")
    assert android.cover(game) == jewel_front

    cover_png = art_dir / "01_cover.png"
    cover_png.write_bytes(b"cover")
    assert android.cover(game) == cover_png

    game.directory.mkdir(parents=True)
    override = game.directory / "cover.jpg"
    override.write_bytes(b"override")
    assert android.cover(game) == override


def test_apk_input_digest_tracks_media_artwork_cover(tmp_path, monkeypatch):
    game, _, _ = repair_game(tmp_path)
    for name in (
        "src/director64/android.py", "src/director64/android_packs.py",
        "src/director64/project.py",
        "src/director64/runtime_build.py", runtime_build.FONT,
        "tools/director/validate-package.c",
    ):
        path = tmp_path / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("fixture")
    monkeypatch.setattr(runtime_build, "profile_entry", lambda game: {"source": game.source})
    monkeypatch.setattr(android, "source_digest", lambda root: "converter")

    abis = ["armeabi-v7a"]
    without_cover = android.apk_input_digest(game, abis)
    art = tmp_path / "media" / game.slug / "artwork" / "01_cover.png"
    art.parent.mkdir(parents=True)
    art.write_bytes(b"cover-v1")
    with_cover = android.apk_input_digest(game, abis)
    assert with_cover != without_cover
    art.write_bytes(b"cover-v2")
    assert android.apk_input_digest(game, abis) != with_cover


def test_artwork_generates_icon_even_without_cover(tmp_path, monkeypatch):
    game = GameSpec(
        tmp_path, "fixture", {"title": "Fixture Title", "port": {"director_version": 850}},
        {"id": "src", "file": "disc.iso", "sha256": "0" * 64, "bytes": 1, "kind": "iso9660"},
    )
    calls = []
    monkeypatch.setattr(android.shutil, "which", lambda name: "/usr/bin/magick")

    def fake_run(cmd, check=False):
        calls.append(cmd)
        out = cmd[-1]
        tmp_path.joinpath(out).write_bytes(b"PNG")

    monkeypatch.setattr(android.subprocess, "run", fake_run)
    res = tmp_path / "res"
    android.artwork(game, res)
    outputs = [cmd[-1] for cmd in calls]
    assert str(res / "drawable-xhdpi/icon.png") in outputs
    assert str(res / "drawable-xhdpi/banner.png") in outputs
