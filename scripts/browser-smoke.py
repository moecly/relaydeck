#!/usr/bin/env python3
"""Drive the RelayDeck WebUI through Firefox Marionette.

The script starts an isolated daemon with the fake core, opens the bootstrap URL
from `relaydeck web url`, and exercises the P1 browser paths without external
Python packages.
"""

import argparse
import base64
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
    run_id = os.getpid()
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
        marionette.set_window_rect(1440, 900)
        marionette.navigate(bootstrap_url)
        marionette.wait_text("运行概览")
        marionette.wait_text("SSE live")
        time.sleep(0.2)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "overview-desktop.png")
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
        marionette.wait_text("core 已重载")
        marionette.click_text("停止", exact=True)
        marionette.wait_text("stopped")
        checks.append(("core-lifecycle", True))

        theme_states = []
        for _ in range(3):
            marionette.script('document.querySelector(".theme-toggle").click();')
            time.sleep(0.15)
            state = marionette.script(
                """
                return {
                  attr: document.documentElement.getAttribute("data-theme"),
                  stored: localStorage.getItem("relaydeck.theme"),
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
        for _ in range(2):
            marionette.script('document.querySelector(".theme-toggle").click();')
            time.sleep(0.15)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "overview-dark.png")
        marionette.navigate(f"http://127.0.0.1:{args.port}/")
        marionette.wait_text("运行概览")
        checks.append(
            (
                "theme-persistence",
                marionette.script(
                    """
                    return document.documentElement.getAttribute("data-theme") === "dark" &&
                      localStorage.getItem("relaydeck.theme") === "dark";
                    """
                )
                is True,
            )
        )
        marionette.script('document.querySelector(".theme-toggle").click();')
        time.sleep(0.15)

        marionette.click_text("Profiles")
        marionette.wait_text("Profile 与订阅")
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
        time.sleep(0.2)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "profiles-desktop.png")
        profile_name = f"browser-smoke-{os.getpid()}"
        marionette.click_text("新建 profile", exact=True)
        marionette.wait_text("初始 YAML")
        checks.append(
            (
                "modal-semantics",
                marionette.script(
                    """
                    const dialog = document.querySelector("dialog[open]");
                    return Boolean(dialog) &&
                      dialog.contains(document.activeElement) &&
                      document.activeElement?.id === "profile-name";
                    """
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

        marionette.click_text("规则")
        marionette.wait_text("规则编辑")
        rule_value = f"DOMAIN-SUFFIX,example-{run_id}.com,DIRECT"
        marionette.set_value(".rule-row input.input", rule_value)
        marionette.wait_button_enabled("保存更改")
        marionette.click_text("保存更改", exact=True)
        marionette.wait_text("规则已保存")
        time.sleep(0.2)
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "rules-desktop.png")
        status = json_api(config_url, token)
        checks.append(
            (
                "rules-save",
                any(rule["value"] == rule_value for rule in status["rules"]["rules"]),
            )
        )

        marionette.click_text("设置")
        marionette.wait_text("运行设置")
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
        marionette.click_text("取消", exact=True)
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
        marionette.click_text("放弃并离开", exact=True)
        marionette.wait_text("运行概览")
        marionette.click_text("设置")
        marionette.wait_text("运行设置")
        marionette.set_value("#settings-mixed-port", str(mixed_port))
        marionette.wait_button_enabled("保存更改")
        marionette.click_text("保存更改", exact=True)
        marionette.wait_text("已保存：")
        status = json_api(config_url, token)
        checks.append(("settings-save", status["network"]["mixed_port"] == mixed_port))

        responsive_states = []
        for width in (768, 900, 1024, 1180, 1440):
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
                      .find((button) => button.getAttribute("aria-label") === "断开 token");
                    return {
                      requested: arguments[0],
                      actual: window.innerWidth,
                      overflow: Math.max(root.scrollWidth, body.scrollWidth) >
                        window.innerWidth + 1,
                      logoutVisible: Boolean(logout) && logout.getClientRects().length > 0,
                      navItems: document.querySelectorAll(".nav-item").length,
                      headings: document.querySelectorAll("h1").length,
                    };
                    """,
                    [width],
                )
                responsive_states.append({"page": label, **state})
                if screenshot_dir and width in (768, 900):
                    marionette.screenshot(
                        screenshot_dir / f"{label}-{width}.png"
                    )
        responsive_ok = all(
            abs(state["actual"] - state["requested"]) <= 1
            and not state["overflow"]
            and state["logoutVisible"]
            and state["navItems"] == 4
            and state["headings"] == 1
            for state in responsive_states
        )
        if not responsive_ok:
            print(
                f"responsive debug: {json.dumps(responsive_states, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("responsive-matrix", responsive_ok))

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
        for width in (320, 390):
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
                ("rules", "规则", "规则编辑"),
                ("settings", "设置", "运行设置"),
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
                    ).find((button) => button.getAttribute("aria-label") === "断开 token");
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
                    };
                    """,
                    [width],
                )
                narrow_states.append({"page": label, **state})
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
            and state["navItems"] == 4
            and state["headings"] == 1
            for state in narrow_states
        )
        if not narrow_ok:
            print(
                f"narrow debug: {json.dumps(narrow_states, ensure_ascii=False)}",
                file=sys.stderr,
            )
        checks.append(("narrow-viewport-matrix", narrow_ok))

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
            ).find((candidate) => candidate.getAttribute("aria-label") === "断开 token");
            if (!button || button.disabled) return false;
            button.click();
            return true;
            """
        )
        marionette.wait_script(
            """
            const frame = document.getElementById("responsive-preview");
            return Boolean(
              frame?.contentDocument?.body?.innerText.includes("连接控制面")
            );
            """
        )
        narrow_login_state = marionette.script(
            """
            const frame = document.getElementById("responsive-preview");
            const doc = frame.contentDocument;
            const win = frame.contentWindow;
            const input = doc.querySelector("input[type=password]");
            const theme = doc.querySelector(".theme-toggle");
            return {
              requested: 320,
              actual: win.innerWidth,
              overflow: Math.max(
                doc.documentElement.scrollWidth,
                doc.body.scrollWidth
              ) > win.innerWidth + 1,
              inputVisible: Boolean(input) && input.getClientRects().length > 0,
              themeVisible: Boolean(theme) && theme.getClientRects().length > 0,
              headings: doc.querySelectorAll("h1").length,
            };
            """
        )
        narrow_login_ok = (
            abs(narrow_login_state["actual"] - 320) <= 1
            and not narrow_login_state["overflow"]
            and narrow_login_state["inputVisible"]
            and narrow_login_state["themeVisible"]
            and narrow_login_state["headings"] == 1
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
        marionette.wait_text("连接控制面")
        if screenshot_dir:
            marionette.screenshot(screenshot_dir / "login-desktop.png")
        marionette.set_value("input[type=password]", token)
        marionette.wait_button_enabled("连接")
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
