"""Source-free tests for the Lima Windows VM backend and original-windows importer."""

import json
import socket
import threading

import pytest

from director64.validate.visual import import_original_reference, sha256, write_png
from director64.validate.windows_runner import (
    qmp_command,
    render_lima_config,
    restore_warm_snapshot,
    save_warm_snapshot,
)


def test_lima_template_has_no_hardcoded_host_paths_and_renders_cleanly(tmp_path):
    iso = tmp_path / "windows-eval.iso"
    rendered = render_lima_config(windows_iso=iso, cpus=8, memory="12GiB", disk="80GiB")
    assert str(iso) in rendered
    assert "cpus: 8" in rendered
    assert 'memory: "12GiB"' in rendered
    assert 'disk: "80GiB"' in rendered
    assert "{{" not in rendered
    assert "/var/home/" not in rendered
    assert "GuestRunner" in rendered


def test_qmp_command_protocol_round_trip(tmp_path):
    sock_path = tmp_path / "qmp.sock"
    received = []

    def server():
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as srv:
            srv.bind(str(sock_path))
            srv.listen(1)
            conn, _ = srv.accept()
            with conn:
                conn.sendall(b'{"QMP":{"version":{"qemu":{"major":9}}}}\n')
                reader = conn.makefile("r", encoding="utf-8")
                received.append(json.loads(reader.readline()))
                conn.sendall(b'{"return":{}}\n')
                received.append(json.loads(reader.readline()))
                # Emit an async event before the command reply to verify filtering.
                conn.sendall(b'{"event":"STOP"}\n')
                conn.sendall(b'{"return":""}\n')

    thread = threading.Thread(target=server, daemon=True)
    thread.start()
    while not sock_path.exists():
        pass
    reply = qmp_command(
        sock_path, "human-monitor-command", {"command-line": "loadvm clean-ready"}
    )
    thread.join(timeout=5)
    assert reply == {"return": ""}
    assert received[0]["execute"] == "qmp_capabilities"
    assert received[1]["arguments"]["command-line"] == "loadvm clean-ready"


def test_snapshot_rejects_unsafe_names():
    with pytest.raises(ValueError, match="invalid snapshot name"):
        restore_warm_snapshot("director64-windows", "clean; rm -rf /")
    with pytest.raises(ValueError, match="invalid snapshot name"):
        save_warm_snapshot("director64-windows", "../escape")


def test_import_original_reference_accepts_lima_windows_as_original_windows(tmp_path):
    ref_dir = tmp_path / "ref"
    port_dir = tmp_path / "port"
    baseline_dir = tmp_path / "baseline"
    ref_dir.mkdir()
    port_dir.mkdir()

    w, h = 16, 12
    rgba = bytes([40, 80, 120, 255] * (w * h))
    write_png(ref_dir / "boot.png", w, h, rgba)
    (ref_dir / "replay.json").write_text('{"schema_version":1}\n', encoding="utf-8")
    dirapi_sha = "1" * 64
    iml32_sha = "2" * 64
    src_sha = "3" * 64
    plan_sha = "4" * 64

    (ref_dir / "provenance.json").write_text(
        json.dumps({
            "schema_version": 1,
            "kind": "original-reference-capture",
            "original_game_unmodified": True,
            "runner": {"name": "lima-windows", "vm": "director64-windows"},
            "game": "findus-birthday",
            "declared_director_version": 850,
            "source": {
                "iso_sha256": src_sha,
                "files": {"DIRAPI.DLL": dirapi_sha, "IML32.DLL": iml32_sha},
            },
            "replay": {"id": "boot", "sha256": sha256(ref_dir / "replay.json")},
        }),
        encoding="utf-8",
    )
    (ref_dir / "capture.json").write_text(
        json.dumps({
            "schema_version": 1,
            "capture_complete": True,
            "loaded_modules": {
                r"C:\Original\DIRAPI.DLL": {"sha256": dirapi_sha, "file_versions": ["8.5.1r104"]},
                r"C:\Original\IML32.DLL": {"sha256": iml32_sha, "file_versions": ["8.5.1r104"]},
            },
            "checkpoints": [
                {
                    "id": "boot",
                    "at_ms": 1000,
                    "path": "boot.png",
                    "sha256": sha256(ref_dir / "boot.png"),
                }
            ],
        }),
        encoding="utf-8",
    )
    (port_dir / "capture.json").write_text(
        json.dumps({
            "schema_version": 1,
            "status": "captured",
            "stage": [w, h],
            "provenance": {
                "game": "findus-birthday",
                "source_sha256": src_sha,
                "plan_sha256": plan_sha,
                "build_sha256": "5" * 64,
            },
            "checkpoints": [{"label": "boot", "frames": [{"rgba": "boot-000.rgba"}]}],
        }),
        encoding="utf-8",
    )
    mapping = tmp_path / "mapping.json"
    mapping.write_text(
        json.dumps({
            "schema_version": 1,
            "reviewed_alignment": True,
            "alignment_note": "synthetic native-windows alignment check",
            "port_plan_sha256": plan_sha,
            "checkpoints": {"boot": {"frames": [{"port_sample": 0, "reference_id": "boot"}]}},
        }),
        encoding="utf-8",
    )
    result = import_original_reference(ref_dir, port_dir, mapping, baseline_dir, reviewer="tester")
    assert result["kind"] == "original-windows"
    assert (baseline_dir / "baseline.json").is_file()
