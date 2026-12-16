#!/usr/bin/env python3
"""Exercise real GNOME/KDE system proxy commands inside a private D-Bus session."""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def call(socket_path: Path, request: dict) -> dict:
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as stream:
        stream.settimeout(10)
        stream.connect(str(socket_path))
        stream.sendall(json.dumps(request).encode() + b"\n")
        data = b""
        while b"\n" not in data:
            chunk = stream.recv(65536)
            if not chunk:
                raise RuntimeError("helper closed without a response")
            data += chunk
    return json.loads(data.split(b"\n", 1)[0])


def wait_socket(path: Path, timeout: float = 10.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if path.exists():
            return
        time.sleep(0.05)
    raise RuntimeError(f"timed out waiting for {path}")


def find_gsettings(explicit: str | None) -> Path:
    if explicit:
        return Path(explicit)
    if found := shutil.which("gsettings"):
        return Path(found)
    candidates = sorted(Path("/nix/store").glob("*-glib-*-bin/bin/gsettings"), reverse=True)
    if candidates:
        return candidates[0]
    raise RuntimeError("gsettings not found; pass --gsettings")


def find_schema_dir() -> Path:
    schema_dir = next(
        (
            path
            for path in Path("/nix/store").glob(
                "*-gsettings-desktop-schemas-*/share/gsettings-schemas/*/glib-2.0/schemas"
            )
            if (path / "org.gnome.system.proxy.gschema.xml").is_file()
        ),
        None,
    )
    if schema_dir is None:
        raise RuntimeError("org.gnome.system.proxy schema not found")
    return schema_dir


def gsettings_get(gsettings: Path, schema_dir: Path, env: dict, schema: str, key: str) -> str:
    result = subprocess.run(
        [str(gsettings), "get", schema, key],
        env={**env, "GSETTINGS_SCHEMA_DIR": str(schema_dir)},
        check=True,
        text=True,
        capture_output=True,
    )
    return result.stdout.strip()


def session_env(home: Path) -> dict:
    runtime = home / "runtime"
    runtime.mkdir(mode=0o700, exist_ok=True)
    env = os.environ.copy()
    env.update(
        {
            "HOME": str(home),
            "XDG_CONFIG_HOME": str(home / ".config"),
            "XDG_CACHE_HOME": str(home / ".cache"),
            "XDG_DATA_HOME": str(home / ".local/share"),
            "XDG_RUNTIME_DIR": str(runtime),
        }
    )
    return env


def run_smoke(args, home: Path):
    gsettings = find_gsettings(args.gsettings)
    schema_dir = find_schema_dir()
    runtime = home / "runtime"
    runtime.mkdir(mode=0o700, exist_ok=True)
    socket_path = runtime / "relaydeck-helper" / "helper.sock"
    env = session_env(home)
    env.update(
        {
            "PATH": f"{gsettings.parent}{os.pathsep}{env.get('PATH', '')}",
            "GSETTINGS_SCHEMA_DIR": str(schema_dir),
            "XDG_CURRENT_DESKTOP": "niri",
            "XDG_SESSION_DESKTOP": "niri",
            "DESKTOP_SESSION": "niri",
        }
    )
    for key in ("KDE_FULL_SESSION", "GNOME_DESKTOP_SESSION_ID"):
        env.pop(key, None)
    log = open(home / "helper.log", "wb")
    helper = subprocess.Popen(
        [args.helper, "--socket", str(socket_path)],
        env=env,
        stdout=log,
        stderr=log,
    )
    checks = []
    try:
        wait_socket(socket_path)
        auto = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": True,
                "config": {
                    "backend": "auto",
                    "http_proxy": "http://127.0.0.1:7890",
                    "https_proxy": "http://127.0.0.1:7891",
                    "bypass": ["localhost", "*.example.com"],
                },
            },
        )
        auto_mode = gsettings_get(
            gsettings, schema_dir, env, "org.gnome.system.proxy", "mode"
        )
        checks.append(
            (
                "auto-niri-gnome",
                auto.get("ok") is True
                and "GNOME" in auto.get("message", "")
                and auto_mode == "'manual'",
            )
        )
        auto_disabled = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": False,
                "config": {"backend": "auto"},
            },
        )
        checks.append(
            (
                "auto-niri-disable",
                auto_disabled.get("ok") is True
                and gsettings_get(
                    gsettings, schema_dir, env, "org.gnome.system.proxy", "mode"
                )
                == "'none'",
            )
        )

        gnome = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": True,
                "config": {
                    "backend": "gnome",
                    "http_proxy": "http://127.0.0.1:7890",
                    "https_proxy": "http://127.0.0.1:7891",
                    "bypass": ["localhost", "*.example.com"],
                },
            },
        )
        values = {
            "mode": gsettings_get(
                gsettings, schema_dir, env, "org.gnome.system.proxy", "mode"
            ),
            "http-host": gsettings_get(
                gsettings, schema_dir, env, "org.gnome.system.proxy.http", "host"
            ),
            "http-port": gsettings_get(
                gsettings, schema_dir, env, "org.gnome.system.proxy.http", "port"
            ),
            "ignore-hosts": gsettings_get(
                gsettings, schema_dir, env, "org.gnome.system.proxy", "ignore-hosts"
            ),
        }
        checks.append(("gnome-enable", gnome.get("ok") is True))
        checks.append(("gnome-mode", values["mode"] == "'manual'"))
        checks.append(("gnome-http-host", values["http-host"] == "'127.0.0.1'"))
        checks.append(("gnome-http-port", values["http-port"] == "7890"))
        checks.append(
            (
                "gnome-ignore-hosts",
                values["ignore-hosts"] == "['localhost', '*.example.com']",
            )
        )
        if not all(
            ok
            for name, ok in checks
            if name.startswith("gnome-") and name != "gnome-enable"
        ):
            print(f"gnome values={values}", file=sys.stderr)
            dconf = shutil.which("dconf")
            if dconf:
                subprocess.run([dconf, "dump", "/"], env=env)

        disabled = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": False,
                "config": {"backend": "gnome"},
            },
        )
        checks.append(
            (
                "gnome-disable",
                disabled.get("ok") is True
                and gsettings_get(
                    gsettings, schema_dir, env, "org.gnome.system.proxy", "mode"
                )
                == "'none'",
            )
        )

        kde = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": True,
                "config": {
                    "backend": "kde",
                    "http_proxy": "http://127.0.0.1:7890",
                    "https_proxy": "http://127.0.0.1:7891",
                    "bypass": ["localhost", "*.example.com"],
                },
            },
        )
        kioslaverc = (home / ".config/kioslaverc").read_text()
        expected_no_proxy = "NoProxyFor=" + ",".join(["localhost", "*.example.com"])
        checks.append(("kde-enable", kde.get("ok") is True))
        checks.append(("kde-proxy-type", "ProxyType=1" in kioslaverc))
        checks.append(("kde-http-proxy", "httpProxy=http://127.0.0.1:7890" in kioslaverc))
        checks.append(("kde-no-proxy", expected_no_proxy in kioslaverc))

        kde_disabled = call(
            socket_path,
            {
                "operation": "system_proxy",
                "enabled": False,
                "config": {"backend": "kde"},
            },
        )
        checks.append(
            (
                "kde-disable",
                kde_disabled.get("ok") is True
                and "ProxyType=0" in (home / ".config/kioslaverc").read_text(),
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


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--helper", default="target/debug/relaydeck-helper")
    parser.add_argument("--gsettings", default=None)
    parser.add_argument("--home", default=None, help=argparse.SUPPRESS)
    parser.add_argument("--session-child", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--keep-home", action="store_true")
    args = parser.parse_args()

    home = (
        Path(args.home).resolve()
        if args.home
        else Path(tempfile.mkdtemp(prefix="relaydeck-proxy-smoke-"))
    )
    if not args.session_child:
        dbus_run_session = shutil.which("dbus-run-session")
        if not dbus_run_session:
            raise SystemExit("dbus-run-session not found")
        command = [
            dbus_run_session,
            "--",
            sys.executable,
            str(Path(__file__).resolve()),
            "--helper",
            args.helper,
            "--home",
            str(home),
            "--session-child",
        ]
        if args.gsettings:
            command.extend(["--gsettings", args.gsettings])
        env = session_env(home)
        env.pop("DBUS_SESSION_BUS_ADDRESS", None)
        result = subprocess.run(command, env=env)
        if args.keep_home:
            print(f"home={home}")
        else:
            shutil.rmtree(home, ignore_errors=True)
        raise SystemExit(result.returncode)

    try:
        run_smoke(args, home)
    finally:
        if not args.session_child:
            if args.keep_home:
                print(f"home={home}")
            else:
                shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"system proxy smoke failed: {error}", file=sys.stderr)
        raise
