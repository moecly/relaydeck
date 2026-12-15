#!/usr/bin/env python3
"""Verify rendered configs against a real mihomo binary and fake daemon home."""

import argparse
import json
import os
import signal
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from smoke_auth import ensure_session


def find_mihomo(explicit: str | None) -> str:
    if explicit:
        return explicit
    candidates = sorted(Path("/nix/store").glob("*-mihomo-*/bin/mihomo"), reverse=True)
    for candidate in candidates:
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


def api(url: str, token: str, method: str = "GET", body=None):
    payload = None
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        payload = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(url, data=payload, method=method, headers=headers)
    with urllib.request.urlopen(request, timeout=10) as response:
        return json.loads(response.read())


def create_local_profile(port: int, token: str, content: str) -> dict:
    profile = api(
        f"http://127.0.0.1:{port}/api/v1/profiles",
        token,
        "POST",
        {
            "name": "core-smoke",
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


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--daemon", default="target/debug/relaydeck")
    parser.add_argument("--mihomo", default=None)
    parser.add_argument("--port", type=int, default=6170)
    parser.add_argument("--keep-home", action="store_true")
    args = parser.parse_args()

    home = Path(tempfile.mkdtemp(prefix="relaydeck-core-smoke-"))
    if args.port != 6170:
        config_path = home / ".config/relaydeck/config.yaml"
        config_path.parent.mkdir(parents=True, exist_ok=True)
        config_path.write_text(f"web:\n  port: {args.port}\n")
    daemon_log = open(home / "daemon.log", "wb")
    daemon = None
    checks = []
    try:
        daemon = subprocess.Popen(
            [args.daemon, "--home", str(home), "daemon"],
            stdout=daemon_log,
            stderr=daemon_log,
        )
        wait_http(f"http://127.0.0.1:{args.port}/healthz")
        token = ensure_session(args.port, "core smoke")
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
        config["dns"]["enabled"] = True
        config["dns"]["listen"] = "127.0.0.1:11053"
        updated = api(config_url, token, "PUT", config)
        config = updated["config"]
        checks.append(("config-mihomo", config["core"]["kind"] == "mihomo"))
        checks.append(("config-dns", config["dns"]["enabled"] is True))
        checks.append(
            (
                "profiles-empty-on-first-start",
                api(f"http://127.0.0.1:{args.port}/api/v1/profiles", token) == [],
            )
        )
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
  - DOMAIN-SUFFIX,google.com,DIRECT
  - MATCH,DIRECT
""",
        )
        selected_config = api(config_url, token)
        checks.append(
            (
                "profile-selected",
                selected_config["active_profile"] == profile["id"],
            )
        )

        core_start = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/start",
            token,
            "POST",
            {},
        )
        checks.append(("core-start", core_start["state"] == "running"))
        core_home = home / ".local/share/relaydeck/runtime/core-home"
        checks.append(("core-home", core_home.is_dir()))
        core_runtime = core_home / "config.yaml"
        checks.append(("runtime-config-in-core-home", core_runtime.is_file()))
        time.sleep(1)
        core_status = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/status",
            token,
        )
        checks.append(("core-alive", core_status["state"] == "running"))

        rendered = api(
            f"http://127.0.0.1:{args.port}/api/v1/config/render",
            token,
            "POST",
            {"profile_id": None, "include_content": True},
        )
        runtime = home / "runtime.yaml"
        runtime.write_text(rendered["yaml"])
        checks.append(
            (
                "dns-rendered",
                "dns:" in rendered["yaml"]
                and "listen: 127.0.0.1:11053" in rendered["yaml"],
            )
        )
        checks.append(
            (
                "profile-rules-preserved",
                "DOMAIN-SUFFIX,google.com,DIRECT" in rendered["yaml"],
            )
        )
        mihomo = find_mihomo(args.mihomo)
        test = subprocess.run(
            [mihomo, "-d", str(core_home), "-t", "-f", str(runtime)],
            text=True,
            capture_output=True,
            timeout=30,
        )
        checks.append(("mihomo-config-test", test.returncode == 0))
        if test.returncode != 0:
            print(test.stdout)
            print(test.stderr, file=sys.stderr)

        config = api(config_url, token)
        config["dns"]["listen"] = "127.0.0.1:11054"
        reload_result = api(config_url, token, "PUT", config)
        checks.append(
            (
                "config-hot-reload",
                "core.reload" in reload_result.get("applied", []),
            )
        )
        checks.append(
            (
                "runtime-config-updated",
                core_runtime.is_file()
                and "127.0.0.1:11054" in core_runtime.read_text(),
            )
        )

        tun = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/tun-permission",
            token,
        )
        checks.append(
            (
                "tun-permission",
                tun["binary"] == find_mihomo(args.mihomo)
                and tun["command"].startswith("sudo setcap cap_net_admin,cap_net_raw+ep "),
            )
        )
        core_update = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/update",
            token,
        )
        checks.append(
            (
                "core-update-status",
                core_update["managed"] is True and core_update["source"] == "external",
            )
        )

        core_reload = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/reload",
            token,
            "POST",
            {},
        )
        checks.append(("core-reload", core_reload["state"] == "running"))
        core_stop = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/stop",
            token,
            "POST",
            {},
        )
        checks.append(("core-stop", core_stop["state"] == "stopped"))

        core_restart = api(
            f"http://127.0.0.1:{args.port}/api/v1/core/start",
            token,
            "POST",
            {},
        )
        checks.append(("core-restart", core_restart["state"] == "running"))
        core_pid = core_restart.get("pid")
        if core_pid:
            daemon.terminate()
            try:
                daemon.wait(timeout=10)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()
            daemon = None
            time.sleep(0.5)
            child_alive = Path(f"/proc/{core_pid}").exists()
            checks.append(("sigterm-stops-core", not child_alive))
            if child_alive:
                try:
                    os.kill(core_pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
        else:
            checks.append(("sigterm-stops-core", False))

        for name, ok in checks:
            print(f"{name}={'ok' if ok else 'FAIL'}")
        failed = [name for name, ok in checks if not ok]
        if failed:
            raise SystemExit(f"failed checks: {', '.join(failed)}")
    finally:
        if daemon:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
        daemon_log.close()
        if env_keep_home(args):
            print(f"home={home}")
        else:
            shutil.rmtree(home, ignore_errors=True)


def env_keep_home(args) -> bool:
    return bool(getattr(args, "keep_home", False))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"core smoke failed: {error}", file=sys.stderr)
        raise
