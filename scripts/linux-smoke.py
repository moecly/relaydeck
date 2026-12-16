#!/usr/bin/env python3
"""Exercise the unprivileged Linux helper with deterministic fake commands."""

import argparse
import json
import os
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path


class HelperError(RuntimeError):
    pass


def call(socket_path: Path, request: dict) -> dict:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        stream.settimeout(10)
        stream.connect(str(socket_path))
        stream.sendall(json.dumps(request).encode() + b"\n")
        data = b""
        while b"\n" not in data:
            chunk = stream.recv(65536)
            if not chunk:
                raise HelperError("helper closed without a response")
            data += chunk
    return json.loads(data.split(b"\n", 1)[0])


def wait_socket(path: Path, timeout: float = 10.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.exists():
            return
        time.sleep(0.05)
    raise HelperError(f"timed out waiting for {path}")


FAKE_COMMAND = """#!/usr/bin/env bash
printf '%s\\n' "$(basename "$0") $*" >> "$RELAYDECK_SMOKE_LOG"
exit 0
"""


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--helper", default="target/debug/relaydeck-helper")
    parser.add_argument("--keep-home", action="store_true")
    args = parser.parse_args()

    home = Path(tempfile.mkdtemp(prefix="relaydeck-helper-smoke-"))
    fakebin = home / "fakebin"
    socket_path = home / "runtime" / "relaydeck-helper" / "helper.sock"
    command_log = home / "commands.log"
    fakebin.mkdir()
    for name in ["systemctl", "gsettings", "kwriteconfig6", "qdbus6"]:
        path = fakebin / name
        path.write_text(FAKE_COMMAND)
        path.chmod(0o755)
    command_log.touch()

    log = open(home / "helper.log", "wb")
    env = os.environ.copy()
    env.update(
        {
            "HOME": str(home),
            "PATH": f"{fakebin}{os.pathsep}{env.get('PATH', '')}",
            "RELAYDECK_SMOKE_LOG": str(command_log),
            "XDG_CURRENT_DESKTOP": "niri",
            "XDG_SESSION_DESKTOP": "niri",
            "DESKTOP_SESSION": "niri",
        }
    )
    for key in ("KDE_FULL_SESSION", "GNOME_DESKTOP_SESSION_ID"):
        env.pop(key, None)
    helper = subprocess.Popen(
        [args.helper, "--socket", str(socket_path)],
        env=env,
        stdout=log,
        stderr=log,
    )
    checks = []
    try:
        wait_socket(socket_path)
        mode = stat.S_IMODE(socket_path.stat().st_mode)
        checks.append(("socket-mode-0600", mode == 0o600))

        status = call(socket_path, {"operation": "status"})
        checks.append(("helper-status", status.get("ok") is True))

        service = call(socket_path, {"operation": "service_status"})
        checks.append(("service-initially-absent", service.get("data", {}).get("installed") is False))

        install = call(
            socket_path,
            {
                "operation": "install_user_service",
                "binary": "/opt/Relay Deck/relaydeck",
                "home": str(home),
            },
        )
        unit = home / ".config/systemd/user/relaydeck.service"
        first_unit = unit.read_text() if unit.exists() else ""
        checks.append(("service-install", install.get("ok") is True and unit.exists()))
        checks.append(
            (
                "service-unit-quoted",
                'ExecStart="/opt/Relay Deck/relaydeck" --home ' in first_unit,
            )
        )
        install_again = call(
            socket_path,
            {
                "operation": "install_user_service",
                "binary": "/opt/Relay Deck/relaydeck",
                "home": str(home),
            },
        )
        checks.append(
            (
                "service-install-idempotent",
                install_again.get("ok") is True and unit.read_text() == first_unit,
            )
        )

        service = call(socket_path, {"operation": "service_status"})
        checks.append(("service-installed", service.get("data", {}).get("installed") is True))

        uninstall = call(socket_path, {"operation": "uninstall_user_service"})
        uninstall_again = call(socket_path, {"operation": "uninstall_user_service"})
        checks.append(
            (
                "service-uninstall-idempotent",
                uninstall.get("ok") is True
                and uninstall_again.get("ok") is True
                and not unit.exists(),
            )
        )

        tun = call(
            socket_path,
            {
                "operation": "tun",
                "enabled": True,
                "config": {"device": "relaydeck-smoke0"},
            },
        )
        checks.append(("tun-missing-device-rejected", tun.get("ok") is False))
        invalid_tun = call(
            socket_path,
            {
                "operation": "tun",
                "enabled": True,
                "config": {"device": "../escape"},
            },
        )
        checks.append(("tun-path-rejected", invalid_tun.get("ok") is False))

        auto_proxy = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": True,
                "config": {
                    "backend": "auto",
                    "http_proxy": "http://127.0.0.1:7890",
                    "https_proxy": "http://127.0.0.1:7890",
                },
            },
        )
        commands = command_log.read_text()
        checks.append(
            (
                "proxy-auto-falls-back-to-kde",
                auto_proxy.get("ok") is True
                and "gsettings list-schemas" in commands
                and "kwriteconfig6 --file kioslaverc --group Proxy Settings "
                "--key ProxyType 1" in commands,
            )
        )

        gnome_proxy = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": True,
                "config": {
                    "backend": "gnome",
                    "bypass": ["localhost", "*.example.com"],
                },
            },
        )
        commands = command_log.read_text()
        checks.append(
            (
                "gnome-proxy-commands",
                gnome_proxy.get("ok") is True
                and "gsettings set org.gnome.system.proxy ignore-hosts "
                "['localhost', '*.example.com']" in commands,
            )
        )

        kde_proxy = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": True,
                "config": {"backend": "kde"},
            },
        )
        commands = command_log.read_text()
        checks.append(
            (
                "kde-proxy-commands",
                kde_proxy.get("ok") is True
                and "kwriteconfig6 --file kioslaverc --group Proxy Settings "
                "--key ProxyType 1" in commands,
            )
        )

        for name, ok in checks:
            print(f"{name}={'ok' if ok else 'FAIL'}")
        failed = [name for name, ok in checks if not ok]
        if failed:
            raise SystemExit(f"failed checks: {', '.join(failed)}")
    finally:
        helper.terminate()
        try:
            helper.wait(timeout=5)
        except subprocess.TimeoutExpired:
            helper.kill()
        log.close()
        if not args.keep_home:
            shutil.rmtree(home, ignore_errors=True)
        else:
            print(f"home={home}")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"linux smoke failed: {error}", file=sys.stderr)
        raise
