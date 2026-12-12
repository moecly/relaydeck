#!/usr/bin/env python3
"""Drive the RelayDeck WebUI through Firefox Marionette.

The script starts an isolated daemon with the fake core, opens the bootstrap URL
from `relaydeck web url`, and exercises the P1 browser paths without external
Python packages.
"""

import argparse
import http.server
import json
import os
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
        return self.wait_script(
            "return document.body && document.body.innerText.includes(arguments[0]);",
            [text],
            timeout,
        )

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

    def set_label_value(self, label_text: str, value: str):
        return self.wait_script(
            """
            const labelText = arguments[0];
            const value = arguments[1];
            const labels = Array.from(document.querySelectorAll("label.field"));
            const label = labels.find((candidate) => {
              const span = candidate.querySelector(".field-label");
              return span && span.textContent.trim() === labelText;
            });
            if (!label) return false;
            const element = label.querySelector("input, select, textarea");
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
            [label_text, value],
        )

    def click_card_button(self, card_title: str, button_text: str):
        return self.wait_script(
            """
            const cardTitle = arguments[0];
            const buttonText = arguments[1];
            const card = Array.from(document.querySelectorAll(".card")).find(
              (candidate) => {
                const heading = candidate.querySelector("h2");
                return heading && heading.textContent.trim() === cardTitle;
              }
            );
            if (!card) return false;
            const button = Array.from(card.querySelectorAll("button")).find(
              (candidate) => candidate.textContent.trim() === buttonText
            );
            if (!button) return false;
            button.click();
            return true;
            """,
            [card_title, button_text],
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


class FakeController:
    """Small mihomo external-controller fixture for runtime WebUI checks."""

    def __init__(self) -> None:
        self.secret = "browser-smoke-secret"
        self.mode = "rule"
        self.selection = "node-a"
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
                                    "all": ["node-a", "node-b"],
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
    parser.add_argument("--keep-home", action="store_true")
    args = parser.parse_args()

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
    checks = []
    try:
        controller.start()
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
        token_output = run(
            [args.daemon, "--home", str(home), "web", "token"],
            capture_output=True,
        ).stdout
        token = next(
            line.split(": ", 1)[1]
            for line in token_output.splitlines()
            if line.startswith("Token:")
        )
        bootstrap_url = run(
            [args.daemon, "--home", str(home), "web", "url"],
            capture_output=True,
        ).stdout.strip()
        checks.append(("bootstrap-url", bootstrap_url.startswith(f"http://127.0.0.1:{args.port}/#token=")))
        config_url = f"http://127.0.0.1:{args.port}/api/v1/config"
        config = json_api(config_url, token)
        config["core"]["kind"] = "fake"
        config["core"]["auto_start"] = False
        json_api(config_url, token, "PUT", config)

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
        marionette.navigate(bootstrap_url)
        marionette.wait_text("运行概览")
        marionette.wait_text("SSE live")
        checks.append(("bootstrap-login", True))
        checks.append(
            (
                "bootstrap-hash-cleared",
                marionette.script("return window.location.hash === '';") is True,
            )
        )

        marionette.click_text("启动", exact=True)
        marionette.wait_text("running")
        marionette.click_text("重载配置", exact=True)
        marionette.wait_text("core reload 完成")
        marionette.click_text("停止", exact=True)
        marionette.wait_text("stopped")
        checks.append(("core-lifecycle", True))

        marionette.click_text("运行")
        marionette.wait_text("运行时代理数据不可用")
        checks.append(("runtime-fake-unavailable", True))
        marionette.click_text("概览")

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
        marionette.wait_text("CONTROLLER READY")
        marionette.wait_text("example.org")
        marionette.click_text("node-b")
        marionette.wait_text("Proxy → node-b")
        marionette.click_text("global", exact=True)
        marionette.wait_text("运行模式：global")
        marionette.click_text("关闭", exact=True)
        marionette.wait_text("没有活动连接")
        checks.append(
            (
                "runtime-page",
                controller.selection == "node-b"
                and controller.mode == "global"
                and controller.connections == [],
            )
        )

        marionette.click_text("Profiles")
        marionette.wait_text("Profile 与订阅")
        marionette.click_text("新建 profile", exact=True)
        marionette.wait_text("初始 YAML")
        marionette.set_value(".modal input.input", "browser-smoke")
        marionette.click_text("创建", exact=True)
        marionette.wait_text("browser-smoke")
        marionette.wait_text("profile 已创建")
        marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("browser-smoke"));
            if (!row) return false;
            const button = Array.from(row.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "选择");
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_text("已选择 browser-smoke")
        checks.append(("profile-create-select", True))

        marionette.click_text("新建 profile", exact=True)
        marionette.wait_text("初始 YAML")
        marionette.set_label_value("名称", "browser-sub")
        marionette.set_label_value("类型", "subscription")
        marionette.wait_text("更新间隔（分钟）")
        marionette.set_label_value("订阅 URL", "https://example.com/sub.yaml")
        marionette.set_label_value("更新间隔（分钟）", "45")
        marionette.click_text("创建", exact=True)
        marionette.wait_text("browser-sub")
        marionette.wait_text("profile 已创建")
        marionette.wait_script(
            """
            const row = Array.from(document.querySelectorAll(".profile-row"))
              .find((candidate) => candidate.textContent.includes("browser-sub"));
            if (!row) return false;
            const button = Array.from(row.querySelectorAll("button"))
              .find((candidate) => candidate.textContent.trim() === "内容");
            if (!button) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_text("保存内容")
        marionette.set_label_value("订阅 URL", "https://example.com/edited.yaml")
        marionette.set_label_value("更新间隔（分钟）", "30")
        marionette.set_label_value("自动更新", "off")
        marionette.click_text("保存内容", exact=True)
        marionette.wait_text("profile 内容与订阅设置已保存")
        config = json_api(config_url, token)
        subscription = next(
            profile for profile in config["profiles"] if profile["name"] == "browser-sub"
        )
        checks.append(
            (
                "profile-subscription-edit",
                subscription["url"] == "https://example.com/edited.yaml"
                and subscription["interval_minutes"] == 30
                and subscription["auto_update"] is False,
            )
        )

        marionette.click_text("规则")
        marionette.wait_text("规则编辑")
        marionette.set_value(".rule-row input.input", "DOMAIN-SUFFIX,example.com,DIRECT")
        marionette.click_text("保存", exact=True)
        marionette.wait_text("规则已保存")
        checks.append(("rules-save", True))

        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        marionette.wait_script(
            """
            const label = Array.from(document.querySelectorAll("label"))
              .find((candidate) => candidate.textContent.includes("Mixed port"));
            if (!label) return false;
            const input = label.querySelector("input");
            if (!input) return false;
            const setter = Object.getOwnPropertyDescriptor(
              HTMLInputElement.prototype, "value"
            ).set;
            setter.call(input, "17891");
            input.dispatchEvent(new Event("input", { bubbles: true }));
            input.dispatchEvent(new Event("change", { bubbles: true }));
            return true;
            """
        )
        marionette.click_text("保存", exact=True)
        marionette.wait_text("配置已保存")
        status = json_api(config_url, token)
        checks.append(("settings-save", status["network"]["mixed_port"] == 17891))

        previous_web_port = status["web"]["port"]
        marionette.set_label_value("Port", str(previous_web_port + 1))
        marionette.click_card_button("WebUI", "保存")
        marionette.wait_text("需重启 daemon：web.port")
        status = json_api(config_url, token)
        checks.append(
            (
                "config-restart-hint",
                status["web"]["port"] == previous_web_port + 1,
            )
        )

        marionette.click_text("概览")
        marionette.wait_text("运行概览")
        marionette.click_text("断开 token", exact=True)
        marionette.wait_text("连接控制面")
        marionette.set_value("input[type=password]", token)
        marionette.click_text("连接", exact=True)
        marionette.wait_text("运行概览")
        checks.append(("manual-login", True))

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
