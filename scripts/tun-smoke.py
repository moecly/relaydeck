#!/usr/bin/env python3
"""Validate real mihomo TUN creation/removal inside a throwaway network namespace."""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

from smoke_auth import ensure_session


def find_mihomo(explicit: str | None) -> str:
    if explicit:
        return explicit
    for candidate in sorted(Path("/nix/store").glob("*-mihomo-*/bin/mihomo"), reverse=True):
        if candidate.is_file():
            return str(candidate)
    if shutil.which("mihomo"):
        return shutil.which("mihomo") or ""
    raise RuntimeError("mihomo not found; pass --mihomo")


def wait_http(url: str, timeout: float = 20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=1) as response:
                response.read()
                return
        except Exception:
            time.sleep(0.1)
    raise RuntimeError(f"timed out waiting for {url}")


def wait_socket(path: Path, timeout: float = 10.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.exists():
            return
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for {path}")


def api(url: str, token: str, method: str = "GET", body=None):
    payload = None
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        payload = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=payload, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return json.loads(response.read())
    except urllib.error.HTTPError as error:
        detail = error.read().decode(errors="replace")
        raise RuntimeError(f"{method} {url} -> HTTP {error.code}: {detail}") from error


def create_local_profile(port: int, token: str, content: str) -> dict:
    profile = api(
        f"http://127.0.0.1:{port}/api/v1/profiles",
        token,
        "POST",
        {
            "name": "tun-smoke",
            "kind": "local",
            "content": content,
        },
    )
    api(
        f"http://127.0.0.1:{port}/api/v1/profiles/{profile['id']}/select",
        token,
        "POST",
        {},
    )
    return profile


def link_exists(device: str) -> bool:
    return (
        subprocess.run(
            ["ip", "link", "show", device],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        ).returncode
        == 0
    )


def proc_interface_exists(device: str) -> bool:
    for line in Path("/proc/net/dev").read_text().splitlines()[2:]:
        name, _, _ = line.partition(":")
        if name.strip() == device:
            return True
    return False


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--daemon", default="target/debug/relaydeck")
    parser.add_argument("--helper", default="target/debug/relaydeck-helper")
    parser.add_argument("--mihomo", default=None)
    parser.add_argument("--port", type=int, default=6170)
    parser.add_argument("--keep-home", action="store_true")
    args = parser.parse_args()

    subprocess.run(["ip", "link", "set", "lo", "up"], check=True)
    home = Path(tempfile.mkdtemp(prefix="relaydeck-tun-smoke-"))
    daemon_log = open(home / "daemon.log", "wb")
    helper_log = open(home / "helper.log", "wb")
    helper = None
    daemon = None
    checks = []
    try:
        helper_socket = home / ".run/relaydeck-helper/helper.sock"
        helper = subprocess.Popen(
            [args.helper, "--socket", str(helper_socket)],
            stdout=helper_log,
            stderr=helper_log,
        )
        wait_socket(helper_socket)

        daemon = subprocess.Popen(
            [args.daemon, "--home", str(home), "daemon"],
            stdout=daemon_log,
            stderr=daemon_log,
        )
        wait_http(f"http://127.0.0.1:{args.port}/healthz")
        token = ensure_session(args.port, "tun smoke")
        config_url = f"http://127.0.0.1:{args.port}/api/v1/config"
        config = api(config_url, token)
        config["core"].update(
            {
                "kind": "mihomo",
                "binary": find_mihomo(args.mihomo),
                "api_port": 29090,
                "auto_start": False,
            }
        )
        config["network"]["mixed_port"] = 27890
        api(config_url, token, "PUT", config)
        profile = create_local_profile(
            args.port,
            token,
            """mixed-port: 7890
allow-lan: false
mode: rule
log-level: info
proxies: []
proxy-groups:
  - name: PROXY
    type: select
    proxies:
      - DIRECT
rules:
  - MATCH,DIRECT
""",
        )
        checks.append(
            (
                "profile-selected",
                api(config_url, token)["active_profile"] == profile["id"],
            )
        )
        helper_status = api(
            f"http://127.0.0.1:{args.port}/api/v1/helper",
            token,
        )
        checks.append(("helper-available", helper_status["available"] is True))

        tun_config = {
            "enabled": True,
            "device": "relaydeck-tun0",
            "stack": "system",
            "auto_route": True,
            "strict_route": False,
            "dns_hijack": True,
        }
        tun = api(
            f"http://127.0.0.1:{args.port}/api/v1/tun",
            token,
            "PUT",
            {"enabled": True, "config": tun_config},
        )
        checks.append(("tun-enabled-state", tun["enabled"] is True))
        core = api(f"http://127.0.0.1:{args.port}/api/v1/core/status", token)
        checks.append(("core-running", core["state"] == "running"))
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not link_exists("relaydeck-tun0"):
            time.sleep(0.1)
        checks.append(("tun-created", link_exists("relaydeck-tun0")))
        checks.append(
            ("tun-proc-visible", proc_interface_exists("relaydeck-tun0"))
        )

        tun = api(
            f"http://127.0.0.1:{args.port}/api/v1/tun",
            token,
            "PUT",
            {"enabled": False, "config": None},
        )
        checks.append(("tun-disabled-state", tun["enabled"] is False))
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and link_exists("relaydeck-tun0"):
            time.sleep(0.1)
        checks.append(("tun-removed", not link_exists("relaydeck-tun0")))
        checks.append(
            (
                "tun-proc-removed",
                not proc_interface_exists("relaydeck-tun0"),
            )
        )

        stopped = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/stop",
            token,
            "POST",
            {},
        )
        checks.append(("core-stopped", stopped["state"] == "stopped"))

        tun = api(
            f"http://127.0.0.1:{args.port}/api/v1/tun",
            token,
            "PUT",
            {"enabled": True, "config": tun_config},
        )
        checks.append(("tun-reenabled-state", tun["enabled"] is True))
        core = api(f"http://127.0.0.1:{args.port}/api/v1/core/status", token)
        checks.append(("core-restarted-by-tun", core["state"] == "running"))
        stopped = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/stop",
            token,
            "POST",
            {},
        )
        checks.append(("core-stopped-again", stopped["state"] == "stopped"))
        tun = api(
            f"http://127.0.0.1:{args.port}/api/v1/tun",
            token,
            "PUT",
            {"enabled": False, "config": None},
        )
        checks.append(("tun-disabled-without-core", tun["enabled"] is False))
        core = api(f"http://127.0.0.1:{args.port}/api/v1/core/status", token)
        checks.append(("core-stays-stopped", core["state"] == "stopped"))

        for name, ok in checks:
            print(f"{name}={'ok' if ok else 'FAIL'}")
        failed = [name for name, ok in checks if not ok]
        if failed:
            print(daemon_log.name, file=sys.stderr)
            print(helper_log.name, file=sys.stderr)
            raise SystemExit(f"failed checks: {', '.join(failed)}")
    finally:
        if daemon:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
        if helper:
            helper.terminate()
            try:
                helper.wait(timeout=5)
            except subprocess.TimeoutExpired:
                helper.kill()
        daemon_log.close()
        helper_log.close()
        if args.keep_home:
            print(f"home={home}")
        else:
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"tun smoke failed: {error}", file=sys.stderr)
        raise
