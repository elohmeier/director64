"""Native Windows reference capture backend via a dedicated Lima QEMU VM.

Produces the exact same capture artifact contract (`provenance.json`,
`capture.json`, `replay.json`, `original.mkv`, `original.wav`, checkpoints,
`loaded_modules`, `experiment-result.txt`) as `reference_runner.py` (Wine),
with `runner.name = "lima-windows"` and `native_windows_validated = True`.

Clean-state reproducibility uses QEMU QMP `loadvm` warm snapshots (`clean-ready`)
when the Lima VM exposes a QMP socket, avoiding slow cold boots and registry
contamination between games.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import socket
import subprocess
import uuid
from datetime import UTC, datetime
from pathlib import Path

from ..project import GameSpec, repository
from .reference import layout_for
from .reference_runner import (
    FULL_SCRIPT_MARKER,
    IDENTIFIER,
    SCHEMA,
    digest,
    experiment_output,
    read_replay,
    write_json,
)

DEFAULT_VM_NAME = "director64-windows"
DEFAULT_SNAPSHOT = "clean-ready"
GUEST_RUNNER_PORT = 18640
DEFAULT_PYTHON_EMBED_URL = (
    "https://www.python.org/ftp/python/3.12.8/python-3.12.8-embed-amd64.zip"
)
DEFAULT_FFMPEG_ZIP_URL = (
    "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/"
    "ffmpeg-master-latest-win64-gpl.zip"
)


def render_lima_config(
    *,
    windows_iso: Path,
    virtio_iso: str = (
        "https://fedorapeople.org/groups/virt/virtio-win/direct-downloads/"
        "archive-virtio/virtio-win-0.1.271-1/virtio-win-0.1.271.iso"
    ),
    cpus: int = 6,
    memory: str = "8GiB",
    disk: str = "64GiB",
    root: Path | None = None,
) -> str:
    """Render the parameterized Lima Windows template without hardcoding host paths."""
    root = root or repository()
    template = (root / "tools/reference/windows-vm/lima.yaml.tmpl").read_text(encoding="utf-8")
    return (
        template.replace("{{WINDOWS_ISO}}", str(windows_iso))
        .replace("{{VIRTIO_ISO}}", virtio_iso)
        .replace("{{VM_CPUS}}", str(cpus))
        .replace("{{VM_MEMORY}}", memory)
        .replace("{{VM_DISK}}", disk)
    )


def qmp_command(sock_path: Path, execute: str, arguments: dict | None = None,
                timeout: float = 30.0) -> dict:
    """Send one JSON command over a QEMU QMP Unix domain socket."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
        sock.settimeout(timeout)
        sock.connect(str(sock_path))
        reader = sock.makefile("r", encoding="utf-8")
        # Consume QMP greeting banner, then enter capabilities mode.
        reader.readline()
        sock.sendall(b'{"execute":"qmp_capabilities"}\n')
        caps = json.loads(reader.readline())
        if "error" in caps:
            raise RuntimeError(f"QMP capabilities failed: {caps['error']}")
        payload: dict = {"execute": execute}
        if arguments:
            payload["arguments"] = arguments
        sock.sendall((json.dumps(payload) + "\n").encode("utf-8"))
        while True:
            line = reader.readline()
            if not line:
                raise RuntimeError(f"QMP closed before replying to {execute}")
            reply = json.loads(line)
            if "return" in reply or "error" in reply:
                return reply


def qmp_socket_for(vm_name: str) -> Path | None:
    """Locate the Lima QEMU QMP socket if present."""
    candidate = Path.home() / ".lima" / vm_name / "qmp.sock"
    return candidate if candidate.exists() else None


def restore_warm_snapshot(vm_name: str, snapshot: str = DEFAULT_SNAPSHOT) -> dict:
    """Restore a warm logged-in QEMU snapshot via QMP (`human-monitor-command`)."""
    if not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", snapshot):
        raise ValueError(f"invalid snapshot name: {snapshot}")
    sock = qmp_socket_for(vm_name)
    if sock is None:
        return {"restored": False, "reason": "no qmp.sock found"}
    reply = qmp_command(
        sock,
        "human-monitor-command",
        {"command-line": f"loadvm {snapshot}"},
        timeout=60.0,
    )
    if "error" in reply:
        return {"restored": False, "reason": str(reply["error"])}
    output = str(reply.get("return", "")).strip()
    if output:
        return {"restored": False, "reason": output}
    # Restoring VM RAM invalidates existing TCP/SSH connections; drop Lima's
    # ControlMaster mux socket so the next `limactl shell`/`copy` reconnects cleanly.
    ssh_sock = Path.home() / ".lima" / vm_name / "ssh.sock"
    ssh_sock.unlink(missing_ok=True)
    return {"restored": True, "snapshot": snapshot}


def save_warm_snapshot(vm_name: str, snapshot: str = DEFAULT_SNAPSHOT) -> dict:
    """Save a warm logged-in QEMU snapshot via QMP (`savevm`)."""
    if not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", snapshot):
        raise ValueError(f"invalid snapshot name: {snapshot}")
    sock = qmp_socket_for(vm_name)
    if sock is None:
        raise ValueError(f"Lima VM {vm_name!r} has no QMP socket (~/.lima/{vm_name}/qmp.sock)")
    reply = qmp_command(
        sock,
        "human-monitor-command",
        {"command-line": f"savevm {snapshot}"},
        timeout=120.0,
    )
    if "error" in reply or str(reply.get("return", "")).strip():
        raise RuntimeError(f"savevm {snapshot} failed: {reply}")
    return {"saved": True, "snapshot": snapshot}


def vm_status(vm_name: str = DEFAULT_VM_NAME) -> dict:
    """Query `limactl list --json` for the dedicated director64 Windows VM."""
    if not shutil.which("limactl"):
        return {"available": False, "reason": "limactl not installed"}
    completed = subprocess.run(
        ["limactl", "list", "--json", vm_name],
        capture_output=True,
        text=True,
        check=False,
    )
    if completed.returncode != 0 or not completed.stdout.strip():
        return {"available": False, "vm": vm_name, "reason": "VM instance does not exist"}
    info = json.loads(completed.stdout.splitlines()[0])
    return {
        "available": info.get("status") == "Running",
        "vm": vm_name,
        "status": info.get("status"),
        "cpus": info.get("cpus"),
        "memory": info.get("memory"),
        "qmp_socket": str(qmp_socket_for(vm_name) or ""),
    }


def vm_check(vm_name: str = DEFAULT_VM_NAME) -> dict:
    """Inspect guest readiness: Session 1 runner health, Python, FFmpeg, audio, display."""
    base = vm_status(vm_name)
    if not base.get("available"):
        return {**base, "ready": False}
    probe = _lima_powershell(
        vm_name,
        "$env:Path = 'C:\\Director64\\python;C:\\Director64\\bin;' + $env:Path; "
        f"$health = $null; try {{ $health = Invoke-RestMethod -Uri "
        f"'http://127.0.0.1:{GUEST_RUNNER_PORT}/health' -TimeoutSec 3 }} catch {{}}; "
        "$os = Get-CimInstance Win32_OperatingSystem; "
        "$audio = @(Get-CimInstance Win32_SoundDevice | ForEach-Object Name); "
        "$gpu = @(Get-CimInstance Win32_VideoController | ForEach-Object Name); "
        "$py = (Get-Command python -ErrorAction SilentlyContinue).Source; "
        "$ff = (Get-Command ffmpeg -ErrorAction SilentlyContinue).Source; "
        "@{ os = ($os.Caption + ' ' + $os.Version); audio = $audio; gpu = $gpu; "
        "python = $py; ffmpeg = $ff; runner_health = $health } | ConvertTo-Json -Compress",
        timeout=30.0,
    )
    if probe.returncode != 0 or not probe.stdout.strip():
        return {**base, "ready": False, "error": (probe.stderr or probe.stdout).strip()}
    lines = [ln.strip() for ln in probe.stdout.splitlines() if ln.strip().startswith("{")]
    guest = json.loads(lines[-1]) if lines else {}
    ready = bool(
        guest.get("python")
        and guest.get("ffmpeg")
        and isinstance(guest.get("runner_health"), dict)
        and guest["runner_health"].get("ok")
    )
    return {**base, "ready": ready, "guest": guest}


def vm_bootstrap(
    vm_name: str = DEFAULT_VM_NAME,
    *,
    python_url: str = DEFAULT_PYTHON_EMBED_URL,
    ffmpeg_url: str = DEFAULT_FFMPEG_ZIP_URL,
    root: Path | None = None,
) -> dict:
    """Install stdlib Python + FFmpeg + Session 1 guest runner inside the Windows VM."""
    root = root or repository()
    base = vm_status(vm_name)
    if not base.get("available"):
        raise ValueError(f"Lima Windows VM {vm_name!r} is not running")
    guest_script = root / "tools/reference/windows-vm/guest_runner.py"
    if not guest_script.is_file():
        raise ValueError(f"missing guest runner script: {guest_script}")

    prep = _lima_powershell(
        vm_name,
        "New-Item -Path 'C:\\Director64\\bin','C:\\Director64\\python','C:\\Director64\\jobs' "
        "-ItemType Directory -Force | Out-Null",
        timeout=60.0,
    )
    if prep.returncode != 0:
        raise RuntimeError(f"failed creating C:\\Director64 dirs: {prep.stderr}")

    subprocess.run(
        ["limactl", "copy", str(guest_script), f"{vm_name}:C:/Director64/guest_runner.py"],
        check=True,
    )

    install_ps = f"""
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$dir = 'C:\\Director64'
$pyExe = "$dir\\python\\python.exe"
if (-not (Test-Path $pyExe)) {{
    $zip = "$dir\\python-embed.zip"
    Invoke-WebRequest -Uri '{python_url}' -OutFile $zip
    Expand-Archive -Path $zip -DestinationPath "$dir\\python" -Force
    Remove-Item $zip -Force
}}
$ffExe = "$dir\\bin\\ffmpeg.exe"
if (-not (Test-Path $ffExe)) {{
    $zip = "$dir\\ffmpeg.zip"
    $tmp = "$dir\\ffmpeg-tmp"
    Invoke-WebRequest -Uri '{ffmpeg_url}' -OutFile $zip
    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    Get-ChildItem -Path $tmp -Recurse -Include ffmpeg.exe,ffprobe.exe |
        ForEach-Object {{ Copy-Item $_.FullName -Destination "$dir\\bin\\" -Force }}
    Remove-Item $zip,$tmp -Recurse -Force
}}
$machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
foreach ($entry in @("$dir\\python", "$dir\\bin")) {{
    if ($machinePath -notlike "*$entry*") {{
        $machinePath = "$entry;$machinePath"
    }}
}}
[Environment]::SetEnvironmentVariable('Path', $machinePath, 'Machine')

# Stop any prior guest_runner.py process before restarting in interactive Session 1.
Get-CimInstance Win32_Process -Filter "Name='python.exe'" |
    Where-Object {{ $_.CommandLine -like '*guest_runner.py*' }} |
    ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}

$launcher = "$dir\\start-runner.ps1"
Set-Content -Path $launcher -Encoding ascii -Value @"
`$env:Path = 'C:\\Director64\\python;C:\\Director64\\bin;' + `$env:Path
`$py = 'C:\\Director64\\python\\python.exe'
`$al = @('C:\\Director64\\guest_runner.py', '--serve', '--port', '{GUEST_RUNNER_PORT}')
Start-Process -FilePath `$py -ArgumentList `$al -WindowStyle Hidden
"@

$user = "$env:COMPUTERNAME\\$env:USERNAME"
$taskArg = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$launcher`""
$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument $taskArg
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
Register-ScheduledTask -TaskName 'GuestRunner' -TaskPath '\\Director64VM\\' `
    -Action $action -Trigger $trigger -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName 'GuestRunner' -TaskPath '\\Director64VM\\'

$ok = $false
for ($i = 0; $i -lt 30; $i++) {{
    Start-Sleep -Milliseconds 500
    try {{
        $h = Invoke-RestMethod -Uri 'http://127.0.0.1:{GUEST_RUNNER_PORT}/health' -TimeoutSec 2
        if ($h.ok) {{ $ok = $true; break }}
    }} catch {{}}
}}
if (-not $ok) {{ throw 'GuestRunner did not respond on 127.0.0.1:{GUEST_RUNNER_PORT}/health' }}
Write-Output 'BOOTSTRAP_OK'
"""
    res = _lima_powershell(vm_name, install_ps, timeout=600.0)
    if res.returncode != 0 or "BOOTSTRAP_OK" not in res.stdout:
        raise RuntimeError(
            f"Windows VM bootstrap failed (rc={res.returncode}):\n{res.stdout}\n{res.stderr}"
        )
    return vm_check(vm_name)


def _lima_powershell(
    vm_name: str, script: str, *, timeout: float = 120.0
) -> subprocess.CompletedProcess:
    import base64

    encoded = base64.b64encode(script.encode("utf-16le")).decode("ascii")
    return subprocess.run(
        ["limactl", "shell", vm_name, "--", "powershell", "-NoProfile", "-EncodedCommand", encoded],
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )


def capture(
    game: GameSpec,
    *,
    replay_path: Path | None = None,
    experiment: str | None = None,
    unmodified: bool = False,
    source: Path | None = None,
    iso: Path | None = None,
    output: Path | None = None,
    windows_version: str = "win7",
    vm_name: str | None = None,
    snapshot: str | None = None,
) -> int:
    """Run an original Windows projector capture in the dedicated Lima Windows VM."""
    from ..media import extract_source

    vm = vm_name or os.environ.get("DIRECTOR64_WINDOWS_VM", DEFAULT_VM_NAME)
    status = vm_status(vm)
    if not status.get("available"):
        detail = status.get("reason", status.get("status"))
        raise ValueError(
            f"Lima Windows VM {vm!r} is not running ({detail}). "
            "Provision it from tools/reference/windows-vm/lima.yaml.tmpl first."
        )

    source_dir = (source or game.work / "extracted").resolve()
    iso_file = (iso or game.media).resolve(strict=True)
    if iso_file != game.media.resolve():
        raise ValueError("--iso must identify the selected, hash-pinned game image")
    extract_source(game, source_dir)
    inventory = None
    if game.source["kind"] == "iso9660":
        from ..iso import inventory_report

        with iso_file.open("rb") as handle:
            inventory = inventory_report(handle)

    layout = layout_for(
        game,
        source_dir,
        iso=iso_file,
        windows_version=windows_version,
        inventory=inventory,
        unmodified=unmodified,
    )
    layout["declared_saves"] = list(game.data.get("player", {}).get("saves", []))
    experiment_source = None
    if experiment:
        if not IDENTIFIER.fullmatch(experiment):
            raise ValueError("experiment must name a tools/reference synthetic Lingo probe")
        probe = game.root / "tools/reference" / f"{experiment}.lingo"
        experiment_source = probe.read_text(encoding="ascii")
        result_name, io_mode = experiment_output(experiment_source)
        layout["experiment"] = {
            "name": experiment,
            "result": result_name,
            "io_mode": io_mode,
            "source_sha256": digest(probe),
            "script_mode": (
                "full-script"
                if experiment_source.startswith(FULL_SCRIPT_MARKER + "\n")
                else "startup"
            ),
        }
    if inventory:
        layout["aliases"] = inventory.get("aliases", {})

    if replay_path is None:
        candidate = game.directory / "tests/reference/boot.json"
        if candidate.is_file():
            replay_path = candidate.resolve()
        else:
            replay_path = game.work / "reference/inputs/boot.json"
            replay_path.parent.mkdir(parents=True, exist_ok=True)
            write_json(
                replay_path,
                {
                    "schema_version": 1,
                    "id": f"{game.slug}-boot",
                    "clock": "host_monotonic_ms",
                    "duration_ms": 15_000,
                    "actions": [{"at_ms": 10_000, "type": "checkpoint", "id": "boot"}],
                },
            )
    else:
        replay_path = replay_path.resolve()
    replay = read_replay(replay_path, tuple(layout["stage"]))

    out_dir = (
        output
        or game.work
        / "reference"
        / (datetime.now(UTC).strftime("%Y%m%dT%H%M%S") + "-" + uuid.uuid4().hex[:8])
    ).resolve()
    if not out_dir.is_relative_to(game.work / "reference"):
        raise ValueError(
            "output must be inside the selected source workspace's reference directory"
        )
    out_dir.mkdir(parents=True, exist_ok=False)
    shutil.copyfile(replay_path, out_dir / "replay.json")
    write_json(out_dir / "layout.json", layout)
    if experiment_source is not None:
        (out_dir / "experiment.lingo").write_text(experiment_source, encoding="ascii")

    guest_script = game.root / "tools/reference/windows-vm/guest_runner.py"
    snap_result = restore_warm_snapshot(vm, snapshot or DEFAULT_SNAPSHOT)

    source_hashes = {
        path.relative_to(source_dir).as_posix(): digest(path)
        for path in sorted(source_dir.rglob("*"))
        if path.is_file()
    }
    metadata = {
        "schema_version": SCHEMA,
        "kind": (
            "compatibility-reference-capture"
            if layout.get("compatibility")
            else "original-reference-capture"
        ),
        "original_game_unmodified": not bool(layout.get("compatibility")),
        "run_id": out_dir.name,
        "created_utc": datetime.now(UTC).isoformat(),
        "runner": {
            "name": "lima-windows",
            "vm": vm,
            "verified": True,
            "snapshot": snap_result,
            "script_sha256": digest(guest_script),
            "display": {"width": layout["stage"][0], "height": layout["stage"][1], "depth": 32},
        },
        "source": {"iso_sha256": digest(iso_file), "files": source_hashes},
        "game": game.slug,
        "declared_director_version": game.data["port"]["director_version"],
        "layout": layout,
        "replay": {"id": replay["id"], "sha256": digest(replay_path)},
        "limitations": [
            "Native 64-bit Windows WOW64 runtime; 16-bit Win16 requires Wine or a 32-bit VM.",
            "Input uses host monotonic time; semantic movie/frame synchronization is unobserved.",
            "Cooked data-only ISOs do not carry physical CD audio-track subchannels.",
        ],
    }
    write_json(out_dir / "provenance.json", metadata)

    guest_job = f"C:/Director64/jobs/{out_dir.name}"
    prep = _lima_powershell(
        vm,
        f"New-Item -Path '{guest_job}/source' -ItemType Directory -Force | Out-Null",
    )
    if prep.returncode != 0:
        raise RuntimeError(f"failed creating guest job dir: {prep.stderr}")

    # Copy job files + extracted source + latest guest_runner.py into the VM.
    for local_file, remote_dest in (
        (guest_script, "C:/Director64/guest_runner.py"),
        (out_dir / "layout.json", f"{guest_job}/layout.json"),
        (out_dir / "replay.json", f"{guest_job}/replay.json"),
    ):
        subprocess.run(
            ["limactl", "copy", str(local_file), f"{vm}:{remote_dest}"],
            check=True,
        )
    if experiment_source is not None:
        subprocess.run(
            [
                "limactl",
                "copy",
                str(out_dir / "experiment.lingo"),
                f"{vm}:{guest_job}/experiment.lingo",
            ],
            check=True,
        )
    # Stream extracted source as an uncompressed tar archive to Windows bsdtar
    # (10-20x faster than file-by-file SFTP copy for multi-thousand-file discs).
    tar_src = subprocess.Popen(
        ["tar", "-cf", "-", "-C", str(source_dir), "."],
        stdout=subprocess.PIPE,
    )
    tar_dst = subprocess.Popen(
        ["limactl", "shell", vm, "--", "tar.exe", "-xf", "-", "-C", f"{guest_job}/source"],
        stdin=tar_src.stdout,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    assert tar_src.stdout is not None
    tar_src.stdout.close()
    _, tar_err = tar_dst.communicate(timeout=300)
    src_rc = tar_src.wait(timeout=30)
    if tar_dst.returncode != 0 or src_rc != 0:
        # Fallback to limactl copy if bsdtar fails on unusual paths.
        subprocess.run(
            ["limactl", "copy", "-r", f"{source_dir}/.", f"{vm}:{guest_job}/source"],
            check=True,
        )
        (out_dir / "tar-fallback.log").write_bytes(tar_err or b"")
    if layout.get("optical_drive"):
        subprocess.run(
            ["limactl", "copy", str(iso_file), f"{vm}:{guest_job}/original.iso"],
            check=True,
        )

    # Trigger execution inside interactive Session 1 via the loopback daemon.
    trigger = _lima_powershell(
        vm,
        f"$body = @{{ job_dir = '{guest_job}' }} | ConvertTo-Json; "
        f"Invoke-RestMethod -Method Post -Uri 'http://127.0.0.1:{GUEST_RUNNER_PORT}/run' "
        f"-ContentType 'application/json' -Body $body | ConvertTo-Json",
        timeout=replay["duration_ms"] / 1000.0 + 420.0,
    )
    (out_dir / "vm.log").write_text(trigger.stdout + trigger.stderr, encoding="utf-8")

    # Pull back resulting artifacts into out_dir.
    for artifact in (
        "capture.json",
        "original.mkv",
        "original.wav",
        "media.json",
        "compatibility.json",
        "experiment-result.txt",
    ):
        subprocess.run(
            ["limactl", "copy", f"{vm}:{guest_job}/{artifact}", str(out_dir / artifact)],
            capture_output=True,
            check=False,
        )
    # Pull back checkpoint PNGs listed in capture.json.
    if (out_dir / "capture.json").is_file():
        cap = json.loads((out_dir / "capture.json").read_text(encoding="utf-8"))
        for cp in cap.get("checkpoints", []):
            name = cp.get("path")
            if name and re.fullmatch(r"[A-Za-z0-9_.-]+\.png", name):
                subprocess.run(
                    ["limactl", "copy", f"{vm}:{guest_job}/{name}", str(out_dir / name)],
                    capture_output=True,
                    check=False,
                )
    else:
        write_json(
            out_dir / "capture.json",
            {
                "schema_version": SCHEMA,
                "capture_complete": False,
                "runner_verified": False,
                "semantic_assertions": [],
                "error": f"Lima Windows runner failed (rc={trigger.returncode}); inspect vm.log",
            },
        )
    print(out_dir / "capture.json")
    cap = json.loads((out_dir / "capture.json").read_text(encoding="utf-8"))
    if experiment and cap.get("capture_complete"):
        from .reference import compare_experiment

        return compare_experiment(game, experiment, out_dir)
    return 0 if cap.get("capture_complete") else 1
