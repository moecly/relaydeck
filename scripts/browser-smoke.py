#!/usr/bin/env python3
"""Drive the RelayDeck WebUI through Firefox Marionette.

The script starts an isolated daemon with the fake core, creates a password
session, opens the WebUI from `relaydeck web url`, and exercises the browser
paths without external Python packages.
"""

import argparse
import base64
import http.server
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from smoke_auth import DEFAULT_PASSWORD, ensure_session


class MarionetteError(RuntimeError):
    pass


class Marionette:
    def __init__(self, host: str, port: int, timeout: float = 20.0) -> None:
        deadline = time.monotonic() + timeout
        while True:
            try:
                self.sock = socket.create_connection((host, port), timeout=2)
                break
            except OSError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.2)
        self.sock.settimeout(30)
        self.buffer = b""
        self.next_id = 1
        self.greeting = self._read_packet()

    def _read_packet(self):
        while b":" not in self.buffer:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise MarionetteError("Marionette closed the connection")
            self.buffer += chunk
        length_bytes, self.buffer = self.buffer.split(b":", 1)
        length = int(length_bytes)
        while len(self.buffer) < length:
            chunk = self.sock.recv(65536)
            if not chunk:
                raise MarionetteError("Marionette closed the connection")
            self.buffer += chunk
        payload, self.buffer = self.buffer[:length], self.buffer[length:]
        return json.loads(payload)

    def send(self, name: str, params=None):
        message_id = self.next_id
        self.next_id += 1
        payload = json.dumps([0, message_id, name, params or {}], separators=(",", ":")).encode()
        self.sock.sendall(str(len(payload)).encode() + b":" + payload)
        while True:
            packet = self._read_packet()
            if packet[0] == 1 and packet[1] == message_id:
                if packet[2]:
                    raise MarionetteError(f"{name}: {packet[2]}")
                return packet[3]
            if packet[0] == 1 and packet[2]:
                raise MarionetteError(str(packet[2]))

    def new_session(self):
        return self.send(
            "WebDriver:NewSession",
            {"capabilities": {"alwaysMatch": {}, "firstMatch": [{}]}},
        )

    def navigate(self, url: str):
        return self.send("WebDriver:Navigate", {"url": url})

    def set_window_rect(self, width: int, height: int):
        return self.send(
            "WebDriver:SetWindowRect",
            {"width": width, "height": height, "x": 0, "y": 0},
        )

    def screenshot(self, path: Path):
        data = self.send("WebDriver:TakeScreenshot", {"full": False})
        if isinstance(data, dict):
            data = data.get("value", "")
        path.write_bytes(base64.b64decode(data))

    def script(self, source: str, args=None):
        result = self.send(
            "WebDriver:ExecuteScript",
            {"script": source, "args": args or []},
        )
        return result.get("value")

    def wait_script(self, source: str, args=None, timeout: float = 15.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            value = self.script(source, args)
            if value:
                return value
            time.sleep(0.15)
        raise MarionetteError(f"timed out waiting for script: {source[:120]}")

    def wait_text(self, text: str, timeout: float = 15.0):
        try:
            return self.wait_script(
                "return document.body && document.body.innerText.includes(arguments[0]);",
                [text],
                timeout,
            )
        except MarionetteError:
            body = self.script(
                "return document.body ? document.body.innerText.slice(0, 2000) : '';"
            )
            print(f"wait_text {text!r} timeout; body={body!r}", file=sys.stderr)
            raise

    def wait_text_absent(self, text: str, timeout: float = 15.0):
        self.wait_script(
            "return document.body && !document.body.innerText.includes(arguments[0]);",
            [text],
            timeout,
        )

    def click_text(self, text: str, exact: bool = False):
        return self.wait_script(
            """
            const wanted = arguments[0];
            const exact = arguments[1];
            const buttons = Array.from(document.querySelectorAll("button"));
            const button = buttons.find((candidate) => {
              const value = candidate.textContent.trim();
              return exact ? value === wanted : value.includes(wanted);
            });
            if (!button) return false;
            button.click();
            return true;
            """,
            [text, exact],
        )

    def click_dialog_button(self, text: str, exact: bool = True):
        return self.wait_script(
            """
            const wanted = arguments[0];
            const exact = arguments[1];
            const dialogs = Array.from(document.querySelectorAll("dialog[open]"))
              .reverse();
            for (const dialog of dialogs) {
              const button = Array.from(dialog.querySelectorAll("button"))
                .find((candidate) => {
                  const value = candidate.textContent.trim();
                  return exact ? value === wanted : value.includes(wanted);
                });
              if (button && !button.disabled) {
                button.click();
                return true;
              }
            }
            return false;
            """,
            [text, exact],
        )

    def wait_button_enabled(self, text: str, exact: bool = True, timeout: float = 15.0):
        try:
            return self.wait_script(
                """
                const wanted = arguments[0];
                const exact = arguments[1];
                const button = Array.from(document.querySelectorAll("button")).find((candidate) => {
                  const value = candidate.textContent.trim();
                  return exact ? value === wanted : value.includes(wanted);
                });
                return Boolean(button) && !button.disabled;
                """,
                [text, exact],
                timeout,
            )
        except MarionetteError:
            state = self.script(
                """
                return {
                  buttons: Array.from(document.querySelectorAll("button")).map((button) => ({
                    text: button.textContent.trim(),
                    disabled: button.disabled,
                  })),
                  inputs: Array.from(document.querySelectorAll("input")).map((input) => ({
                    id: input.id,
                    className: input.className,
                    type: input.type,
                    value: input.value,
                  })),
                };
                """
            )
            print(f"button debug: {json.dumps(state, ensure_ascii=False)}", file=sys.stderr)
            raise

    def set_value(self, selector: str, value: str):
        return self.wait_script(
            """
            const selector = arguments[0];
            const value = arguments[1];
            const element = document.querySelector(selector);
            if (!element) return false;
            const prototype =
              element.tagName === "TEXTAREA" ? HTMLTextAreaElement.prototype :
              element.tagName === "SELECT" ? HTMLSelectElement.prototype :
              HTMLInputElement.prototype;
            const setter = Object.getOwnPropertyDescriptor(prototype, "value").set;
            setter.call(element, value);
            element.dispatchEvent(new Event("input", { bubbles: true }));
            element.dispatchEvent(new Event("change", { bubbles: true }));
            return true;
            """,
            [selector, value],
        )

    def select_option(self, base_id: str, value: str):
        self.wait_script(
            "const trigger = document.getElementById(arguments[0]);"
            "if (!trigger) return false; trigger.click(); return true;",
            [base_id],
        )
        return self.wait_script(
            """
            const base = arguments[0];
            const wanted = arguments[1];
            const list = document.getElementById(`${base}-listbox`);
            if (!list) return false;
            const option = Array.from(list.querySelectorAll('[role="option"]'))
              .find((candidate) =>
                candidate.dataset.value === wanted ||
                candidate.textContent.trim().startsWith(wanted)
              );
            if (!option) return false;
            option.click();
            return true;
            """,
            [base_id, value],
        )

    def close(self):
        try:
            self.send("WebDriver:DeleteSession", {})
        except Exception:
            pass
        self.sock.close()


def run(command, **kwargs):
    return subprocess.run(command, check=True, text=True, **kwargs)


def wait_http(url: str, timeout: float = 20.0):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            with urllib.request.urlopen(url, timeout=1) as response:
                response.read()
                return
        except Exception:
            time.sleep(0.2)
    raise RuntimeError(f"timed out waiting for {url}")


def json_api(url: str, token: str, method: str = "GET", body=None):
    payload = None
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        payload = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    request = urllib.request.Request(
        url,
        data=payload,
        headers=headers,
        method=method,
    )
    with urllib.request.urlopen(request, timeout=5) as response:
        return json.loads(response.read())


def check_reduced_motion_css(web_dist: str) -> bool:
    assets = sorted((Path(web_dist) / "assets").glob("*.css"))
    if not assets:
        return False
    css = "\n".join(path.read_text(encoding="utf-8") for path in assets)
    css = re.sub(r"/\*.*?\*/", "", css, flags=re.S)
    compact = re.sub(r"\s+", "", css)
    match = re.search(r"@media\(prefers-reduced-motion:reduce\)\{", compact)
    if not match:
        return False
    depth = 1
    index = match.end()
    while index < len(compact) and depth > 0:
        if compact[index] == "{":
            depth += 1
        elif compact[index] == "}":
            depth -= 1
        index += 1
    if depth != 0:
        return False
    section = compact[match.end() : index - 1]
    return (
        "0.01ms" not in compact
        and re.search(r"transition:all\b", compact) is None
        and ".motion-view-in" in section
        and ".motion-dialog" in section
        and ".motion-pop-in" in section
        and ".theme-toggle" in section
        and ".appearance-toggle" in section
        and ".switch-thumb" in section
        and ".select-chevron" in section
        and (".live-dot:after" in section or ".live-dot::after" in section)
        and (
            ".dialog[open]:backdrop" in section
            or ".dialog[open]::backdrop" in section
        )
        and ("[data-motion=value-flash]" in section or '[data-motion="value-flash"]' in section)
        and "animation:none!important" in section
        and "transform:none!important" in section
        and "transition:none!important" in section
        and "transition-property:background-color,border-color,color,opacity!important"
        in section
        and (".12s" in section or "120ms" in section)
    )


def zero_letter_spacing(value) -> bool:
    return value in ("0", "0px", "normal")


class FakeController:
    """Small mihomo external-controller fixture for runtime WebUI checks."""

    def __init__(self) -> None:
        self.secret = "browser-smoke-secret"
        self.mode = "rule"
        self.selection = "node-a"
        self.delay_requests = []
        self.group_delay_requests = []
        self.connections = [
            {
                "id": "conn-1",
                "metadata": {
                    "network": "tcp",
                    "type": "HTTP",
                    "sourceIp": "127.0.0.1",
                    "destinationIp": "203.0.113.10",
                    "sourcePort": "50000",
                    "destinationPort": "443",
                    "host": "example.org",
                    "dnsMode": "normal",
                    "processPath": "",
                },
                "upload": 512,
                "download": 1024,
                "start": "2026-12-12T00:00:00Z",
                "chains": ["node-a"],
                "rule": "DOMAIN-SUFFIX",
                "rulePayload": "example.org",
            }
        ]
        controller = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def send_json(self, status: int, payload) -> None:
                body = json.dumps(payload).encode()
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def authorized(self) -> bool:
                return (
                    self.headers.get("Authorization")
                    == f"Bearer {controller.secret}"
                )

            def read_json(self):
                length = int(self.headers.get("Content-Length", "0"))
                return json.loads(self.rfile.read(length) or b"{}")

            def do_GET(self):
                if not self.authorized():
                    return self.send_json(401, {"message": "unauthorized"})
                path = urllib.parse.urlparse(self.path).path
                if path == "/version":
                    return self.send_json(200, {"version": "v1.19.0", "meta": True})
                if path == "/configs":
                    return self.send_json(200, {"mode": controller.mode})
                if path == "/proxies":
                    return self.send_json(
                        200,
                        {
                            "proxies": {
                                "Proxy": {
                                    "name": "Proxy",
                                    "type": "Selector",
                                    "now": controller.selection,
                                    "all": ["node-a", "node-b", "dead"],
                                },
                                "node-a": {
                                    "name": "node-a",
                                    "type": "Shadowsocks",
                                    "history": [{"time": "", "delay": 42}],
                                },
                                "node-b": {
                                    "name": "node-b",
                                    "type": "Shadowsocks",
                                    "history": [{"time": "", "delay": 88}],
                                },
                                "dead": {
                                    "name": "dead",
                                    "type": "Shadowsocks",
                                    "history": [],
                                },
                                "GLOBAL": {
                                    "name": "GLOBAL",
                                    "type": "Selector",
                                    "now": "Proxy",
                                    "all": ["Proxy", "DIRECT"],
                                },
                            }
                        },
                    )
                if path == "/connections":
                    return self.send_json(
                        200,
                        {
                            "downloadTotal": 1024,
                            "uploadTotal": 512,
                            "memory": 0,
                            "connections": controller.connections,
                        },
                    )
                if path == "/rules":
                    return self.send_json(
                        200,
                        {
                            "rules": [
                                {
                                    "type": "DomainSuffix",
                                    "payload": "example.org",
                                    "proxy": "Proxy",
                                },
                                {
                                    "type": "Match",
                                    "payload": "",
                                    "proxy": "DIRECT",
                                },
                            ]
                        },
                    )
                if path.startswith("/group/") and path.endswith("/delay"):
                    controller.group_delay_requests.append(path)
                    return self.send_json(
                        504, {"message": "get delay: all proxies timeout"}
                    )
                if path.startswith("/proxies/") and path.endswith("/delay"):
                    name = urllib.parse.unquote(
                        path[len("/proxies/") : -len("/delay")]
                    )
                    query = urllib.parse.parse_qs(
                        urllib.parse.urlparse(self.path).query
                    )
                    controller.delay_requests.append(
                        {
                            "name": name,
                            "url": (query.get("url") or [None])[0],
                            "timeout": (query.get("timeout") or [None])[0],
                        }
                    )
                    if name == "dead":
                        return self.send_json(
                            504, {"message": "get delay: all proxies timeout"}
                        )
                    delay = {"node-a": 111, "node-b": 222}.get(name)
                    if delay is None:
                        return self.send_json(404, {"message": "not found"})
                    return self.send_json(200, {"delay": delay})
                return self.send_json(404, {"message": "not found"})

            def do_PATCH(self):
                if not self.authorized():
                    return self.send_json(401, {"message": "unauthorized"})
                if urllib.parse.urlparse(self.path).path == "/configs":
                    controller.mode = self.read_json().get("mode", controller.mode)
                    return self.send_json(204, {})
                return self.send_json(404, {"message": "not found"})

            def do_PUT(self):
                if not self.authorized():
                    return self.send_json(401, {"message": "unauthorized"})
                path = urllib.parse.urlparse(self.path).path
                if path == "/proxies/Proxy":
                    controller.selection = self.read_json().get(
                        "name", controller.selection
                    )
                    return self.send_json(204, {})
                return self.send_json(404, {"message": "not found"})

            def do_DELETE(self):
                if not self.authorized():
                    return self.send_json(401, {"message": "unauthorized"})
                path = urllib.parse.urlparse(self.path).path
                if path == "/connections/conn-1":
                    controller.connections = [
                        connection
                        for connection in controller.connections
                        if connection["id"] != "conn-1"
                    ]
                    return self.send_json(204, {})
                if path == "/connections":
                    controller.connections = []
                    return self.send_json(204, {})
                return self.send_json(404, {"message": "not found"})

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self) -> None:
        self.thread.start()

    def stop(self) -> None:
        self.server.shutdown()
        self.server.server_close()


class FakeSubscription:
    """Small Clash subscription fixture for profile creation checks."""

    def __init__(self) -> None:
        self.body = (
            "proxies:\n"
            "  - name: node\n"
            "    type: ss\n"
            "    server: example.com\n"
            "    port: 443\n"
            "    cipher: aes-128-gcm\n"
            "    password: test\n"
        )
        self.userinfo = (
            "upload=1048576; download=2097152; total=1073741824; expire=1800000000"
        )
        self.requests = 0
        fixture = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_GET(self):
                path = urllib.parse.urlparse(self.path).path
                if path == "/sub":
                    fixture.requests += 1
                    body = fixture.body.encode()
                    self.send_response(200)
                    self.send_header("Content-Type", "application/yaml")
                    self.send_header(
                        "Content-Disposition",
                        "attachment; filename*=UTF-8''Smoke%20Airport.yaml",
                    )
                    self.send_header("Subscription-Userinfo", fixture.userinfo)
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                if path == "/fail":
                    body = b"subscription unavailable"
                    self.send_response(500)
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    self.wfile.write(body)
                    return
                self.send_response(404)
                self.end_headers()

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def start(self) -> None:
        self.thread.start()

    def stop(self) -> None:
        self.server.shutdown()
        self.server.server_close()


def find_firefox(explicit: str | None):
    candidates = [
        explicit,
        os.environ.get("FIREFOX_BIN"),
        shutil.which("firefox"),
        shutil.which("firefox-esr"),
    ]
    candidates.extend(
        str(path)
        for path in sorted(
            Path("/nix/store").glob("*/bin/firefox"),
            reverse=True,
        )
    )
    for candidate in candidates:
        if candidate and Path(candidate).exists():
            return candidate
    raise RuntimeError("firefox not found; set FIREFOX_BIN")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--daemon", default="target/debug/relaydeck")
    parser.add_argument("--web-dist", default="apps/web/dist")
    parser.add_argument("--home", default=None)
    parser.add_argument("--firefox", default=None)
    parser.add_argument("--port", type=int, default=6170)
    parser.add_argument("--marionette-port", type=int, default=2828)
    parser.add_argument("--screenshot-dir", default=None)
    parser.add_argument("--keep-home", action="store_true")
    args = parser.parse_args()
    screenshot_dir = Path(args.screenshot_dir) if args.screenshot_dir else None
    if screenshot_dir:
        screenshot_dir.mkdir(parents=True, exist_ok=True)

    home = Path(args.home or tempfile.mkdtemp(prefix="relaydeck-browser-"))
    profile = Path(tempfile.mkdtemp(prefix="relaydeck-firefox-"))
    if not home.exists():
        home.mkdir(parents=True)
    config_path = home / ".config/relaydeck/config.yaml"
    if not config_path.exists() and args.port != 6170:
        config_path.parent.mkdir(parents=True, exist_ok=True)
        config_path.write_text(
            f"web:\n"
            f"  port: {args.port}\n"
            f"  allowed_origins:\n"
            f"    - http://127.0.0.1:{args.port}\n"
            f"    - http://localhost:{args.port}\n"
        )
    (profile / "user.js").write_text(
        f'user_pref("marionette.port", {args.marionette_port});\n'
        'user_pref("browser.shell.checkDefaultBrowser", false);\n'
        'user_pref("browser.startup.homepage_override.mstone", "ignore");\n'
    )

    daemon_log = open(home / "daemon-browser.log", "wb")
    firefox_log = open(home / "firefox.log", "wb")
    daemon = None
    firefox = None
    marionette = None
    controller = FakeController()
    subscription_fixture = FakeSubscription()
    checks = []
    checks.append(("reduced-motion-css", check_reduced_motion_css(args.web_dist)))
    run_id = os.getpid()
    try:
        controller.start()
        subscription_fixture.start()
        daemon = subprocess.Popen(
            [
                args.daemon,
                "--home",
                str(home),
                "daemon",
                "--web-dist",
                args.web_dist,
            ],
            stdout=daemon_log,
            stderr=daemon_log,
        )
        wait_http(f"http://127.0.0.1:{args.port}/healthz")
        token = ensure_session(args.port, "browser smoke API")
        bootstrap_url = run(
            [args.daemon, "--home", str(home), "web", "url"],
            capture_output=True,
        ).stdout.strip()
        checks.append(
            (
                "web-url",
                bootstrap_url.startswith(f"http://127.0.0.1:{args.port}")
                and "#" not in bootstrap_url
                and "token" not in bootstrap_url,
            )
        )
        config_url = f"http://127.0.0.1:{args.port}/api/v1/config"
        config = json_api(config_url, token)
        config["core"]["kind"] = "fake"
        config["core"]["auto_start"] = False
        json_api(config_url, token, "PUT", config)
        core_profile = json_api(
            f"http://127.0.0.1:{args.port}/api/v1/profiles",
            token,
            "POST",
            {
                "name": "browser-core-smoke",
                "kind": "local",
                "content": (
                    "mixed-port: 7890\n"
                    "proxies: []\n"
                    "proxy-groups:\n"
                    "  - name: PROXY\n"
                    "    type: select\n"
                    "    proxies:\n"
                    "      - DIRECT\n"
                    "rules:\n"
                    "  - MATCH,DIRECT\n"
                ),
            },
        )
        json_api(
            f"http://127.0.0.1:{args.port}/api/v1/profiles/{core_profile['id']}/select",
            token,
            "POST",
            {},
        )

        firefox_bin = find_firefox(args.firefox)
        env = os.environ.copy()
        env.update(
            {
                "MOZ_HEADLESS": "1",
                "MOZ_DISABLE_CONTENT_SANDBOX": "1",
                "MOZ_DISABLE_GPU_SANDBOX": "1",
                "MOZ_CRASHREPORTER_DISABLE": "1",
            }
        )
        firefox = subprocess.Popen(
            [
                firefox_bin,
                "--headless",
                "--no-remote",
                "--profile",
                str(profile),
                "--marionette",
                "about:blank",
            ],
            env=env,
            stdout=firefox_log,
            stderr=firefox_log,
        )
        marionette = Marionette("127.0.0.1", args.marionette_port)
        marionette.new_session()
        marionette.set_window_rect(1440, 900)
        marionette.navigate(bootstrap_url)
        marionette.wait_text("Sign in")
        checks.append(
            (
                "desktop-icon-targets",
                marionette.script(
                    """
                    const buttons = Array.from(document.querySelectorAll(".icon-btn"))
                      .filter((button) => button.getClientRects().length > 0);
                    const small = buttons.filter((button) => {
                      const rect = button.getBoundingClientRect();
                      return rect.width < 24 || rect.height < 24;
                    });
                    return buttons.length > 0 && small.length === 0;
                    """
                )
                is True,
            )
        )
        checks.append(
            (
                "default-language",
                marionette.script(
                    "return document.documentElement.lang === 'en';"
                )
                is True,
            )
        )
        marionette.script(
            "document.querySelector('.language-toggle').click();"
        )
        marionette.wait_text("登录")
        checks.append(
            (
                "language-switch",
                marionette.script(
                    "return document.documentElement.lang === 'zh-CN' && "
                    "localStorage.getItem('relaydeck.lang') === 'zh-CN';"
                )
                is True,
            )
        )
        login_appearance = marionette.script(
            """
            const palette = document.querySelector(".palette-toggle");
            const contrast = document.querySelector(".contrast-toggle");
            const visible = (element) => {
              if (!element) return false;
              const rect = element.getBoundingClientRect();
              return rect.width > 0 && rect.height > 0;
            };
            return Boolean(palette && contrast) &&
              visible(palette) && visible(contrast) &&
              palette.getAttribute("aria-pressed") === "false" &&
              contrast.getAttribute("aria-pressed") === "false" &&
              (palette.getAttribute("aria-label") || "").trim().length > 0 &&
              (contrast.getAttribute("aria-label") || "").trim().length > 0;
            """
        )
        marionette.script(
            """
            document.querySelector(".palette-toggle").click();
            document.querySelector(".contrast-toggle").click();
            """
        )
        time.sleep(0.15)
        login_appearance_on = marionette.script(
            """
            return {
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              palettePressed: document.querySelector(".palette-toggle")?.getAttribute("aria-pressed"),
              contrastPressed: document.querySelector(".contrast-toggle")?.getAttribute("aria-pressed"),
            };
            """
        )
        marionette.script(
            """
            document.querySelector(".palette-toggle").click();
            document.querySelector(".contrast-toggle").click();
            """
        )
        time.sleep(0.15)
        login_appearance_off = marionette.script(
            """
            return {
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              palettePressed: document.querySelector(".palette-toggle")?.getAttribute("aria-pressed"),
              contrastPressed: document.querySelector(".contrast-toggle")?.getAttribute("aria-pressed"),
            };
            """
        )
        checks.append(
            (
                "login-appearance-controls",
                login_appearance is True
                and login_appearance_on["paletteAttr"] == "colorblind"
                and login_appearance_on["contrastAttr"] == "more"
                and login_appearance_on["paletteStored"] == "colorblind"
                and login_appearance_on["contrastStored"] == "more"
                and login_appearance_on["palettePressed"] == "true"
                and login_appearance_on["contrastPressed"] == "true"
                and login_appearance_off["paletteAttr"] is None
                and login_appearance_off["contrastAttr"] is None
                and login_appearance_off["paletteStored"] == "default"
                and login_appearance_off["contrastStored"] == "default"
                and login_appearance_off["palettePressed"] == "false"
                and login_appearance_off["contrastPressed"] == "false",
            )
        )
        marionette.set_value("#login-password", "short")
        marionette.click_text("登录", exact=True)
        checks.append(
            (
                "login-validation-aria",
                marionette.wait_script(
                    """
                    const input = document.getElementById("login-password");
                    const describedBy = (input?.getAttribute("aria-describedby") || "")
                      .split(" ")
                      .filter(Boolean);
                    const error = document.getElementById("login-password-error");
                    return Boolean(input) &&
                      input.getAttribute("aria-invalid") === "true" &&
                      describedBy.includes("login-password-hint") &&
                      describedBy.includes("login-password-error") &&
                      Boolean(error) &&
                      error.getAttribute("role") === "alert" &&
                      error.textContent.trim().length > 0;
                    """,
                    timeout=5,
                )
                is True,
            )
        )
        marionette.set_value("#login-password", DEFAULT_PASSWORD)
        marionette.wait_button_enabled("登录")
        marionette.click_text("登录", exact=True)
        marionette.wait_text("运行概览")
        marionette.wait_text("SSE 已连接", timeout=30)
        time.sleep(0.2)
        checks.append(
            (
                "login-focus-heading",
                marionette.wait_script(
                    """
                    const main = document.getElementById("main-content");
                    const active = document.activeElement;
                    return Boolean(main) &&
                      active?.tagName === "H1" &&
                      main.contains(active);
                    """,
                    timeout=5,
                )
                is True,
            )
        )
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "overview-desktop.png")
        checks.append(("password-login", True))

        density = marionette.script(
            """
            const root = document.documentElement;
            const rootStyle = getComputedStyle(root);
            const pick = (selector) => document.querySelector(selector);
            const rect = (element) => {
              if (!element) return null;
              const box = element.getBoundingClientRect();
              return { width: box.width, height: box.height };
            };
            const style = (selector) => {
              const element = pick(selector);
              return element ? getComputedStyle(element) : null;
            };
            const kpis = Array.from(
              document.querySelectorAll('.kpi-strip[data-count="5"] > .kpi')
            );
            const strip = pick('.kpi-strip[data-count="5"]');
            const defaultBtn = pick(".btn:not(.btn-sm)");
            const smallBtn = pick(".btn.btn-sm");
            const eyebrow = style(".eyebrow");
            const kpiLabel = style(".kpi-label");
            const pageDescription = style(".page-description");
            return {
              lang: root.lang,
              tokens: {
                textMd: rootStyle.getPropertyValue("--text-md").trim(),
                contentMax: rootStyle.getPropertyValue("--content-max").trim(),
                panelPad: rootStyle.getPropertyValue("--panel-pad").trim(),
                pagePadBlock: rootStyle.getPropertyValue("--page-pad-block").trim(),
                rowDefault: rootStyle.getPropertyValue("--row-default").trim(),
                kpiMinHeight: rootStyle.getPropertyValue("--kpi-min-height").trim(),
              },
              bodyFontSize: getComputedStyle(document.body).fontSize,
              btn: defaultBtn ? {
                fontSize: getComputedStyle(defaultBtn).fontSize,
                height: rect(defaultBtn)?.height ?? 0,
              } : null,
              btnSmall: smallBtn ? {
                fontSize: getComputedStyle(smallBtn).fontSize,
                height: rect(smallBtn)?.height ?? 0,
              } : null,
              nav: style(".nav-item") ? {
                fontSize: style(".nav-item").fontSize,
                height: rect(pick(".nav-item"))?.height ?? 0,
              } : null,
              cardTitle: style(".card h2")?.fontSize ?? null,
              pageTitle: style(".page-header h1")?.fontSize ?? null,
              eyebrow: eyebrow ? {
                fontSize: eyebrow.fontSize,
                textTransform: eyebrow.textTransform,
                letterSpacing: eyebrow.letterSpacing,
              } : null,
              pageDescription: pageDescription ? {
                fontSize: pageDescription.fontSize,
                lineHeight: pageDescription.lineHeight,
              } : null,
              kpiLabel: kpiLabel ? {
                fontSize: kpiLabel.fontSize,
                textTransform: kpiLabel.textTransform,
                letterSpacing: kpiLabel.letterSpacing,
              } : null,
              kpiValue: style(".kpi-value")?.fontSize ?? null,
              kpiNote: style(".kpi-note")?.fontSize ?? null,
              topbar: rect(pick(".topbar")),
              sidebar: rect(pick(".sidebar")),
              stripDataCount: strip?.dataset.count ?? null,
              kpiBoxes: kpis.map((element) => ({
                top: element.offsetTop,
                left: element.offsetLeft,
                width: element.offsetWidth,
                height: element.offsetHeight,
              })),
            };
            """
        )
        kpi_boxes = density["kpiBoxes"]
        density_ok = (
            density["lang"].startswith("zh")
            and density["tokens"]
            == {
                "textMd": "15px",
                "contentMax": "1440px",
                "panelPad": "14px",
                "pagePadBlock": "16px",
                "rowDefault": "42px",
                "kpiMinHeight": "80px",
            }
            and density["bodyFontSize"] == "15px"
            and density["btn"] is not None
            and density["btn"]["fontSize"] == "14px"
            and abs(density["btn"]["height"] - 30) <= 0.5
            and density["btnSmall"] is not None
            and density["btnSmall"]["fontSize"] == "12px"
            and abs(density["btnSmall"]["height"] - 27) <= 0.5
            and density["nav"] is not None
            and density["nav"]["fontSize"] == "14px"
            and abs(density["nav"]["height"] - 30) <= 0.5
            and density["cardTitle"] == "16px"
            and density["pageTitle"] == "22px"
            and density["eyebrow"] is not None
            and density["eyebrow"]["fontSize"] == "12px"
            and density["kpiLabel"] is not None
            and density["kpiLabel"]["fontSize"] == "12px"
            and density["kpiValue"] == "22px"
            and density["kpiNote"] == "12px"
            and density["topbar"] is not None
            and abs(density["topbar"]["height"] - 46) <= 0.5
            and density["sidebar"] is not None
            and abs(density["sidebar"]["width"] - 216) <= 0.5
            and density["stripDataCount"] == "5"
            and len(kpi_boxes) == 5
            and all(
                box["width"] >= 200 and box["height"] >= 80 for box in kpi_boxes
            )
            and max(box["top"] for box in kpi_boxes)
            - min(box["top"] for box in kpi_boxes)
            <= 1
        )
        if not density_ok:
            print(
                f"density debug: {json.dumps(density, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("density-baseline", density_ok))

        cjk_ok = False
        if (
            density["lang"].startswith("zh")
            and density["eyebrow"]
            and density["kpiLabel"]
            and density["pageDescription"]
        ):
            page_font = float(
                density["pageDescription"]["fontSize"].removesuffix("px")
            )
            page_line = float(
                density["pageDescription"]["lineHeight"].removesuffix("px")
            )
            cjk_ok = (
                density["eyebrow"]["textTransform"] == "none"
                and zero_letter_spacing(density["eyebrow"]["letterSpacing"])
                and density["kpiLabel"]["textTransform"] == "none"
                and zero_letter_spacing(density["kpiLabel"]["letterSpacing"])
                and page_font > 0
                and 1.6 <= page_line / page_font <= 1.8
            )
        checks.append(("cjk-label-typography", cjk_ok))

        marionette.script(
            """
            const existing = document.getElementById("wide-preview");
            if (existing) existing.remove();
            const frame = document.createElement("iframe");
            frame.id = "wide-preview";
            frame.src = "/";
            frame.style.cssText =
              "position:fixed;left:-10000px;top:0;width:1920px;height:1080px;border:0;";
            document.body.appendChild(frame);
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("wide-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc) &&
              doc.body.innerText.includes("运行概览") &&
              doc.querySelectorAll('.kpi-strip[data-count="5"] > .kpi').length === 5;
            """,
            timeout=15,
        )
        time.sleep(0.3)
        wide_state = marionette.script(
            """
            const frame = document.getElementById("wide-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const workspace = doc.querySelector(".workspace");
            const main = doc.querySelector(".main");
            const cells = Array.from(
              doc.querySelectorAll('.kpi-strip[data-count="5"] > .kpi')
            );
            const mainRect = main.getBoundingClientRect();
            const workspaceRect = workspace.getBoundingClientRect();
            return {
              innerWidth: win.innerWidth,
              innerHeight: win.innerHeight,
              ratio: workspaceRect.width > 0
                ? mainRect.width / workspaceRect.width
                : 0,
              overflow: Math.max(
                doc.documentElement.scrollWidth,
                doc.body.scrollWidth
              ) > win.innerWidth + 1,
              maxWidth: win.getComputedStyle(main).maxWidth,
              kpiBoxes: cells.map((cell) => ({
                top: cell.offsetTop,
                width: cell.offsetWidth,
              })),
            };
            """
        )
        wide_boxes = wide_state["kpiBoxes"]
        wide_ok = (
            abs(wide_state["innerWidth"] - 1920) <= 1
            and abs(wide_state["innerHeight"] - 1080) <= 1
            and wide_state["ratio"] >= 0.80
            and not wide_state["overflow"]
            and wide_state["maxWidth"] == "1440px"
            and len(wide_boxes) == 5
            and all(box["width"] >= 200 for box in wide_boxes)
            and max(box["top"] for box in wide_boxes)
            - min(box["top"] for box in wide_boxes)
            <= 1
        )
        if not wide_ok:
            print(
                f"wide debug: {json.dumps(wide_state, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("wide-1920-layout", wide_ok))
        marionette.script(
            'document.getElementById("wide-preview")?.remove();'
        )

        marionette.click_text("启动", exact=True)
        marionette.wait_button_enabled("重载配置")
        marionette.wait_text("running")
        marionette.click_text("重载配置", exact=True)
        marionette.wait_text("内核已重载")
        marionette.wait_button_enabled("停止")
        marionette.click_text("停止", exact=True)
        marionette.wait_text("stopped")
        marionette.wait_button_enabled("启动")
        checks.append(("core-lifecycle", True))

        marionette.click_text("运行")
        marionette.wait_text("离线预览")
        marionette.wait_script(
            """
            return document.querySelectorAll(
              ".btn:disabled, .icon-btn:disabled, .chip:disabled, .chip-delay:disabled"
            ).length > 0;
            """,
            timeout=10,
        )
        checks.append(("runtime-offline-preview", True))
        marionette.script(
            'document.querySelector(".contrast-toggle").click();'
        )
        time.sleep(0.15)
        contrast_disabled = marionette.script(
            """
            const root = document.documentElement;
            const disabled = Array.from(
              document.querySelectorAll(
                ".btn:disabled, .icon-btn:disabled, .chip:disabled, .chip-delay:disabled"
              )
            ).filter((element) => element.getClientRects().length > 0);
            return {
              contrast: root.getAttribute("data-contrast"),
              textDisabled: getComputedStyle(root)
                .getPropertyValue("--text-disabled")
                .trim(),
              count: disabled.length,
              details: disabled.map((element) => {
                const style = getComputedStyle(element);
                return {
                  className: String(element.className),
                  opacity: style.opacity,
                  color: style.color,
                  background: style.backgroundColor,
                };
              }),
            };
            """
        )
        marionette.script(
            'document.querySelector(".contrast-toggle").click();'
        )
        time.sleep(0.15)
        contrast_off = marionette.script(
            'return document.documentElement.getAttribute("data-contrast");'
        )
        high_contrast_ok = (
            contrast_disabled["contrast"] == "more"
            and contrast_disabled["count"] > 0
            and contrast_disabled["textDisabled"] in ("#5c5c66", "#a8a8b2")
            and all(
                item["opacity"] == "1"
                and item["color"] != "rgba(0, 0, 0, 0)"
                and item["background"] != "rgba(0, 0, 0, 0)"
                for item in contrast_disabled["details"]
            )
            and contrast_off is None
        )
        if not high_contrast_ok:
            print(
                "high contrast debug: "
                + json.dumps(contrast_disabled, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("high-contrast-disabled", high_contrast_ok))
        marionette.click_text("概览")
        marionette.wait_text("运行概览")

        config = json_api(config_url, token)
        config["core"]["kind"] = "mihomo"
        config["core"]["api_host"] = "127.0.0.1"
        config["core"]["api_port"] = controller.port
        config["core"]["api_secret"] = controller.secret
        config["core"]["auto_close_connection"] = False
        config["network"]["external_controller"] = True
        json_api(config_url, token, "PUT", config)

        marionette.click_text("运行")
        marionette.wait_text("运行时工作台")
        marionette.wait_text("控制器 就绪")
        marionette.wait_text("example.org")
        runtime_density = marionette.script(
            """
            const pick = (selector) => document.querySelector(selector);
            const style = (selector) => {
              const element = pick(selector);
              return element ? getComputedStyle(element) : null;
            };
            const input = style('input[aria-label="搜索连接"]');
            const select = style(".select-trigger");
            const table = style(".data-table");
            const header = style(".data-table th");
            const chineseKpi = Array.from(document.querySelectorAll(".kpi-label"))
              .find((element) => element.textContent.trim() === "连接");
            const chineseKpiStyle = chineseKpi
              ? getComputedStyle(chineseKpi)
              : null;
            return {
              input: input?.fontSize ?? null,
              select: select?.fontSize ?? null,
              table: table?.fontSize ?? null,
              header: header ? {
                fontSize: header.fontSize,
                textTransform: header.textTransform,
                letterSpacing: header.letterSpacing,
              } : null,
              chineseKpi: chineseKpiStyle ? {
                textTransform: chineseKpiStyle.textTransform,
                letterSpacing: chineseKpiStyle.letterSpacing,
              } : null,
            };
            """
        )
        runtime_density_ok = (
            runtime_density["input"] == "14px"
            and runtime_density["select"] == "14px"
            and runtime_density["table"] == "14px"
            and runtime_density["header"] is not None
            and runtime_density["header"]["fontSize"] == "12px"
            and runtime_density["header"]["textTransform"] == "none"
            and zero_letter_spacing(runtime_density["header"]["letterSpacing"])
            and runtime_density["chineseKpi"] is not None
            and runtime_density["chineseKpi"]["textTransform"] == "none"
            and zero_letter_spacing(
                runtime_density["chineseKpi"]["letterSpacing"]
            )
        )
        if not runtime_density_ok:
            print(
                "runtime density debug: "
                + json.dumps(runtime_density, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("runtime-density", runtime_density_ok))
        marionette.set_value('input[aria-label="搜索连接"]', "no-such-host-smoke")
        marionette.wait_text("没有匹配的连接")
        runtime_search_cleared = marionette.script(
            """
            const input = document.querySelector('input[aria-label="搜索连接"]');
            const button = Array.from(document.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "清除搜索");
            if (!input || !button || input.value !== "no-such-host-smoke") return false;
            button.click();
            return true;
            """
        )
        runtime_search_restored = marionette.wait_script(
            """
            const input = document.querySelector('input[aria-label="搜索连接"]');
            return Boolean(input) &&
              input.value === "" &&
              document.body.innerText.includes("example.org") &&
              !document.body.innerText.includes("没有匹配的连接");
            """,
            timeout=5,
        )
        checks.append(
            (
                "runtime-connection-search-empty",
                runtime_search_cleared is True and runtime_search_restored is True,
            )
        )
        marionette.click_text("node-b")
        marionette.wait_text("Proxy → node-b")
        marionette.click_text("global", exact=True)
        marionette.wait_text("运行模式：global")
        marionette.click_text("关闭", exact=True)
        runtime_value_flash = marionette.wait_script(
            """
            const kpi = Array.from(document.querySelectorAll(".kpi"))
              .find((item) => item.querySelector(".kpi-label")?.textContent.trim() === "连接");
            return document.body.innerText.includes("没有活动连接") &&
              Boolean(kpi?.querySelector('.kpi-value[data-motion="value-flash"]'));
            """,
            timeout=10,
        )
        marionette.wait_text("没有活动连接")
        checks.append(("runtime-kpi-value-flash", runtime_value_flash is True))
        runtime_empty_state = marionette.script(
            """
            const empty = Array.from(document.querySelectorAll(".empty-state"))
              .find((element) => element.textContent.includes("没有活动连接"));
            if (!empty) return null;
            const rect = empty.getBoundingClientRect();
            const paragraph = empty.querySelector("p");
            const paragraphStyle = paragraph ? getComputedStyle(paragraph) : null;
            return {
              height: rect.height,
              paragraphFontSize: paragraphStyle?.fontSize ?? null,
              paragraphLineHeight: paragraphStyle?.lineHeight ?? null,
            };
            """
        )
        empty_compact_ok = (
            runtime_empty_state is not None
            and runtime_empty_state["height"] <= 160
        )
        if not empty_compact_ok:
            print(
                "empty state debug: "
                + json.dumps(runtime_empty_state, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("runtime-empty-state-compact", empty_compact_ok))
        paragraph_ratio_ok = False
        if runtime_empty_state and runtime_empty_state["paragraphFontSize"]:
            paragraph_font = float(
                runtime_empty_state["paragraphFontSize"].removesuffix("px")
            )
            paragraph_line = float(
                runtime_empty_state["paragraphLineHeight"].removesuffix("px")
            )
            paragraph_ratio_ok = (
                paragraph_font > 0
                and 1.6 <= paragraph_line / paragraph_font <= 1.8
            )
        checks.append(("cjk-paragraph-line-height", paragraph_ratio_ok))
        checks.append(
            (
                "runtime-page",
                controller.selection == "node-b"
                and controller.mode == "global"
                and controller.connections == [],
            )
        )
        checks.append(
            (
                "runtime-no-native-select",
                marionette.script(
                    """
                    return document.querySelectorAll("select").length === 0 &&
                      document.querySelectorAll('[role="combobox"]').length > 0;
                    """
                )
                is True,
            )
        )
        marionette.click_text("整组测速", exact=True)
        marionette.wait_text("111 ms")
        marionette.wait_text("222 ms")
        marionette.wait_text("166 ms")
        marionette.wait_text("超时")
        delay_counts = {}
        for item in controller.delay_requests:
            delay_counts[item["name"]] = delay_counts.get(item["name"], 0) + 1
        checks.append(
            (
                "runtime-group-delay",
                delay_counts == {"node-a": 1, "node-b": 1, "dead": 2}
                and all(
                    item["url"] == "http://cp.cloudflare.com/generate_204"
                    and item["timeout"] == "10000"
                    for item in controller.delay_requests
                )
                and controller.group_delay_requests == [],
            )
        )
        marionette.click_text("概览")
        marionette.wait_text("运行概览")

        theme_states = []
        for _ in range(3):
            marionette.script(
                'document.querySelector(".theme-toggle:not(.language-toggle)").click();'
            )
            time.sleep(0.15)
            state = marionette.script(
                """
                const meta = document.querySelector('meta[name="theme-color"]');
                const surface = getComputedStyle(document.documentElement)
                  .getPropertyValue("--surface-page")
                  .trim();
                return {
                  attr: document.documentElement.getAttribute("data-theme"),
                  stored: localStorage.getItem("relaydeck.theme"),
                  metaCount: document.querySelectorAll('meta[name="theme-color"]').length,
                  themeColor: meta?.getAttribute("content") ?? null,
                  surfacePage: surface,
                };
                """
            )
            theme_states.append(state)
        checks.append(
            (
                "theme-cycle",
                [state["stored"] for state in theme_states] == ["light", "dark", "system"]
                and [state["attr"] for state in theme_states] == ["light", "dark", None],
            )
        )
        checks.append(
            (
                "theme-color-follows-surface",
                all(
                    state["metaCount"] == 1
                    and state["themeColor"] is not None
                    and state["themeColor"] == state["surfacePage"]
                    for state in theme_states
                )
                and theme_states[0]["themeColor"] != theme_states[1]["themeColor"],
            )
        )
        for _ in range(2):
            marionette.script(
                'document.querySelector(".theme-toggle:not(.language-toggle)").click();'
            )
            time.sleep(0.15)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "overview-dark.png")
        marionette.script(
            """
            document.querySelector(".palette-toggle").click();
            document.querySelector(".contrast-toggle").click();
            """
        )
        time.sleep(0.15)
        appearance_on = marionette.script(
            """
            const palette = document.querySelector(".palette-toggle");
            const contrast = document.querySelector(".contrast-toggle");
            return {
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              palettePressed: palette?.getAttribute("aria-pressed"),
              contrastPressed: contrast?.getAttribute("aria-pressed"),
              paletteLabel: palette?.getAttribute("aria-label"),
              contrastLabel: contrast?.getAttribute("aria-label"),
            };
            """
        )
        checks.append(
            (
                "appearance-toggles",
                appearance_on["paletteAttr"] == "colorblind"
                and appearance_on["contrastAttr"] == "more"
                and appearance_on["paletteStored"] == "colorblind"
                and appearance_on["contrastStored"] == "more"
                and appearance_on["palettePressed"] == "true"
                and appearance_on["contrastPressed"] == "true"
                and bool(appearance_on["paletteLabel"])
                and bool(appearance_on["contrastLabel"]),
            )
        )
        marionette.navigate(f"http://127.0.0.1:{args.port}/")
        marionette.wait_text("运行概览")
        checks.append(("overview-onboarding", marionette.wait_text("首次启动")))
        checks.append(
            ("overview-subscription-quota", marionette.wait_text("订阅配额"))
        )
        checks.append(
            (
                "theme-persistence",
                marionette.script(
                    """
                    const meta = document.querySelector('meta[name="theme-color"]');
                    const surface = getComputedStyle(document.documentElement)
                      .getPropertyValue("--surface-page")
                      .trim();
                    return document.documentElement.getAttribute("data-theme") === "dark" &&
                      localStorage.getItem("relaydeck.theme") === "dark" &&
                      document.querySelectorAll('meta[name="theme-color"]').length === 1 &&
                      meta?.content === surface;
                    """
                )
                is True,
            )
        )
        checks.append(
            (
                "appearance-persistence",
                marionette.script(
                    """
                    const palette = document.querySelector(".palette-toggle");
                    const contrast = document.querySelector(".contrast-toggle");
                    return document.documentElement.getAttribute("data-palette") === "colorblind" &&
                      document.documentElement.getAttribute("data-contrast") === "more" &&
                      localStorage.getItem("relaydeck.palette") === "colorblind" &&
                      localStorage.getItem("relaydeck.contrast") === "more" &&
                      palette?.getAttribute("aria-pressed") === "true" &&
                      contrast?.getAttribute("aria-pressed") === "true";
                    """
                )
                is True,
            )
        )
        marionette.script(
            """
            document.querySelector(".palette-toggle").click();
            document.querySelector(".contrast-toggle").click();
            """
        )
        time.sleep(0.15)
        appearance_off = marionette.script(
            """
            return {
              paletteAttr: document.documentElement.getAttribute("data-palette"),
              contrastAttr: document.documentElement.getAttribute("data-contrast"),
              paletteStored: localStorage.getItem("relaydeck.palette"),
              contrastStored: localStorage.getItem("relaydeck.contrast"),
              palettePressed: document.querySelector(".palette-toggle")?.getAttribute("aria-pressed"),
              contrastPressed: document.querySelector(".contrast-toggle")?.getAttribute("aria-pressed"),
            };
            """
        )
        checks.append(
            (
                "appearance-toggle-off",
                appearance_off["paletteAttr"] is None
                and appearance_off["contrastAttr"] is None
                and appearance_off["paletteStored"] == "default"
                and appearance_off["contrastStored"] == "default"
                and appearance_off["palettePressed"] == "false"
                and appearance_off["contrastPressed"] == "false",
            )
        )
        marionette.script(
            'document.querySelector(".theme-toggle:not(.language-toggle)").click();'
        )
        time.sleep(0.15)

        marionette.click_text("Profiles")
        marionette.wait_text("Profile 与订阅")
        checks.append(
            (
                "page-focus-heading",
                marionette.wait_script(
                    """
                    const main = document.getElementById("main-content");
                    const active = document.activeElement;
                    return Boolean(main) &&
                      active?.tagName === "H1" &&
                      main.contains(active);
                    """,
                    timeout=5,
                )
                is True,
            )
        )
        checks.append(
            (
                "profiles-semantics",
                marionette.script(
                    """
                    return document.querySelectorAll("h1").length === 1 &&
                      document.querySelectorAll("select").length === 0 &&
                      document.querySelector('.nav-item[aria-current="page"]') !== null;
                    """
                )
                is True,
            )
        )
        marionette.wait_script(
            """
            const button = Array.from(document.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "导入订阅");
            if (!button) return false;
            button.dataset.smokeImportTrigger = "true";
            button.focus();
            button.click();
            return true;
            """
        )
        marionette.wait_text("先下载并校验，再创建并可选选中和应用")
        checks.append(
            (
                "profile-import-modal",
                marionette.script(
                    """
                    const dialog = document.querySelector("dialog[open]");
                    return Boolean(dialog) &&
                      dialog.innerText.includes("订阅 URL") &&
                      dialog.innerText.includes("导入后选中并应用");
                    """
                )
                is True,
            )
        )
        marionette.click_dialog_button("取消")
        checks.append(
            (
                "modal-focus-return",
                marionette.wait_script(
                    """
                    return document.activeElement?.dataset?.smokeImportTrigger === "true";
                    """,
                    timeout=5,
                )
                is True,
            )
        )
        time.sleep(0.2)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "profiles-desktop.png")
        profile_name = f"browser-smoke-{os.getpid()}"
        marionette.click_text("新建 profile", exact=True)
        marionette.wait_text("订阅 URL")
        checks.append(
            (
                "profile-create-default-subscription",
                marionette.script(
                    """
                    const dialog = document.querySelector("dialog[open]");
                    const trigger = document.querySelector("#profile-kind");
                    return Boolean(dialog) &&
                      dialog.innerText.includes("订阅 URL") &&
                      !dialog.innerText.includes("初始 YAML") &&
                      Boolean(trigger) &&
                      trigger.textContent.includes("subscription");
                    """
                )
                is True,
            )
        )
        checks.append(
            (
                "modal-semantics",
                marionette.wait_script(
                    """
                    const dialog = document.querySelector("dialog[open]");
                    const close = dialog?.querySelector(".icon-btn");
                    const rect = close?.getBoundingClientRect();
                    return Boolean(dialog) &&
                      dialog.contains(document.activeElement) &&
                      document.activeElement?.id === "profile-name" &&
                      Boolean(rect) &&
                      rect.width >= 24 &&
                      rect.height >= 24;
                    """,
                    timeout=5,
                )
                is True,
            )
        )
        select_clicked = marionette.script(
            """
            const trigger = document.querySelector("#profile-kind");
            if (!trigger) return false;
            trigger.click();
            return true;
            """
        )
        time.sleep(0.15)
        select_open = marionette.script(
            """
            const trigger = document.querySelector("#profile-kind");
            return trigger.getAttribute("aria-expanded") === "true" &&
              document.querySelector('[role="listbox"]') !== null;
            """
        )
        marionette.script(
            """
            const trigger = document.querySelector("#profile-kind");
            trigger.dispatchEvent(
              new KeyboardEvent("keydown", { key: "Escape", bubbles: true })
            );
            """
        )
        time.sleep(0.15)
        select_closed = marionette.script(
            """
            const trigger = document.querySelector("#profile-kind");
            return trigger.getAttribute("aria-expanded") === "false" &&
              document.querySelector('[role="listbox"]') === null;
            """
        )
        checks.append(
            (
                "custom-select",
                select_clicked is True and select_open is True and select_closed is True,
            )
        )
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "profile-create-modal.png")
        marionette.select_option("profile-kind", "local")
        marionette.wait_text("初始 YAML")
        marionette.set_value("dialog[open] #profile-name", profile_name)
        marionette.wait_button_enabled("创建")
        marionette.click_text("创建", exact=True)
        marionette.wait_text(profile_name)
        marionette.wait_text("profile 已创建")
        marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes(arguments[0]));
            if (!row) return false;
            const button = Array.from(row.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "选择");
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """,
            [profile_name],
        )
        marionette.wait_text(f"已选择 {profile_name}")
        checks.append(("profile-create-select", True))

        subscription_url = f"http://127.0.0.1:{subscription_fixture.port}/sub"
        marionette.click_text("新建 profile", exact=True)
        marionette.wait_text("订阅 URL")
        marionette.wait_text("更新间隔（分钟）")
        marionette.set_value("#profile-url", subscription_url)
        marionette.set_value("#profile-interval", "45")
        marionette.wait_button_enabled("创建")
        marionette.click_text("创建", exact=True)
        marionette.wait_text("Smoke Airport.yaml")
        marionette.wait_text("已创建")
        config = json_api(config_url, token)
        subscription = next(
            (
                profile
                for profile in config["profiles"]
                if profile["name"] == "Smoke Airport.yaml"
            ),
            None,
        )
        subscription_content = (
            json_api(
                f"http://127.0.0.1:{args.port}/api/v1/profiles/{subscription['id']}/content",
                token,
            )
            if subscription
            else {}
        )
        row_has_quota = marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes(arguments[0]));
            return Boolean(row) &&
              row.textContent.includes("更新于") &&
              !row.textContent.includes("—") &&
              row.textContent.includes("↓ 2.0 MiB") &&
              row.textContent.includes("↑ 1.0 MiB");
            """,
            ["Smoke Airport.yaml"],
            timeout=5,
        )
        checks.append(
            (
                "profile-subscription-fetch",
                subscription is not None
                and subscription["url"] == subscription_url
                and subscription["interval_minutes"] == 45
                and subscription["updated_at"] is not None
                and subscription["subscription_userinfo"] == subscription_fixture.userinfo
                and "name: node" in subscription_content.get("content", "")
                and subscription_fixture.requests == 1
                and row_has_quota is True,
            )
        )
        marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("Smoke Airport.yaml"));
            if (!row) return false;
            const button = Array.from(row.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "编辑");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_text("保存更改")
        marionette.set_value("#profile-edit-name", "browser-sub")
        marionette.set_value("#profile-edit-url", "https://example.com/edited.yaml")
        marionette.set_value("#profile-edit-interval", "30")
        marionette.select_option("profile-edit-auto", "off")
        marionette.click_text("保存更改", exact=True)
        marionette.wait_text("profile 与订阅设置已保存")
        config = json_api(config_url, token)
        subscription = next(
            profile for profile in config["profiles"] if profile["name"] == "browser-sub"
        )
        checks.append(
            (
                "profile-subscription-edit",
                subscription["name"] == "browser-sub"
                and subscription["url"] == "https://example.com/edited.yaml"
                and subscription["interval_minutes"] == 30
                and subscription["auto_update"] is False,
            )
        )

        before_failure = len(json_api(config_url, token)["profiles"])
        marionette.click_text("新建 profile", exact=True)
        marionette.wait_text("订阅 URL")
        marionette.set_value(
            "#profile-url", f"http://127.0.0.1:{subscription_fixture.port}/fail"
        )
        marionette.wait_button_enabled("创建")
        marionette.click_text("创建", exact=True)
        marionette.wait_text("创建失败")
        after_failure = len(json_api(config_url, token)["profiles"])
        marionette.click_dialog_button("取消")
        marionette.wait_text("放弃并关闭")
        marionette.click_dialog_button("放弃并关闭")
        time.sleep(0.2)
        checks.append(
            (
                "profile-subscription-failure",
                after_failure == before_failure,
            )
        )

        marionette.click_text("规则")
        marionette.wait_text("规则编辑")
        marionette.wait_text("运行时规则")
        marionette.wait_text("example.org")
        runtime_rules_ok = (
            marionette.script(
                """
                const rows = Array.from(document.querySelectorAll(".runtime-rule-row"));
                const text = document.body.innerText;
                return rows.length === 2 &&
                  text.includes("DomainSuffix") &&
                  text.includes("example.org") &&
                  text.includes("Proxy") &&
                  text.includes("Match") &&
                  text.includes("DIRECT");
                """
            )
            is True
        )
        checks.append(("rules-runtime", runtime_rules_ok))
        marionette.set_value(
            'input[aria-label="搜索运行时规则"]', "no-such-rule-smoke"
        )
        marionette.wait_text("没有匹配的运行时规则")
        rules_search_cleared = marionette.script(
            """
            const button = Array.from(document.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "清除搜索");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        rules_search_restored = marionette.wait_script(
            """
            const input = document.querySelector('input[aria-label="搜索运行时规则"]');
            return Boolean(input) &&
              input.value === "" &&
              document.querySelectorAll(".runtime-rule-row").length === 2;
            """,
            timeout=5,
        )
        checks.append(
            (
                "rules-runtime-search-empty",
                rules_search_cleared is True and rules_search_restored is True,
            )
        )
        prepend_value = f"DOMAIN-SUFFIX,prepend-{run_id}.com,PROXY"
        append_value = f"DOMAIN-SUFFIX,append-{run_id}.com,DIRECT"
        delete_value = "DOMAIN-SUFFIX,old.example,DIRECT"
        rule_value = f"DOMAIN-SUFFIX,example-{run_id}.com,DIRECT"
        marionette.click_text("添加前置规则", exact=True)
        marionette.set_value('input[data-rule-bucket="prepend"]', prepend_value)
        marionette.click_text("添加后置规则", exact=True)
        marionette.set_value('input[data-rule-bucket="append"]', append_value)
        marionette.click_text("添加删除项", exact=True)
        marionette.set_value('input[data-rule-delete="true"]', delete_value)
        marionette.click_text("添加覆盖规则", exact=True)
        marionette.set_value('input[data-rule-bucket="rules"]', rule_value)
        marionette.wait_button_enabled("保存更改")
        marionette.click_text("保存更改", exact=True)
        marionette.wait_text("规则已保存")
        time.sleep(0.2)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "rules-desktop.png")
        status = json_api(config_url, token)
        saved_rules = status["rules"]
        checks.append(
            (
                "rules-save",
                any(rule["value"] == rule_value for rule in saved_rules["rules"])
                and any(
                    rule["value"] == prepend_value
                    for rule in saved_rules["prepend"]
                )
                and any(
                    rule["value"] == append_value
                    for rule in saved_rules["append"]
                )
                and delete_value in saved_rules["delete"],
            )
        )

        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        checks.append(
            (
                "settings-p6-cards",
                marionette.script(
                    """
                    const text = document.body.innerText;
                    return text.includes("托管内核") &&
                      text.includes("TUN 按需授权") &&
                      text.includes("DNS") &&
                      text.includes("Geo 数据");
                    """
                )
                is True,
            )
        )
        checks.append(
            (
                "settings-groups",
                marionette.script(
                    """
                    return document.querySelectorAll(".settings-group").length === 5 &&
                      document.querySelectorAll(".settings-group .card").length === 0 &&
                      document.querySelectorAll("select").length === 0;
                    """
                )
                is True,
            )
        )
        mixed_port = 20000 + run_id % 20000
        marionette.wait_script(
            """
            const value = arguments[0];
            const input = document.getElementById("settings-mixed-port");
            if (!input) return false;
            const setter = Object.getOwnPropertyDescriptor(
              HTMLInputElement.prototype, "value"
            ).set;
            setter.call(input, value);
            input.dispatchEvent(new Event("input", { bubbles: true }));
            input.dispatchEvent(new Event("change", { bubbles: true }));
            return true;
            """,
            [str(mixed_port)],
        )
        time.sleep(0.2)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "settings-desktop.png")
            marionette.script("window.scrollTo(0, document.body.scrollHeight);")
            time.sleep(0.2)
            marionette.screenshot(screenshot_dir / "settings-desktop-bottom.png")
            marionette.script("window.scrollTo(0, 0);")
        marionette.click_text("概览")
        marionette.wait_text("离开当前页面？")
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "dirty-guard-dialog.png")
        marionette.script(
            """
            const dialog = document.querySelector("dialog[open]");
            if (dialog) {
              dialog.dispatchEvent(new MouseEvent("click", { bubbles: true }));
            }
            """
        )
        time.sleep(0.15)
        checks.append(
            (
                "confirm-backdrop-stays-open",
                marionette.script(
                    'return Boolean(document.querySelector("dialog[open]"));'
                )
                is True,
            )
        )
        marionette.click_dialog_button("取消")
        marionette.wait_text("运行设置")
        checks.append(
            (
                "dirty-guard-cancel",
                marionette.script(
                    'return document.getElementById("settings-mixed-port").value === arguments[0];',
                    [str(mixed_port)],
                )
                is True,
            )
        )
        marionette.click_text("概览")
        marionette.wait_text("离开当前页面？")
        marionette.click_dialog_button("放弃并离开")
        marionette.wait_text("运行概览")
        checks.append(
            (
                "dirty-navigation-focus-heading",
                marionette.wait_script(
                    """
                    const main = document.getElementById("main-content");
                    const active = document.activeElement;
                    return Boolean(main) &&
                      active?.tagName === "H1" &&
                      main.contains(active);
                    """,
                    timeout=5,
                )
                is True,
            )
        )
        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        marionette.set_value("#settings-mixed-port", str(mixed_port))
        marionette.wait_button_enabled("保存更改")
        marionette.click_text("保存更改", exact=True)
        marionette.wait_text("已保存：")
        status = json_api(config_url, token)
        checks.append(("settings-save", status["network"]["mixed_port"] == mixed_port))

        previous_web_port = status["web"]["port"]
        marionette.set_value("#settings-web-port", str(previous_web_port + 1))
        marionette.wait_button_enabled("保存更改")
        marionette.click_text("保存更改", exact=True)
        marionette.wait_text("需重启 daemon：web.port")
        status = json_api(config_url, token)
        checks.append(
            (
                "config-restart-hint",
                status["web"]["port"] == previous_web_port + 1,
            )
        )

        responsive_states = []
        kpi_layouts = {}
        for width in (720, 768, 900, 1024, 1180, 1440):
            marionette.set_window_rect(width, 900)
            time.sleep(0.25)
            for label, title in (("overview", "运行概览"), ("settings", "运行设置")):
                marionette.click_text("概览" if label == "overview" else "设置")
                marionette.wait_text(title)
                time.sleep(0.2)
                state = marionette.script(
                    """
                    const root = document.documentElement;
                    const body = document.body;
                    const logout = Array.from(document.querySelectorAll(".sidebar-actions .btn"))
                      .find((button) => button.getAttribute("aria-label") === "退出登录");
                    return {
                      requested: arguments[0],
                      actual: window.innerWidth,
                      overflow: Math.max(root.scrollWidth, body.scrollWidth) >
                        window.innerWidth + 1,
                      logoutVisible: Boolean(logout) && logout.getClientRects().length > 0,
                      navItems: document.querySelectorAll(".nav-item").length,
                      headings: document.querySelectorAll("h1").length,
                      nativeSelects: document.querySelectorAll("select").length,
                      iconSmall: Array.from(document.querySelectorAll(".icon-btn"))
                        .filter((button) => button.getClientRects().length > 0)
                        .filter((button) => {
                          const rect = button.getBoundingClientRect();
                          return rect.width < 24 || rect.height < 24;
                        }).length,
                    };
                    """,
                    [width],
                )
                responsive_states.append({"page": label, **state})
                if label == "overview" and width in (1180, 1440):
                    kpi_layouts[width] = marionette.script(
                        """
                        const strip = document.querySelector(
                          '.kpi-strip[data-count="5"]'
                        );
                        if (!strip) return null;
                        return Array.from(strip.children)
                          .filter((element) => element.classList.contains("kpi"))
                          .map((element) => ({
                            top: element.offsetTop,
                            left: element.offsetLeft,
                            width: element.offsetWidth,
                            height: element.offsetHeight,
                          }));
                        """
                    )
                if screenshot_dir and width in (768, 900):
                    marionette.screenshot(
                        screenshot_dir / f"{label}-{width}.png"
                    )
        responsive_ok = all(
            abs(state["actual"] - state["requested"]) <= 1
            and not state["overflow"]
            and state["logoutVisible"]
            and state["navItems"] == 6
            and state["headings"] == 1
            and state["nativeSelects"] == 0
            and state["iconSmall"] == 0
            for state in responsive_states
        )
        if not responsive_ok:
            print(
                f"responsive debug: {json.dumps(responsive_states, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("responsive-matrix", responsive_ok))

        five_1440 = kpi_layouts.get(1440) or []
        five_1440_ok = (
            len(five_1440) == 5
            and all(
                box["width"] >= 200 and box["height"] >= 80
                for box in five_1440
            )
            and max(box["top"] for box in five_1440)
            - min(box["top"] for box in five_1440)
            <= 1
        )
        if not five_1440_ok:
            print(
                f"kpi 1440 debug: {json.dumps(five_1440, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("kpi-strip-five-columns-1440", five_1440_ok))

        three_two_1180 = kpi_layouts.get(1180) or []
        three_two_1180_ok = False
        if len(three_two_1180) == 5:
            row_one = three_two_1180[:3]
            row_two = three_two_1180[3:]
            three_two_1180_ok = (
                max(box["top"] for box in row_one)
                - min(box["top"] for box in row_one)
                <= 1
                and max(box["top"] for box in row_two)
                - min(box["top"] for box in row_two)
                <= 1
                and row_two[0]["top"] > row_one[0]["top"]
                and all(box["width"] >= 200 for box in three_two_1180)
            )
        if not three_two_1180_ok:
            print(
                "kpi 1180 debug: "
                + json.dumps(three_two_1180, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("kpi-strip-three-two-1180", three_two_1180_ok))

        marionette.script(
            """
            document.body.replaceChildren();
            document.body.style.margin = "0";
            const frame = document.createElement("iframe");
            frame.id = "responsive-preview";
            frame.src = "/";
            frame.style.cssText =
              "display:block;width:320px;height:720px;border:0;margin:0;";
            document.body.appendChild(frame);
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.body?.innerText.includes("运行概览")
            );
            """
        )
        narrow_states = []
        narrow_kpi_layouts = {}
        for width in (320, 390, 420, 560, 680):
            marionette.script(
                """
                const frame = document.getElementById("responsive-preview");
                frame.style.width = `${arguments[0]}px`;
                """,
                [width],
            )
            time.sleep(0.2)
            for label, nav_text, title in (
                ("overview", "概览", "运行概览"),
                ("profiles", "Profiles", "Profile 与订阅"),
                ("runtime", "运行", "运行时工作台"),
                ("rules", "规则", "规则编辑"),
                ("settings", "设置", "运行设置"),
                ("account", "账户", "账户与设备"),
            ):
                marionette.wait_script(
                    """
                    const frame = document.getElementById("responsive-preview");
                    const doc = frame?.contentDocument;
                    if (!doc) return false;
                    const button = Array.from(doc.querySelectorAll("button"))
                      .find((candidate) =>
                        candidate.textContent.includes(arguments[0])
                      );
                    if (!button) return false;
                    button.click();
                    return true;
                    """,
                    [nav_text],
                )
                marionette.wait_script(
                    """
                    const frame = document.getElementById("responsive-preview");
                    return Boolean(
                      frame?.contentDocument?.body?.innerText.includes(arguments[0])
                    );
                    """,
                    [title],
                )
                time.sleep(0.2)
                state = marionette.script(
                    """
                    const frame = document.getElementById("responsive-preview");
                    const doc = frame.contentDocument;
                    const win = frame.contentWindow;
                    const logout = Array.from(
                      doc.querySelectorAll(".sidebar-actions .btn")
                    ).find((button) => button.getAttribute("aria-label") === "退出登录");
                    return {
                      requested: arguments[0],
                      actual: win.innerWidth,
                      overflow: Math.max(
                        doc.documentElement.scrollWidth,
                        doc.body.scrollWidth
                      ) > win.innerWidth + 1,
                      logoutVisible: Boolean(logout) &&
                        logout.getClientRects().length > 0,
                      navItems: doc.querySelectorAll(".nav-item").length,
                      headings: doc.querySelectorAll("h1").length,
                      nativeSelects: doc.querySelectorAll("select").length,
                      touchOffenders: Array.from(
                        doc.querySelectorAll(
                          "button, input:not([type='hidden']), select, textarea, [role='combobox']"
                        )
                      ).filter((el) => {
                        if (el.classList.contains("skip-link")) return false;
                        if (el.closest("[hidden]")) return false;
                        if (el.closest("dialog:not([open])")) return false;
                        const style = win.getComputedStyle(el);
                        if (style.display === "none" || style.visibility === "hidden") {
                          return false;
                        }
                        if (el.getClientRects().length === 0) return false;
                        const rect = el.getBoundingClientRect();
                        return rect.width < 43.5 || rect.height < 43.5;
                      }).map((el) => {
                        const rect = el.getBoundingClientRect();
                        return {
                          tag: el.tagName,
                          className: String(el.className).slice(0, 60),
                          id: el.id,
                          text: (el.textContent || el.getAttribute("aria-label") || "")
                            .trim()
                            .slice(0, 40),
                          width: Number(rect.width.toFixed(1)),
                          height: Number(rect.height.toFixed(1)),
                        };
                      }),
                    };
                    """,
                    [width],
                )
                narrow_states.append({"page": label, **state})
                if label == "overview" and width in (320, 420, 560, 680):
                    narrow_kpi_layouts[width] = marionette.script(
                        """
                        const frame = document.getElementById("responsive-preview");
                        const doc = frame.contentDocument;
                        const strip = doc.querySelector(
                          '.kpi-strip[data-count="5"]'
                        );
                        if (!strip) return null;
                        return Array.from(strip.children)
                          .filter((element) => element.classList.contains("kpi"))
                          .map((element) => ({
                            top: element.offsetTop,
                            left: element.offsetLeft,
                            width: element.offsetWidth,
                          }));
                        """
                    )
                if screenshot_dir and (
                    width == 320 or (width == 390 and label == "settings")
                ):
                    marionette.screenshot(
                        screenshot_dir / f"{label}-{width}-preview.png"
                    )
        narrow_ok = all(
            abs(state["actual"] - state["requested"]) <= 1
            and not state["overflow"]
            and state["logoutVisible"]
            and state["navItems"] == 6
            and state["headings"] == 1
            and state["nativeSelects"] == 0
            and not state["touchOffenders"]
            for state in narrow_states
        )
        if not narrow_ok:
            print(
                f"narrow debug: {json.dumps(narrow_states, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("narrow-viewport-matrix", narrow_ok))

        narrow_kpi_ok = True
        for width in (320, 420):
            boxes = narrow_kpi_layouts.get(width) or []
            narrow_kpi_ok = narrow_kpi_ok and (
                len(boxes) == 5
                and len({box["top"] for box in boxes}) == 5
                and all(box["width"] >= 200 for box in boxes)
            )
        for width in (560, 680):
            boxes = narrow_kpi_layouts.get(width) or []
            narrow_kpi_ok = narrow_kpi_ok and (
                len(boxes) == 5
                and abs(boxes[0]["top"] - boxes[1]["top"]) <= 1
                and boxes[0]["left"] != boxes[1]["left"]
                and len({box["left"] for box in boxes}) <= 2
                and all(box["width"] >= 200 for box in boxes)
            )
        if not narrow_kpi_ok:
            print(
                "narrow kpi debug: "
                + json.dumps(narrow_kpi_layouts, ensure_ascii=False),
                file=sys.stderr,
            )
        checks.append(("narrow-kpi-layouts", narrow_kpi_ok))

        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            frame.style.width = "320px";
            """
        )
        time.sleep(0.2)
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            if (!doc) return false;
            const button = Array.from(doc.querySelectorAll(".nav-item"))
              .find((candidate) => candidate.textContent.includes("Profiles"));
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.body?.innerText.includes("Profile 与订阅")
            );
            """,
            timeout=10,
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            const button = Array.from(doc?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "新建 profile");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.querySelector("dialog[open]")?.innerText
                .includes("订阅 URL")
            );
            """,
            timeout=10,
        )
        time.sleep(0.35)
        sheet_state = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const dialog = doc.querySelector("dialog[open]");
            if (!dialog) return null;
            const rect = dialog.getBoundingClientRect();
            const style = win.getComputedStyle(dialog);
            const cancel = Array.from(dialog.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "取消");
            const close = dialog.querySelector(".icon-btn");
            return {
              position: style.position,
              innerWidth: win.innerWidth,
              innerHeight: win.innerHeight,
              left: rect.left,
              right: rect.right,
              bottom: rect.bottom,
              width: rect.width,
              cancelVisible: Boolean(cancel) &&
                cancel.getClientRects().length > 0,
              closeVisible: Boolean(close) && close.getClientRects().length > 0,
            };
            """
        )
        sheet_ok = (
            sheet_state is not None
            and sheet_state["position"] == "fixed"
            and abs(sheet_state["innerWidth"] - 320) <= 1
            and sheet_state["left"] >= -1
            and sheet_state["right"] <= sheet_state["innerWidth"] + 1
            and sheet_state["width"] >= sheet_state["innerWidth"] - 1
            and abs(sheet_state["bottom"] - sheet_state["innerHeight"]) <= 1
            and sheet_state["cancelVisible"]
            and sheet_state["closeVisible"]
        )
        if not sheet_ok:
            print(
                f"mobile sheet debug: {json.dumps(sheet_state, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("mobile-dialog-sheet", sheet_ok))
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            const dialog = doc?.querySelector("dialog[open]");
            const button = Array.from(dialog?.querySelectorAll("button") ?? [])
              .find((candidate) => candidate.textContent.trim() === "取消");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(frame?.contentDocument) &&
              !frame.contentDocument.querySelector("dialog[open]");
            """,
            timeout=10,
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            const button = Array.from(doc?.querySelectorAll(".nav-item") ?? [])
              .find((candidate) => candidate.textContent.includes("账户"));
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.body?.innerText.includes("账户与设备")
            );
            """,
            timeout=10,
        )

        marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            frame.style.width = "320px";
            """
        )
        time.sleep(0.2)
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const button = Array.from(
              frame?.contentDocument?.querySelectorAll(".sidebar-actions .btn") ?? []
            ).find((candidate) => candidate.getAttribute("aria-label") === "退出登录");
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame?.contentDocument;
            return Boolean(doc) &&
              !doc.querySelector(".app-shell") &&
              doc.querySelector("h1")?.textContent.trim() === "登录" &&
              Boolean(doc.querySelector("#login-password"));
            """,
            timeout=10,
        )
        narrow_login_state = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const input = doc.querySelector("#login-password");
            const language = doc.querySelector(".language-toggle");
            const theme = doc.querySelector(".theme-toggle:not(.language-toggle)");
            const palette = doc.querySelector(".palette-toggle");
            const contrast = doc.querySelector(".contrast-toggle");
            return {
              requested: 320,
              actual: win.innerWidth,
              loginScreen: !doc.querySelector(".app-shell") &&
                doc.querySelector("h1")?.textContent.trim() === "登录",
              overflow: Math.max(
                doc.documentElement.scrollWidth,
                doc.body.scrollWidth
              ) > win.innerWidth + 1,
              inputVisible: Boolean(input) && input.getClientRects().length > 0,
              languageVisible: Boolean(language) && language.getClientRects().length > 0,
              themeVisible: Boolean(theme) && theme.getClientRects().length > 0,
              paletteVisible: Boolean(palette) && palette.getClientRects().length > 0,
              contrastVisible: Boolean(contrast) && contrast.getClientRects().length > 0,
              headings: doc.querySelectorAll("h1").length,
              nativeSelects: doc.querySelectorAll("select").length,
              touchOffenders: Array.from(
                doc.querySelectorAll(
                  "button, input:not([type='hidden']), select, textarea, [role='combobox']"
                )
              ).filter((el) => {
                if (el.classList.contains("skip-link")) return false;
                if (el.closest("[hidden]")) return false;
                if (el.closest("dialog:not([open])")) return false;
                const style = win.getComputedStyle(el);
                if (style.display === "none" || style.visibility === "hidden") {
                  return false;
                }
                if (el.getClientRects().length === 0) return false;
                const rect = el.getBoundingClientRect();
                return rect.width < 43.5 || rect.height < 43.5;
              }).map((el) => {
                const rect = el.getBoundingClientRect();
                return {
                  tag: el.tagName,
                  className: String(el.className).slice(0, 60),
                  id: el.id,
                  text: (el.textContent || el.getAttribute("aria-label") || "")
                    .trim()
                    .slice(0, 40),
                  width: Number(rect.width.toFixed(1)),
                  height: Number(rect.height.toFixed(1)),
                };
              }),
            };
            """
        )
        narrow_login_ok = (
            abs(narrow_login_state["actual"] - 320) <= 1
            and narrow_login_state["loginScreen"]
            and not narrow_login_state["overflow"]
            and narrow_login_state["inputVisible"]
            and narrow_login_state["languageVisible"]
            and narrow_login_state["themeVisible"]
            and narrow_login_state["paletteVisible"]
            and narrow_login_state["contrastVisible"]
            and narrow_login_state["headings"] == 1
            and narrow_login_state["nativeSelects"] == 0
            and not narrow_login_state["touchOffenders"]
        )
        if not narrow_login_ok:
            print(
                f"narrow login debug: {json.dumps(narrow_login_state, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("narrow-login", narrow_login_ok))
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "login-320-preview.png")

        marionette.set_window_rect(1440, 900)
        marionette.navigate(f"http://127.0.0.1:{args.port}/")
        marionette.wait_text("登录")
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "login-desktop.png")
        marionette.set_value("#login-password", DEFAULT_PASSWORD)
        marionette.wait_button_enabled("登录")
        marionette.click_text("登录", exact=True)
        marionette.wait_text("运行概览")
        checks.append(("manual-login", True))

        marionette.click_text("账户")
        marionette.wait_text("账户与设备")
        checks.append(
            (
                "account-page",
                marionette.script(
                    """
                    const text = document.body.innerText;
                    return text.includes("当前设备") &&
                      text.includes("设备会话") &&
                      text.includes("修改密码");
                    """
                )
                is True,
            )
        )
        marionette.set_value("#account-current-password", DEFAULT_PASSWORD)
        marionette.set_value("#account-new-password", "short")
        marionette.wait_button_enabled("修改密码")
        marionette.click_text("修改密码", exact=True)
        short_password_error = marionette.wait_script(
            """
            const input = document.getElementById("account-new-password");
            const describedBy = (input?.getAttribute("aria-describedby") || "")
              .split(" ")
              .filter(Boolean);
            const error = document.getElementById("account-new-password-error");
            return Boolean(input) &&
              input.getAttribute("aria-invalid") === "true" &&
              describedBy.includes("account-new-password-hint") &&
              describedBy.includes("account-new-password-error") &&
              Boolean(error) &&
              error.getAttribute("role") === "alert" &&
              error.textContent.includes("8");
            """,
            timeout=5,
        )
        marionette.set_value("#account-new-password", "valid-pass-123")
        marionette.set_value("#account-confirm-password", "different-pass-123")
        marionette.wait_button_enabled("修改密码")
        marionette.click_text("修改密码", exact=True)
        confirm_password_error = marionette.wait_script(
            """
            const input = document.getElementById("account-confirm-password");
            const describedBy = (input?.getAttribute("aria-describedby") || "")
              .split(" ")
              .filter(Boolean);
            const error = document.getElementById("account-confirm-password-error");
            const newInput = document.getElementById("account-new-password");
            return Boolean(input) &&
              input.getAttribute("aria-invalid") === "true" &&
              describedBy.includes("account-confirm-password-error") &&
              Boolean(error) &&
              error.getAttribute("role") === "alert" &&
              newInput?.getAttribute("aria-invalid") !== "true";
            """,
            timeout=5,
        )
        marionette.set_value("#account-current-password", "")
        marionette.set_value("#account-new-password", "")
        marionette.set_value("#account-confirm-password", "")
        checks.append(
            (
                "account-password-field-errors",
                short_password_error is True and confirm_password_error is True,
            )
        )
        marionette.click_text("登出其他设备", exact=True)
        marionette.wait_script(
            """
            const dialog = document.querySelector("dialog[open]");
            if (!dialog) return false;
            const button = Array.from(dialog.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "登出其他设备");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_text("已撤销")
        try:
            json_api(config_url, token)
            other_session_revoked = False
        except urllib.error.HTTPError as error:
            other_session_revoked = error.code == 401
        checks.append(("revoke-other-devices", other_session_revoked))

        marionette.script(
            """
            const button = Array.from(document.querySelectorAll(".sidebar-actions .btn"))
              .find((candidate) => candidate.getAttribute("aria-label") === "退出登录");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_text("登录")
        marionette.set_value("#login-password", DEFAULT_PASSWORD)
        marionette.wait_button_enabled("登录")
        marionette.click_text("登录", exact=True)
        marionette.wait_text("运行概览")
        checks.append(("relogin-after-logout", True))

        failed = [name for name, ok in checks if not ok]
        for name, ok in checks:
            print(f"{name}={'ok' if ok else 'FAIL'}")
        if failed:
            raise SystemExit(f"failed checks: {', '.join(failed)}")
    finally:
        if marionette:
            marionette.close()
        if firefox:
            firefox.terminate()
            try:
                firefox.wait(timeout=5)
            except subprocess.TimeoutExpired:
                firefox.kill()
        if daemon:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
        controller.stop()
        subscription_fixture.stop()
        daemon_log.close()
        firefox_log.close()
        shutil.rmtree(profile, ignore_errors=True)
        if not args.keep_home:
            shutil.rmtree(home, ignore_errors=True)


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(f"browser smoke failed: {error}", file=sys.stderr)
        raise
