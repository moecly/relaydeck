#!/usr/bin/env python3
"""Run the RelayDeck end-to-end smoke suites in a deterministic order."""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path


def wait_http(url: str, timeout: float = 20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=1) as response:
                response.read()
                return
        except Exception:
            time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for {url}")


def run(name: str, command: list[str], env: dict | None = None) -> bool:
    print(f"== {name} ==", flush=True)
    result = subprocess.run(command, env=env)
    print(f"{name}={'ok' if result.returncode == 0 else 'FAIL'}", flush=True)
    return result.returncode == 0


def cli_smoke(daemon: str, cli: str) -> bool:
    home = Path(tempfile.mkdtemp(prefix="relaydeck-e2e-cli-"))
    log = open(home / "daemon.log", "wb")
    process = subprocess.Popen(
        [daemon, "--home", str(home), "daemon", "--web-dist", "apps/web/dist"],
        stdout=log,
        stderr=log,
    )
    checks = []
    try:
        wait_http("http://127.0.0.1:6170/healthz")
        base = [cli, "--home", str(home)]
        token = subprocess.run(
            base + ["web", "token"], check=True, text=True, capture_output=True
        ).stdout
        token = next(line.split(": ", 1)[1] for line in token.splitlines() if line.startswith("Token:"))

        config = json.loads(
            subprocess.run(
                base + ["--json", "config", "get"], check=True, text=True, capture_output=True
            ).stdout
        )
        config["core"]["kind"] = "fake"
        config["core"]["auto_start"] = False
        request = urllib.request.Request(
            "http://127.0.0.1:6170/api/v1/config",
            data=json.dumps(config).encode(),
            method="PUT",
            headers={
                "Authorization": f"Bearer {token}",
                "Content-Type": "application/json",
            },
        )
        urllib.request.urlopen(request, timeout=10).read()

        profile_file = home / "e2e.yaml"
        profile_file.write_text("mixed-port: 7890\nproxies: []\nrules:\n- MATCH,DIRECT\n")
        created = json.loads(
            subprocess.run(
                base
                + ["--json", "profile", "create", "--name", "e2e", "--content-file", str(profile_file)],
                check=True,
                text=True,
                capture_output=True,
            ).stdout
        )
        subprocess.run(base + ["profile", "select", created["id"]], check=True, capture_output=True)
        rendered = subprocess.run(
            base + ["config", "render"], check=True, text=True, capture_output=True
        ).stdout
        checks.append(("config-render", "mixed-port" in rendered))
        checks.append(
            (
                "ping",
                subprocess.run(base + ["ping"], capture_output=True).returncode == 0,
            )
        )
        checks.append(
            (
                "status",
                subprocess.run(
                    base + ["--json", "status"], check=True, text=True, capture_output=True
                ).returncode
                == 0,
            )
        )
        checks.append(
            (
                "core",
                subprocess.run(base + ["core", "start"], check=True, capture_output=True).returncode
                == 0
                and subprocess.run(base + ["core", "status"], check=True, capture_output=True).returncode
                == 0
                and subprocess.run(base + ["core", "stop"], check=True, capture_output=True).returncode
                == 0,
            )
        )
        for name, ok in checks:
            print(f"cli-{name}={'ok' if ok else 'FAIL'}")
        return all(ok for _, ok in checks)
    except Exception as error:
        print(f"cli smoke failed: {error}", file=sys.stderr)
        return False
    finally:
        process.terminate()
        try:
            process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            process.kill()
        log.close()
        shutil.rmtree(home, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--daemon", default="target/debug/relaydeck")
    parser.add_argument("--cli", default="target/debug/relaydeck")
    parser.add_argument("--skip-cli", action="store_true")
    parser.add_argument("--skip-browser", action="store_true")
    parser.add_argument("--skip-helper", action="store_true")
    parser.add_argument("--skip-core", action="store_true")
    parser.add_argument("--skip-tun", action="store_true")
    parser.add_argument("--skip-proxy", action="store_true")
    parser.add_argument("--require-desktop", action="store_true")
    args = parser.parse_args()

    if not Path("apps/web/dist/index.html").is_file():
        raise SystemExit("apps/web/dist is missing; run npm --prefix apps/web run build")

    results = []
    if not args.skip_cli:
        results.append(("cli-daemon", cli_smoke(args.daemon, args.cli)))
    if not args.skip_browser:
        results.append(("browser", run("browser", ["python3", "scripts/browser-smoke.py"])))
    if not args.skip_helper:
        results.append(("helper", run("helper", ["python3", "scripts/linux-smoke.py"])))
    if not args.skip_core:
        results.append(("core", run("core", ["python3", "scripts/core-smoke.py"])))
    if not args.skip_tun:
        results.append(("tun", run("tun", ["unshare", "-Urn", "python3", "scripts/tun-smoke.py"])))
    if not args.skip_proxy:
        results.append(("proxy", run("proxy", ["python3", "scripts/system-proxy-smoke.py"])))

    desktop = Path("apps/relaydeck-desktop/src-tauri/target/release/relaydeck-desktop")
    desktop_ok = desktop.is_file() and os.access(desktop, os.X_OK)
    print(f"desktop-artifact={'ok' if desktop_ok else 'missing'}")
    if args.require_desktop:
        results.append(("desktop-artifact", desktop_ok))
    elif not desktop_ok:
        print("desktop artifact not built; run the packaging script for the release gate")

    failed = [name for name, ok in results if not ok]
    for name, ok in results:
        print(f"{name}={'ok' if ok else 'FAIL'}")
    if failed:
        raise SystemExit(f"e2e failed: {', '.join(failed)}")
    print(f"e2e passed: {len(results)} suites")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"e2e failed: {error}", file=sys.stderr)
        raise
