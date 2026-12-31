#!/usr/bin/env python3
"""Launch the closed Fabric backbone, three independent RDO twins, and their scripts.

Starts four real OS processes (`reticulumd` + three `r3akt-rdo-sidecar` nodes)
with fresh data directories, exchanges public keys once before startup, runs
the three twin scripts in parallel, prints a revision trace summary from the
three `changelog.jsonl` files, and tears down all processes cleanly on exit.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from typing import Any

from rdo_client import RdoClient, log_step

SCRIPT_DIR = Path(__file__).resolve().parent
ADAPTER_DIR = SCRIPT_DIR.parent
REPO_ROOT = ADAPTER_DIR.parent.parent
BACKBONE_TEMPLATE = ADAPTER_DIR / "config" / "backbone.toml"


def find_reticulumd(explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit).resolve()
        if not path.is_file():
            raise FileNotFoundError(f"--reticulumd path does not exist: {path}")
        return path
    env_bin = os.environ.get("RETICULUMD_BIN")
    if env_bin:
        path = Path(env_bin).resolve()
        if not path.is_file():
            raise FileNotFoundError(f"RETICULUMD_BIN does not exist: {path}")
        return path
    which = shutil.which("reticulumd")
    if which:
        return Path(which)
    for candidate in (
        REPO_ROOT.parent / "LXMF-rs" / "target" / "release" / "reticulumd",
        REPO_ROOT.parent / "LXMF-rs" / "target" / "debug" / "reticulumd",
    ):
        if candidate.is_file():
            return candidate
    raise FileNotFoundError(
        "could not locate reticulumd binary; pass --reticulumd, set RETICULUMD_BIN, "
        "put reticulumd on PATH, or build LXMF-rs"
    )


def find_sidecar(explicit: str | None) -> Path:
    if explicit:
        path = Path(explicit).resolve()
        if not path.is_file():
            raise FileNotFoundError(f"--sidecar path does not exist: {path}")
        return path
    env_bin = os.environ.get("SIDECAR_BIN")
    if env_bin:
        path = Path(env_bin).resolve()
        if not path.is_file():
            raise FileNotFoundError(f"SIDECAR_BIN does not exist: {path}")
        return path
    which = shutil.which("r3akt-rdo-sidecar")
    if which:
        return Path(which)
    candidates = [
        path
        for path in (
            REPO_ROOT / "target" / "release" / "r3akt-rdo-sidecar",
            REPO_ROOT / "target" / "debug" / "r3akt-rdo-sidecar",
        )
        if path.is_file()
    ]
    if candidates:
        return max(candidates, key=lambda p: p.stat().st_mtime)
    raise FileNotFoundError(
        "could not locate r3akt-rdo-sidecar binary; build it with "
        "`cargo +1.99.1 build -p r3akt-rdo-adapter --bin r3akt-rdo-sidecar` "
        "or pass --sidecar"
    )


def wait_for_tcp(host: str, port: int, proc: subprocess.Popen[bytes], log_path: Path, timeout: float) -> None:
    deadline = time.monotonic() + timeout
    while True:
        rc = proc.poll()
        if rc is not None:
            tail = log_tail(log_path)
            raise RuntimeError(f"reticulumd exited early with code {rc}\n{tail}")
        try:
            with socket.create_connection((host, port), timeout=0.5):
                return
        except OSError:
            pass
        if time.monotonic() >= deadline:
            tail = log_tail(log_path)
            raise TimeoutError(
                f"timed out after {timeout:.1f}s waiting for reticulumd at {host}:{port}\n{tail}"
            )
        time.sleep(0.1)


def wait_for_sidecar(
    client: RdoClient,
    proc: subprocess.Popen[Any],
    log_path: Path,
    timeout: float,
) -> None:
    deadline = time.monotonic() + timeout
    while True:
        rc = proc.poll()
        if rc is not None:
            raise RuntimeError(
                f"[{client.twin_name}] sidecar exited early with code {rc}\n{log_tail(log_path)}"
            )
        try:
            status, _ = client.healthz()
            if status == 200:
                return
        except OSError:
            pass
        if time.monotonic() >= deadline:
            raise TimeoutError(
                f"[{client.twin_name}] timed out after {timeout:.1f}s waiting for "
                f"object 'local-api' during step 'wait_for_healthz'\n{log_tail(log_path)}"
            )
        time.sleep(0.1)


def log_tail(path: Path, max_lines: int = 40) -> str:
    if not path.is_file():
        return "(no log file)"
    lines = path.read_text(encoding="utf-8", errors="replace").splitlines()
    return "\n".join(lines[-max_lines:])


def terminate_process(proc: subprocess.Popen[Any], label: str) -> None:
    if proc.poll() is not None:
        return
    try:
        proc.terminate()
    except ProcessLookupError:
        return
    try:
        proc.wait(timeout=5.0)
    except subprocess.TimeoutExpired:
        log_step("launcher", f"force-killing {label} (pid={proc.pid})")
        try:
            proc.kill()
        except ProcessLookupError:
            return
        proc.wait(timeout=5.0)


def write_backbone_config(
    path: Path,
    host: str,
    port: int,
    *,
    network_name: str | None = None,
    passphrase: str | None = None,
) -> None:
    template = BACKBONE_TEMPLATE.read_text(encoding="utf-8")
    updated = template.replace('host = "127.0.0.1"', f"host = {json.dumps(host)}")
    updated = updated.replace("port = 4242", f"port = {port}")
    if f"host = {json.dumps(host)}" not in updated or f"port = {port}" not in updated:
        raise RuntimeError(f"failed to substitute host/port in {BACKBONE_TEMPLATE}")
    if network_name is not None:
        updated += f"\nnetwork_name = {json.dumps(network_name)}\n"
    if passphrase is not None:
        updated += f"passphrase = {json.dumps(passphrase)}\n"
    if passphrase is not None:
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w", encoding="utf-8") as fh:
            fh.write(updated)
    else:
        path.write_text(updated, encoding="utf-8")


def write_twin_config(
    path: Path,
    *,
    name: str,
    data_dir: Path,
    listen: str,
    backbone: str,
    refresh_interval_secs: int,
    peers: list[dict[str, str]],
    network_name: str | None = None,
    passphrase_env: str | None = None,
) -> None:
    cfg: dict[str, Any] = {
        "name": name,
        "data_dir": str(data_dir),
        "listen": listen,
        "backbone": backbone,
        "refresh_interval_secs": refresh_interval_secs,
        "fetch_on_announce": True,
        "peers": peers,
    }
    if network_name is not None:
        cfg["network_name"] = network_name
    if passphrase_env is not None:
        cfg["network_passphrase_env"] = passphrase_env
    path.write_text(json.dumps(cfg, indent=2) + "\n", encoding="utf-8")


def short_rev(rev: str | None) -> str:
    return rev[:16] if rev else "-"


def print_changelog_summary(twins: list[dict[str, Any]]) -> None:
    print("\n=== Revision trace summary (from changelog.jsonl) ===", flush=True)
    for twin in twins:
        log_path = twin["data_dir"] / "changelog.jsonl"
        print(f"\n--- {twin['name']} ({log_path}) ---", flush=True)
        if not log_path.is_file():
            print("  (no changelog entries)", flush=True)
            continue
        for raw_line in log_path.read_text(encoding="utf-8").splitlines():
            if not raw_line.strip():
                continue
            entry = json.loads(raw_line)
            event = entry.get("event")
            if event == "announce_heard":
                continue
            obj_short = entry.get("object", "")[-16:]
            old_r = short_rev(entry.get("old_revision"))
            new_r = short_rev(entry.get("new_revision"))
            detail = entry.get("detail") or ""
            print(
                f"  {entry.get('time')}  {event:<17} obj=..{obj_short}  {old_r} -> {new_r}  {detail}",
                flush=True,
            )


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Start reticulumd + three R3AKT RDO twins + twin scenario scripts"
    )
    parser.add_argument("--work-dir", help="Fresh directory for daemon and twin data (default: temp dir)")
    parser.add_argument("--interval", type=float, default=15.0, help="Seconds between actions (default: 15)")
    parser.add_argument("--timeout", type=float, default=60.0, help="Wait timeout in seconds (default: 60)")
    parser.add_argument(
        "--refresh-interval-secs",
        type=int,
        default=30,
        help="Periodic refresh interval in seconds; 0 disables it (default: 30)",
    )
    parser.add_argument("--backbone-host", default="127.0.0.1", help="Backbone bind/connect host (default: 127.0.0.1)")
    parser.add_argument("--backbone-port", type=int, default=4242, help="Backbone TCP port (default: 4242)")
    parser.add_argument(
        "--network-name",
        help="Optional Reticulum IFAC network name shared by backbone and twins",
    )
    parser.add_argument(
        "--passphrase-env",
        help="Optional environment variable name holding the shared IFAC passphrase",
    )
    parser.add_argument("--forestry-listen", default="127.0.0.1:18491", help="Forestry local API listen address")
    parser.add_argument("--sar-listen", default="127.0.0.1:18492", help="Search & Rescue local API listen address")
    parser.add_argument("--ic-listen", default="127.0.0.1:18490", help="Incident Command local API listen address")
    parser.add_argument("--reticulumd", help="Path to reticulumd binary")
    parser.add_argument("--sidecar", help="Path to r3akt-rdo-sidecar binary")
    parser.add_argument(
        "--keep-alive",
        action="store_true",
        help="Keep reticulumd and the three twins running after scripts finish (until Ctrl-C)",
    )
    args = parser.parse_args()

    network_name: str | None = args.network_name
    if network_name is not None and not network_name.strip():
        raise RuntimeError("--network-name must not be empty")
    passphrase_env: str | None = args.passphrase_env
    passphrase_value: str | None = None
    if passphrase_env is not None:
        passphrase_env = passphrase_env.strip()
        if not passphrase_env:
            raise RuntimeError("--passphrase-env must not be empty")
        passphrase_value = os.environ.get(passphrase_env)
        if passphrase_value is None or not passphrase_value.strip():
            raise RuntimeError(
                f"environment variable '{passphrase_env}' specified by --passphrase-env is not set or empty"
            )
    ifac_enabled = network_name is not None or passphrase_value is not None

    reticulumd_bin = find_reticulumd(args.reticulumd)
    sidecar_bin = find_sidecar(args.sidecar)

    if args.work_dir:
        work_dir = Path(args.work_dir).resolve()
        if work_dir.exists() and any(work_dir.iterdir()):
            raise RuntimeError(
                f"--work-dir {work_dir} is not empty; RDO withdrawals are permanent so each run needs fresh data folders"
            )
        work_dir.mkdir(parents=True, exist_ok=True)
    else:
        work_dir = Path(tempfile.mkdtemp(prefix="r3akt-three-twins-"))

    backbone_addr = f"{args.backbone_host}:{args.backbone_port}"
    twins: list[dict[str, Any]] = [
        {
            "slug": "forestry",
            "name": "Forestry Department",
            "listen": args.forestry_listen,
            "script": SCRIPT_DIR / "twin_forestry.py",
        },
        {
            "slug": "sar",
            "name": "Search & Rescue",
            "listen": args.sar_listen,
            "script": SCRIPT_DIR / "twin_sar.py",
        },
        {
            "slug": "incident-command",
            "name": "Incident Command",
            "listen": args.ic_listen,
            "script": SCRIPT_DIR / "twin_incident_command.py",
        },
    ]
    for twin in twins:
        twin["data_dir"] = work_dir / twin["slug"]
        twin["config_path"] = work_dir / f"{twin['slug']}.json"
        twin["log_path"] = work_dir / f"{twin['slug']}.log"
        twin["data_dir"].mkdir(parents=True, exist_ok=True)

    # 1. Exchange public keys before starting the processes.
    for twin in twins:
        write_twin_config(
            twin["config_path"],
            name=twin["name"],
            data_dir=twin["data_dir"],
            listen=twin["listen"],
            backbone=backbone_addr,
            refresh_interval_secs=args.refresh_interval_secs,
            peers=[],
            network_name=network_name,
            passphrase_env=passphrase_env,
        )
        out = subprocess.check_output(
            [str(sidecar_bin), "--config", str(twin["config_path"]), "--show-public-key"],
            text=True,
        ).strip()
        if len(out) != 128:
            raise RuntimeError(f"unexpected public key length for {twin['name']}: {len(out)}")
        twin["public_key"] = out

    for twin in twins:
        peers = [
            {"name": other["name"], "public_key": other["public_key"]}
            for other in twins
            if other["slug"] != twin["slug"]
        ]
        write_twin_config(
            twin["config_path"],
            name=twin["name"],
            data_dir=twin["data_dir"],
            listen=twin["listen"],
            backbone=backbone_addr,
            refresh_interval_secs=args.refresh_interval_secs,
            peers=peers,
            network_name=network_name,
            passphrase_env=passphrase_env,
        )

    daemon_dir = work_dir / "reticulumd"
    daemon_dir.mkdir(parents=True, exist_ok=True)
    backbone_cfg = daemon_dir / "backbone.toml"
    backbone_log = daemon_dir / "reticulumd.log"
    write_backbone_config(
        backbone_cfg,
        args.backbone_host,
        args.backbone_port,
        network_name=network_name,
        passphrase=passphrase_value,
    )

    daemons: list[tuple[str, subprocess.Popen[Any]]] = []
    scripts: list[tuple[str, subprocess.Popen[Any]]] = []
    log_handles: list[Any] = []
    stop_requested = False

    def handle_signal(signum: int, _frame: Any) -> None:
        nonlocal stop_requested
        stop_requested = True
        log_step("launcher", f"received signal {signum}, shutting down...")

    signal.signal(signal.SIGINT, handle_signal)
    signal.signal(signal.SIGTERM, handle_signal)

    try:
        log_step("launcher", f"work_dir={work_dir}")
        log_step("launcher", f"reticulumd={reticulumd_bin}")
        log_step("launcher", f"sidecar={sidecar_bin}")

        # 2. Start reticulumd backbone.
        daemon_log_f = open(backbone_log, "wb")
        log_handles.append(daemon_log_f)
        daemon_proc = subprocess.Popen(
            [
                str(reticulumd_bin),
                "--config",
                str(backbone_cfg),
                "--db",
                str(daemon_dir / "reticulum.db"),
                "--identity",
                str(daemon_dir / "identity"),
                "--rpc-unix",
                str(daemon_dir / "rpc.sock"),
                "--strict-interface-startup",
            ],
            stdout=daemon_log_f,
            stderr=subprocess.STDOUT,
        )
        daemons.append(("reticulumd", daemon_proc))
        wait_for_tcp(args.backbone_host, args.backbone_port, daemon_proc, backbone_log, args.timeout)
        log_step("launcher", f"backbone listening on {backbone_addr}")

        # 3. Start the three independent sidecar processes.
        for twin in twins:
            lf = open(twin["log_path"], "wb")
            log_handles.append(lf)
            proc = subprocess.Popen(
                [str(sidecar_bin), "--config", str(twin["config_path"])],
                stdout=lf,
                stderr=subprocess.STDOUT,
            )
            daemons.append((twin["name"], proc))
            twin["proc"] = proc

        for twin in twins:
            client = RdoClient(f"http://{twin['listen']}", twin["name"], request_timeout=5.0)
            wait_for_sidecar(client, twin["proc"], twin["log_path"], args.timeout)

        # Print connection details for watching / Studio.
        ifac_label = "enabled" if ifac_enabled else "disabled"
        print("\n=== Three-twin network ready ===", flush=True)
        print(
            f"  Backbone:  {backbone_addr} (ifac={ifac_label}, refresh_interval_secs={args.refresh_interval_secs})",
            flush=True,
        )
        for twin in twins:
            print(
                f"  {twin['name']:<20} api=http://{twin['listen']}  "
                f"key={twin['public_key'][:16]}..  "
                f"changelog={twin['data_dir'] / 'changelog.jsonl'}",
                flush=True,
            )
        print(
            f"  Studio:    dafrion-studio --rdo-snapshot http://{args.ic_listen}\n",
            flush=True,
        )

        # 4. Run the three twin scripts in parallel.
        for twin in twins:
            proc = subprocess.Popen(
                [
                    sys.executable,
                    str(twin["script"]),
                    "--api",
                    f"http://{twin['listen']}",
                    "--interval",
                    str(args.interval),
                    "--timeout",
                    str(args.timeout),
                ]
            )
            scripts.append((twin["name"], proc))

        exit_codes: dict[str, int] = {}
        while len(exit_codes) < len(scripts):
            if stop_requested:
                break
            for name, proc in scripts:
                if name in exit_codes:
                    continue
                rc = proc.poll()
                if rc is not None:
                    exit_codes[name] = rc
                    log_step("launcher", f"script '{name}' exited with code {rc}")
            if len(exit_codes) < len(scripts):
                time.sleep(0.2)

        print_changelog_summary(twins)

        failed = {name: rc for name, rc in exit_codes.items() if rc != 0}
        if stop_requested:
            return 130
        if failed:
            log_step("launcher", f"scenario failed: {failed}")
            return 1

        log_step("launcher", "all three twin scripts completed successfully")
        if args.keep_alive:
            log_step("launcher", "keeping processes alive (--keep-alive); press Ctrl-C to stop")
            while not stop_requested:
                time.sleep(0.5)
        return 0
    finally:
        for name, proc in reversed(scripts):
            terminate_process(proc, f"script {name}")
        for name, proc in reversed(daemons):
            terminate_process(proc, name)
        for fh in log_handles:
            try:
                fh.close()
            except OSError:
                pass


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Exception as exc:  # noqa: BLE001
        log_step("launcher", f"ERROR: {exc}")
        sys.exit(1)
