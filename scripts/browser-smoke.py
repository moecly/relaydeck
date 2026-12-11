#!/usr/bin/env python3
"""Drive the RelayDeck WebUI through Firefox Marionette.

The script starts an isolated daemon with the fake core, opens the bootstrap URL
from `relaydeck web url`, and exercises the P1 browser paths without external
Python packages.
"""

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
    checks = []
    try:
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
